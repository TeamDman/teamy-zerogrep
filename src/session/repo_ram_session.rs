use super::Delta;
use super::Message;
use super::PROMPT_VERSION;
use super::SYSTEM_PROMPT;
use super::SessionStateV1;
use super::SessionStats;
use super::SessionStatus;
use super::SessionStore;
use super::unified_file_diff;
use crate::domain::NamedRoot;
use crate::domain::PromptCacheKey;
use crate::domain::RootAlias;
use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SnapshotSha256;
use crate::packer::Files;
use crate::packer::PackBudgetError;
use crate::packer::PackConfig;
use crate::packer::pack;
use crate::packer::parse_snapshot_files;
use crate::packer::scan_repo;
use crate::packer::wrap_base_snapshot;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use teamy_cancellation::CancellationScope;

pub const COMPACTION_THRESHOLD_TOKENS: usize = 60_000;
pub const COMPACTION_MAX_DELTAS: usize = 30;

#[derive(Clone, Debug)]
pub struct RepoRamSession {
    pub state: SessionStateV1,
    pub(super) store: SessionStore,
    pub(super) body: String,
    pub(super) saved: Option<SnapshotSha256>,
    pub(super) saved_base_sha: Option<SnapshotSha256>,
}

fn hash(text: &str) -> String {
    SnapshotSha256::of_bytes(text.as_bytes()).as_str().into()
}

