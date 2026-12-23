use super::Delta;
use super::PROMPT_VERSION;
use super::SessionStats;
use super::SessionStatus;
use super::session_version_preflight::SessionVersionPreflight;
use crate::domain::PromptCacheKey;
use crate::domain::SessionId;
use crate::domain::SnapshotSha256;
use crate::packer::Files;
use crate::packer::PackConfig;
use crate::packer::PackManifest;

#[derive(Debug, Clone, facet::Facet)]
pub struct SessionStateV1 {
    pub schema_version: u32,
    pub session_id: SessionId,
    #[facet(flatten)]
    pub config: PackConfig,
    pub base_sha256: SnapshotSha256,
    pub prefix_sha256: SnapshotSha256,
    #[facet(default)]
    pub warmed_prefix_sha256: Option<SnapshotSha256>,
    pub prompt_version: String,
    pub manifest: PackManifest,
    pub deltas: Vec<Delta>,
    pub stats: SessionStats,
    pub excluded_baseline_hashes: Files,
    pub last_hashes: Files,
    pub owners: Files,
    pub needs_compaction: bool,
}

impl SessionStateV1 {
    pub(super) fn parse(json: &str, id: &SessionId) -> eyre::Result<Self> {
        let version: SessionVersionPreflight = facet_json::from_str(json)?;
        eyre::ensure!(
            version.schema_version == 1,
            "unsupported session schema_version {}",
            version.schema_version
        );
        let state: Self = facet_json::from_str(json)?;
        eyre::ensure!(&state.session_id == id, "session id mismatch");
        SnapshotSha256::new(state.prefix_sha256.as_str())?;
        Ok(state)
    }

    pub(super) fn metadata(&self) -> eyre::Result<String> {
        let mut json = facet_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    pub(super) fn delta_tokens(&self) -> usize {
        self.deltas
            .iter()
            .map(|d| d.tokens)
            .fold(0, usize::saturating_add)
    }

    pub(super) fn status(&self) -> SessionStatus {
        SessionStatus {
            session_id: self.session_id.clone(),
            roots: self.config.roots.clone(),
            base_sha256: self.base_sha256.clone(),
            prefix_sha256: self.prefix_sha256.clone(),
            prompt_cache_key: PromptCacheKey::from_prefix_sha(&self.prefix_sha256)
                .as_str()
                .into(),
            prompt_version_matches: self.prompt_version == *PROMPT_VERSION,
            base_tokens: self.manifest.est_tokens,
            delta_count: self.deltas.len(),
            delta_tokens: self.delta_tokens(),
            calls: self.stats.calls,
            warmed: self.warmed_prefix_sha256.as_ref() == Some(&self.prefix_sha256),
            needs_compaction: self.needs_compaction,
        }
    }
}
