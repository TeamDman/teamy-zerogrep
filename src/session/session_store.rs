use super::Ledger;
use super::PROMPT_VERSION;
use super::RepoRamSession;
use super::SessionMetadataSummary;
use super::SessionStateV1;
use super::SessionStats;
use super::SessionStatus;
use super::atomic_write;
use crate::domain::RootAlias;
use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::domain::SnapshotSha256;
use crate::domain::TokenBudget;
use crate::packer::Calibration;
use crate::packer::PackBudgetError;
use crate::packer::PackConfig;
use crate::packer::TokenCounter;
use crate::paths::CacheHome;
use eyre::WrapErr;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;
use teamy_cancellation::CancellationScope;

const SESSION_MARKER: &str = ".teamy-zerogrep-session";
const SESSION_FILES: &[&str] = &[
    "session.json",
    "base_snapshot.txt",
    "previous_snapshot.txt",
    "ledger.jsonl",
    ".gitignore",
    SESSION_MARKER,
];

#[derive(Debug, Clone)]
pub struct SessionStore {
    pub(crate) dir: PathBuf,
    pub(crate) counter: TokenCounter,
}

impl SessionStore {
    /// # Errors
    /// Reports calibration errors.
    pub fn new(home: &CacheHome, state_dir: Option<&Path>) -> eyre::Result<Self> {
        Ok(Self {
            dir: state_dir.map_or_else(|| home.0.join("sessions"), Path::to_path_buf),
            counter: TokenCounter {
                calibration: Calibration::load(home)?,
            },
        })
    }
    #[must_use]
    pub fn path(&self, id: &SessionId) -> PathBuf {
        self.dir.join(id.as_str())
    }
    #[must_use]
    pub fn ledger(&self, id: &SessionId) -> Ledger {
        Ledger::new(&self.path(id))
    }
    /// # Errors
    /// Rejects existing sessions and propagates packing and storage failures.
    pub fn create(
        &self,
        id: SessionId,
        cfg: PackConfig,
        c: &CancellationScope,
    ) -> eyre::Result<RepoRamSession> {
        let mut session =
            RepoRamSession::packed(self.clone(), id, cfg, SessionStats::default(), c)?;
        c.bail_if_cancelled()?;
        session.saved = Some(self.persist(&session, None)?);
        session.saved_base_sha = Some(session.state.base_sha256.clone());
        Ok(session)
    }
    /// Open a session for a live query. Only an explicit set of roots can create a session.
    pub(crate) fn resolve_current(
        &self,
        target: SessionTarget,
        max_tokens: TokenBudget,
        c: &CancellationScope,
    ) -> eyre::Result<RepoRamSession> {
        c.bail_if_cancelled()?;
        let mut session = match target {
            SessionTarget::Named(id) => self.load(&id)?,
            SessionTarget::AdHoc(roots) => {
                let roots = RootSet::new(roots.into_vec())?;
                let id = SessionId::auto_from_roots(roots.as_slice());
                if !self.path(&id).join("session.json").try_exists()? {
                    let mut config =
                        PackConfig::new(roots.as_slice()[0].alias.as_str().into(), roots);
                    config.max_tokens = max_tokens;
                    return self.create(id, config, c);
                }
                let saved = self.load(&id)?;
                // A named session could have been created manually under this auto ID.
                let saved_roots = saved.state.config.roots.as_slice();
                eyre::ensure!(
                    SessionId::auto_from_roots(saved_roots) == id,
                    "session '{}' does not match the requested roots",
                    id.as_str()
                );
                saved
            }
        };
        eyre::ensure!(
            session.state.prompt_version == *PROMPT_VERSION,
            "prompt version changed, run session compact --id {}",
            session.state.session_id.as_str()
        );
        session.refresh(c)?;
        let status = session.status();
        let required = status.base_tokens.saturating_add(status.delta_tokens);
        if required > max_tokens.get() as usize {
            return Err(PackBudgetError {
                required,
                max_tokens: max_tokens.get(),
            }
            .into());
        }
        Ok(session)
    }
    // Ownership and lock files must belong to the session, not point elsewhere.
    fn regular_file_exists(path: &Path) -> eyre::Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                eyre::ensure!(
                    meta.is_file(),
                    "expected a regular file at {}",
                    path.display()
                );
                Ok(true)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
    fn lock(dir: &Path) -> eyre::Result<fs::File> {
        eyre::ensure!(
            fs::symlink_metadata(dir)?.is_dir(),
            "expected a session directory at {}",
            dir.display()
        );
        let path = dir.join(".lock");
        Self::regular_file_exists(&path)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        lock.lock()?;
        Ok(lock)
    }
    fn lock_existing(dir: &Path, id: &SessionId) -> eyre::Result<fs::File> {
        // Preflight before creating .lock in a directory supplied via --state-dir.
        eyre::ensure!(
            Self::is_session(dir, id)?,
            "session '{}' does not exist",
            id.as_str()
        );
        Self::lock(dir)
    }
    fn check_new_directory(dir: &Path) -> eyre::Result<()> {
        eyre::ensure!(
            !dir.join("session.json").try_exists()?,
            "session already exists"
        );
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            eyre::ensure!(
                entry.file_type()?.is_file()
                    && (name == ".lock"
                        || name.to_str().is_some_and(|s| SESSION_FILES.contains(&s))),
                "refusing to create a session over unrelated entry {}. Choose another session id or --state-dir",
                entry.path().display()
            );
        }
        Ok(())
    }
    pub(super) fn persist(
        &self,
        s: &RepoRamSession,
        expected: Option<&SnapshotSha256>,
    ) -> eyre::Result<SnapshotSha256> {
        SessionId::new(s.state.session_id.as_str())?;
        let dir = self.path(&s.state.session_id);
        let json = s.state.metadata()?;
        let _guard = if let Some(expected) = expected {
            let guard = Self::lock_existing(&dir, &s.state.session_id)?;
            let current = fs::read(dir.join("session.json"))?;
            eyre::ensure!(
                &SnapshotSha256::of_bytes(&current) == expected,
                "session changed on disk, reload before saving"
            );
            guard
        } else {
            fs::create_dir_all(&dir)?;
            // Reject unrelated directories without leaving .lock behind. Recheck
            // under the lock in case another process created the session.
            Self::check_new_directory(&dir)?;
            let guard = Self::lock(&dir)?;
            Self::check_new_directory(&dir)?;
            guard
        };
        atomic_write(&dir.join(SESSION_MARKER), b"teamy-zerogrep-session-v1\n")?;
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("ledger.jsonl"))?;
        if !dir.join(".gitignore").try_exists()? {
            atomic_write(&dir.join(".gitignore"), b"*\n")?;
        }
        let write_base = !dir.join("base_snapshot.txt").try_exists()?
            || s.saved_base_sha.as_ref() != Some(&s.state.base_sha256);
        Self::commit_snapshot(&dir, json.as_bytes(), write_base.then_some(&s.body))?;
        Ok(SnapshotSha256::of_bytes(json.as_bytes()))
    }
    fn commit_snapshot(dir: &Path, json: &[u8], body: Option<&str>) -> eyre::Result<()> {
        let base = dir.join("base_snapshot.txt");
        let backup = dir.join("previous_snapshot.txt");
        let mut wrote_backup = false;
        if let Some(body) = body {
            if base.try_exists()? {
                atomic_write(&backup, &fs::read(&base)?)?;
                wrote_backup = true;
            }
            atomic_write(&base, body.as_bytes())?;
        }
        if let Err(error) = atomic_write(&dir.join("session.json"), json) {
            if wrote_backup && let Err(rollback_error) = fs::rename(&backup, &base) {
                tracing::warn!(
                    %rollback_error,
                    backup = %backup.display(),
                    base = %base.display(),
                    "failed to restore previous snapshot after session.json write failure"
                );
            }
            return Err(error);
        }
        Self::cleanup_backup(&backup);
        Ok(())
    }
    fn cleanup_backup(path: &Path) {
        if let Err(e) = fs::remove_file(path)
            && e.kind() != ErrorKind::NotFound
        {
            tracing::warn!("snapshot cleanup failed for {}: {e}", path.display());
        }
    }
    /// Merge a completed call into the current generation without overwriting concurrent edits.
    ///
    /// # Errors
    /// Reports invalid session metadata, locking or storage failures.
    pub fn record_usage(
        &self,
        id: &SessionId,
        delta: &SessionStats,
        warmed_prefix: Option<&SnapshotSha256>,
    ) -> eyre::Result<SessionStatus> {
        SessionId::new(id.as_str())?;
        let dir = self.path(id);
        let _guard = Self::lock_existing(&dir, id)?;
        let meta = dir.join("session.json");
        let mut state = SessionStateV1::parse(&fs::read_to_string(&meta)?, id)?;
        state.stats.calls += delta.calls;
        state.stats.prompt_tokens += delta.prompt_tokens;
        state.stats.cached_tokens += delta.cached_tokens;
        state.stats.completion_tokens += delta.completion_tokens;
        state.stats.cost_usd += delta.cost_usd;
        if warmed_prefix == Some(&state.prefix_sha256) {
            state.warmed_prefix_sha256 = Some(state.prefix_sha256.clone());
        }
        atomic_write(&meta, state.metadata()?.as_bytes())?;
        Ok(state.status())
    }
    /// # Errors
    /// Rejects unsupported versions, invalid root sets and corrupt snapshots.
    pub fn load(&self, id: &SessionId) -> eyre::Result<RepoRamSession> {
        SessionId::new(id.as_str())?;
        let dir = self.path(id);
        let meta = dir.join("session.json");
        let _guard = Self::lock_existing(&dir, id)?;
        let json = fs::read_to_string(&meta)?;

        let state = SessionStateV1::parse(&json, id)?;
        TokenBudget::new(state.config.max_tokens.get())?;
        eyre::ensure!(
            (0.5..=3.0).contains(&state.manifest.multiplier),
            "invalid stored calibration"
        );
        RootSet::new(state.config.roots.as_slice().to_vec())?;
        for r in state.config.roots.as_slice() {
            RootAlias::new(r.alias.as_str())?;
            eyre::ensure!(r.path.as_path().is_absolute(), "invalid stored root path");
        }
        let base = dir.join("base_snapshot.txt");
        let backup = dir.join("previous_snapshot.txt");
        let mut body = fs::read_to_string(&base)?;
        if SnapshotSha256::of_bytes(body.as_bytes()) == state.base_sha256 {
            Self::cleanup_backup(&backup);
        } else {
            // A crash between the two renames leaves the previous generation recoverable.
            if backup.try_exists()? {
                body = fs::read_to_string(&backup)?;
            }
            eyre::ensure!(
                SnapshotSha256::of_bytes(body.as_bytes()) == state.base_sha256,
                "base snapshot sha256 mismatch"
            );
            fs::rename(backup, base)?;
        }
        let base_sha = state.base_sha256.clone();
        let mut session = RepoRamSession {
            store: self.clone(),
            saved: Some(SnapshotSha256::of_bytes(json.as_bytes())),
            saved_base_sha: Some(base_sha),
            body,
            state,
        };
        if session.state.prompt_version == *PROMPT_VERSION {
            eyre::ensure!(
                session.digest() == session.state.prefix_sha256,
                "prefix sha256 mismatch"
            );
        }
        session.store.counter.calibration.multiplier = session.state.manifest.multiplier;
        Ok(session)
    }

    /// Load lightweight metadata from `session.json` without reading `base_snapshot.txt`.
    ///
    /// # Errors
    /// Rejects invalid session IDs, missing sessions, or corrupt metadata JSON.
    pub fn load_metadata(&self, id: &SessionId) -> eyre::Result<SessionMetadataSummary> {
        SessionId::new(id.as_str())?;
        let dir = self.path(id);
        let meta = dir.join("session.json");
        eyre::ensure!(
            Self::regular_file_exists(&meta)?,
            "session '{}' does not exist",
            id.as_str()
        );
        let modified_unix_ms = fs::metadata(&meta)
            .ok()
            .and_then(|info| info.modified().ok())
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
        let json = fs::read_to_string(&meta)?;
        let state = SessionStateV1::parse(&json, id)?;
        Ok(SessionMetadataSummary {
            status: state.status(),
            stats: state.stats,
            max_tokens: u64::from(state.config.max_tokens.get()),
            multiplier: state.manifest.multiplier,
            modified_unix_ms,
        })
    }
    fn is_session(dir: &Path, id: &SessionId) -> eyre::Result<bool> {
        if Self::regular_file_exists(&dir.join(SESSION_MARKER))? {
            return Ok(true);
        }
        // Sessions written before markers existed must identify themselves.
        let meta = dir.join("session.json");
        if !Self::regular_file_exists(&meta)? {
            return Ok(false);
        }
        let json = fs::read_to_string(&meta)?;
        SessionStateV1::parse(&json, id).wrap_err_with(|| {
            format!(
                "cannot confirm session ownership of {}. Check the id and --state-dir",
                dir.display()
            )
        })?;
        Ok(true)
    }
    /// # Errors
    /// Reports session directory access failures.
    pub fn list(&self) -> eyre::Result<Vec<SessionId>> {
        let mut ids = vec![];
        if self.dir.try_exists()? {
            for entry in fs::read_dir(&self.dir)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let Ok(id) = SessionId::new(entry.file_name().to_string_lossy()) else {
                    continue;
                };
                let dir = entry.path();
                match Self::is_session(&dir, &id) {
                    Ok(true) => ids.push(id),
                    Ok(false) => {}
                    Err(error) => tracing::warn!("skipping {}: {error}", dir.display()),
                }
            }
        }
        ids.sort();
        Ok(ids)
    }
    /// # Errors
    /// Deletes only the files belonging to an identified session.
    pub fn delete(&self, id: &SessionId) -> eyre::Result<()> {
        SessionId::new(id.as_str())?;
        let dir = self.path(id);
        let guard = Self::lock_existing(&dir, id)?;
        eyre::ensure!(
            Self::is_session(&dir, id)?,
            "session '{}' does not exist",
            id.as_str()
        );
        for file in SESSION_FILES {
            let path = dir.join(file);
            if path.try_exists()? {
                fs::remove_file(path)?;
            }
        }
        drop(guard);
        let lock_file = dir.join(".lock");
        if lock_file.try_exists()? {
            fs::remove_file(lock_file)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_metadata_write_rolls_back_only_a_new_backup() -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        // A directory at the destination forces the final atomic rename to fail.
        fs::create_dir(dir.join("session.json"))?;
        let base = dir.join("base_snapshot.txt");
        let backup = dir.join("previous_snapshot.txt");
        fs::write(&base, "current")?;
        fs::write(&backup, "obsolete")?;
        let _ = SessionStore::commit_snapshot(dir, b"{}", None).unwrap_err();
        assert_eq!(fs::read_to_string(&base)?, "current");
        assert_eq!(fs::read_to_string(&backup)?, "obsolete");
        let _ = SessionStore::commit_snapshot(dir, b"{}", Some("replacement")).unwrap_err();
        assert_eq!(fs::read_to_string(base)?, "current");
        assert!(!backup.try_exists()?);
        Ok(())
    }
}
