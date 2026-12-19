use super::Ledger;
use super::PROMPT_VERSION;
use super::RepoRamSession;
use super::SessionStateV1;
use super::SessionStats;
use super::atomic_write;
use super::session_version_preflight::SessionVersionPreflight;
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
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;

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
    fn lock(dir: &Path) -> eyre::Result<fs::File> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(".lock"))?;
        lock.lock()?;
        Ok(lock)
    }
    pub(super) fn persist(
        &self,
        s: &RepoRamSession,
        expected: Option<&SnapshotSha256>,
    ) -> eyre::Result<SnapshotSha256> {
        SessionId::new(s.state.session_id.as_str())?;
        let dir = self.path(&s.state.session_id);
        let mut json = facet_json::to_string_pretty(&s.state)?;
        json.push('\n');
        fs::create_dir_all(&dir)?;
        let _guard = Self::lock(&dir)?;

        let meta = dir.join("session.json");
        if let Some(expected) = expected {
            let current = fs::read(&meta)?;
            eyre::ensure!(
                &SnapshotSha256::of_bytes(&current) == expected,
                "session changed on disk, reload before saving"
            );
        } else {
            eyre::ensure!(!meta.try_exists()?, "session already exists");
        }
        let base = dir.join("base_snapshot.txt");
        let backup = dir.join("previous_snapshot.txt");
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("ledger.jsonl"))?;
        if !dir.join(".gitignore").exists() {
            atomic_write(&dir.join(".gitignore"), b"*\n")?;
        }
        let write_base =
            !base.try_exists()? || s.saved_base_sha.as_ref() != Some(&s.state.base_sha256);
        if write_base {
            if base.try_exists()? {
                atomic_write(&backup, &fs::read(&base)?)?;
            }
            atomic_write(&base, s.body.as_bytes())?;
        }
        if let Err(error) = atomic_write(&meta, json.as_bytes()) {
            if backup.exists() {
                fs::rename(backup, base)?;
            }
            return Err(error);
        }
        if backup.exists()
            && let Err(e) = fs::remove_file(backup)
        {
            tracing::warn!("snapshot cleanup failed: {e}");
        }
        Ok(SnapshotSha256::of_bytes(json.as_bytes()))
    }
    /// # Errors
    /// Rejects unsupported versions, invalid root sets and corrupt snapshots.
    pub fn load(&self, id: &SessionId) -> eyre::Result<RepoRamSession> {
        SessionId::new(id.as_str())?;
        let dir = self.path(id);
        let meta = dir.join("session.json");
        eyre::ensure!(meta.is_file(), "session '{}' does not exist", id.as_str());
        let _guard = Self::lock(&dir)?;
        let json = fs::read_to_string(&meta)?;

        let version: SessionVersionPreflight = facet_json::from_str(&json)?;
        eyre::ensure!(
            version.schema_version == 1,
            "unsupported session schema_version {}",
            version.schema_version
        );
        let state: SessionStateV1 = facet_json::from_str(&json)?;
        eyre::ensure!(&state.session_id == id, "session id mismatch");
        TokenBudget::new(state.config.max_tokens.get())?;
        SnapshotSha256::new(state.prefix_sha256.as_str())?;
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
        let mut body = fs::read_to_string(&base)?;
        if SnapshotSha256::of_bytes(body.as_bytes()) != state.base_sha256 {
            // A crash between the two renames leaves the previous generation recoverable.
            let backup = dir.join("previous_snapshot.txt");
            if backup.exists() {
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
    /// # Errors
    /// Reports directory access or invalid session metadata.
    pub fn list(&self) -> eyre::Result<Vec<SessionId>> {
        let mut ids = vec![];
        if self.dir.try_exists()? {
            for entry in fs::read_dir(&self.dir)? {
                let entry = entry?;
                if entry.path().join("session.json").is_file() {
                    ids.push(SessionId::new(entry.file_name().to_string_lossy())?);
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
        let meta = dir.join("session.json");
        eyre::ensure!(meta.is_file(), "session '{}' does not exist", id.as_str());
        let guard = Self::lock(&dir)?;
        let json = fs::read_to_string(&meta)?;
        if let Ok(state) = facet_json::from_str::<SessionStateV1>(&json) {
            eyre::ensure!(&state.session_id == id, "session id mismatch");
        }
        for file in [
            "session.json",
            "base_snapshot.txt",
            "previous_snapshot.txt",
            "ledger.jsonl",
            ".gitignore",
        ] {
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