impl RepoRamSession {
    pub(super) fn packed(
        store: SessionStore,
        session_id: SessionId,
        config: PackConfig,
        stats: SessionStats,
        c: &CancellationScope,
    ) -> eyre::Result<Self> {
        let result = pack(&config, &store.counter, c)?;
        let mut owners = Files::new();
        for (alias, scan) in &result.manifest.scan {
            for path in &scan.included {
                owners.insert(path.clone(), alias.clone());
            }
        }
        let mut last_hashes = result.excluded_baseline_hashes.clone();
        for (p, s) in result.files {
            last_hashes.insert(p, hash(s.strip_suffix('\n').unwrap_or(&s)));
        }
        let mut session = Self {
            store,
            body: result.body,
            saved: None,
            saved_base_sha: None,
            state: SessionStateV1 {
                schema_version: 1,
                session_id,
                config,
                stats,
                prefix_sha256: result.base_sha256.clone(),
                warmed_prefix_sha256: None,
                base_sha256: result.base_sha256,
                prompt_version: PROMPT_VERSION.clone(),
                manifest: result.manifest,
                deltas: vec![],
                excluded_baseline_hashes: result.excluded_baseline_hashes,
                last_hashes,
                owners,
                needs_compaction: false,
            },
        };
        session.state.prefix_sha256 = session.digest();
        Ok(session)
    }
    pub(crate) fn into_snapshot(self) -> String {
        self.body
    }
    #[must_use]
    pub fn prefix_messages(&self) -> [Message; 2] {
        [
            Message {
                role: "system".into(),
                content: SYSTEM_PROMPT.into(),
            },
            Message {
                role: "user".into(),
                content: wrap_base_snapshot(&self.body, self.state.base_sha256.as_str()),
            },
        ]
    }
    pub(super) fn digest(&self) -> SnapshotSha256 {
        let mut bytes = vec![];
        for m in self.prefix_messages() {
            bytes.extend(m.role.bytes());
            bytes.push(0);
            bytes.extend(m.content.bytes());
            bytes.push(0);
        }
        SnapshotSha256::of_bytes(&bytes)
    }
    #[must_use]
    pub fn prefix_sha256(&self) -> &SnapshotSha256 {
        &self.state.prefix_sha256
    }
    #[must_use]
    pub fn prompt_cache_key(&self) -> PromptCacheKey {
        PromptCacheKey::from_prefix_sha(self.prefix_sha256())
    }
    #[must_use]
    pub fn render_tail(&self, query_block: &str) -> String {
        let deltas = if self.state.deltas.is_empty() {
            "<deltas/>".into()
        } else {
            format!(
                "<deltas>\n{}\n</deltas>",
                self.state
                    .deltas
                    .iter()
                    .map(Delta::render)
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        format!("{deltas}\n\n{query_block}")
    }
    #[must_use]
    pub fn build_messages(&self, query_block: &str) -> Vec<Message> {
        let mut messages = self.prefix_messages().to_vec();
        messages.push(Message {
            role: "user".into(),
            content: self.render_tail(query_block),
        });
        messages
    }
    #[must_use]
    pub fn status(&self) -> SessionStatus {
        self.state.status()
    }
    /// # Errors
    /// Propagates storage errors.
    pub fn save(&mut self) -> eyre::Result<()> {
        self.saved = Some(self.store.persist(self, self.saved.as_ref())?);
        self.saved_base_sha = Some(self.state.base_sha256.clone());
        Ok(())
    }
    fn install(&mut self, mut next: Self, c: &CancellationScope) -> eyre::Result<()> {
        c.bail_if_cancelled()?;
        let expected = if next.state.session_id == self.state.session_id {
            self.saved.as_ref()
        } else {
            next.saved_base_sha = None;
            None
        };
        next.saved = Some(next.store.persist(&next, expected)?);
        next.saved_base_sha = Some(next.state.base_sha256.clone());
        *self = next;
        Ok(())
    }
    /// # Errors
    /// Propagates cancellation, scan, token budget and storage errors.
    pub fn compact_snapshot(&mut self, c: &CancellationScope) -> eyre::Result<()> {
        let next = Self::packed(
            self.store.clone(),
            self.state.session_id.clone(),
            self.state.config.clone(),
            self.state.stats.clone(),
            c,
        )?;
        self.install(next, c)
    }
    // Only compare files owned by the selected roots. An empty peer prefix can
    // overlap another alias, so ownership cannot be inferred from path strings.
    fn append(
        &mut self,
        roots: &[NamedRoot],
        removed: Option<&RootAlias>,
        c: &CancellationScope,
    ) -> eyre::Result<bool> {
        let mut current = Files::new();
        let mut owners = Files::new();
        let mut unreadable_paths = BTreeMap::new();
        for root in roots {
            let (files, report) = scan_repo(root, self.state.config.max_data_file_bytes, c)?;
            if !report.unreadable_paths.is_empty() {
                unreadable_paths.insert(
                    root.alias.as_str(),
                    report.unreadable_paths.into_iter().collect::<BTreeSet<_>>(),
                );
            }
            for (path, text) in files {
                eyre::ensure!(
                    owners
                        .insert(path.clone(), root.alias.as_str().into())
                        .is_none(),
                    "duplicate snapshot path {path}"
                );
                current.insert(path, text);
            }
        }
        let mut paths: BTreeSet<_> = current.keys().cloned().collect();
        for (path, alias) in &self.state.owners {
            if removed.is_some_and(|a| a.as_str() == alias)
                || roots.iter().any(|r| r.alias.as_str() == alias)
            {
                paths.insert(path.clone());
            } else {
                eyre::ensure!(
                    !current.contains_key(path),
                    "snapshot path collision {path}"
                );
            }
        }
        let base = parse_snapshot_files(&self.body);
        let mut changes = vec![];
        let mut chunks = vec![];
        for path in paths {
            c.bail_if_cancelled()?;
            let text = current
                .get(&path)
                .map(|s| s.strip_suffix('\n').unwrap_or(s));
            if text.is_none()
                && let Some(owner) = self.state.owners.get(&path)
                && removed.is_none_or(|alias| alias.as_str() != owner)
                && let Some(unreadable) = unreadable_paths.get(owner.as_str())
                && (unreadable.contains(&path)
                    || unreadable.contains("")
                    || path
                        .match_indices('/')
                        .any(|(i, _)| unreadable.contains(&path[..=i])))
            {
                tracing::warn!(
                    "preserving previously tracked file after transient read error: {path}"
                );
                continue;
            }
            let new_hash = text.map(hash);
            if let Some(owner) = owners.remove(&path) {
                self.state.owners.insert(path.clone(), owner);
            } else {
                self.state.owners.remove(&path);
            }
            if self.state.last_hashes.get(&path) == new_hash.as_ref() {
                continue;
            }
            if let Some(h) = new_hash {
                self.state.last_hashes.insert(path.clone(), h);
            } else {
                self.state.last_hashes.remove(&path);
            }
            chunks.push(unified_file_diff(
                &path,
                base.get(&path).map(String::as_str),
                text,
            ));
            changes.push(path);
        }
        if changes.is_empty() {
            return Ok(false);
        }
        let mut delta = Delta {
            rev: self.state.deltas.len() + 1,
            changed_files: changes,
            diff_text: chunks.join("\n"),
            tokens: 0,
        };
        delta.tokens = self.store.counter.count(&delta.render());
        self.state.deltas.push(delta);
        self.state.needs_compaction |= self.state.delta_tokens() > COMPACTION_THRESHOLD_TOKENS
            || self.state.deltas.len() > COMPACTION_MAX_DELTAS;
        Ok(true)
    }
    fn check_budget(&self) -> eyre::Result<()> {
        let required = self
            .state
            .manifest
            .est_tokens
            .saturating_add(self.state.delta_tokens());
        let max_tokens = self.state.config.max_tokens.get();
        if required > max_tokens as usize {
            return Err(PackBudgetError {
                required,
                max_tokens,
            }
            .into());
        }
        Ok(())
    }
    /// # Errors
    /// Reports cancellation, scan, token budget and persistence failures.
    pub fn refresh(&mut self, c: &CancellationScope) -> eyre::Result<bool> {
        let mut next = self.clone();
        if !next.append(self.state.config.roots.as_slice(), None, c)? {
            return Ok(false);
        }
        next.check_budget()?;
        self.install(next, c)?;
        Ok(true)
    }
    fn change(&self, promote: Option<SessionId>) -> eyre::Result<Self> {
        let mut next = self.clone();
        if let Some(id) = promote {
            eyre::ensure!(
                id != self.state.session_id && !id.as_str().starts_with("auto-"),
                "promotion requires a new named session"
            );
            next.state.session_id = id;
        } else {
            eyre::ensure!(
                !self.state.session_id.as_str().starts_with("auto-"),
                "auto sessions require --promote-to"
            );
        }
        Ok(next)
    }
    fn repacked(self, c: &CancellationScope) -> eyre::Result<Self> {
        Self::packed(
            self.store,
            self.state.session_id,
            self.state.config,
            self.state.stats,
            c,
        )
    }
    /// # Errors
    /// Rejects duplicates, implicit auto-session changes, budget and storage failures.
    pub fn add_root(
        &mut self,
        mut root: NamedRoot,
        repack: bool,
        promote_to: Option<SessionId>,
        c: &CancellationScope,
    ) -> eyre::Result<()> {
        let mut next = self.change(promote_to)?;
        root.snapshot_prefix = format!("{}/", root.alias.as_str());
        let mut roots = self.state.config.roots.as_slice().to_vec();
        roots.push(root.clone());
        next.state.config.roots = RootSet::new(roots)?;
        if repack || !self.status().warmed {
            next = next.repacked(c)?;
        } else {
            next.append(&[root], None, c)?;
            next.check_budget()?;
        }
        self.install(next, c)
    }
    /// # Errors
    /// Rejects unknown or final roots and implicit auto-session changes.
    pub fn remove_root(
        &mut self,
        alias: &RootAlias,
        repack: bool,
        promote_to: Option<SessionId>,
        c: &CancellationScope,
    ) -> eyre::Result<()> {
        let mut next = self.change(promote_to)?;
        let mut roots = self.state.config.roots.as_slice().to_vec();
        let index = roots
            .iter()
            .position(|r| &r.alias == alias)
            .ok_or_else(|| eyre::eyre!("unknown root alias {}", alias.as_str()))?;
        roots.remove(index);
        next.state.config.roots = RootSet::new(roots)?;
        if repack || !self.status().warmed {
            next = next.repacked(c)?;
        } else {
            next.append(&[], Some(alias), c)?;
            next.state.needs_compaction = true;
        }
        self.install(next, c)
    }
}
