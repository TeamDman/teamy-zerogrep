use super::DaemonWorkspaceRootRef;
use crate::domain::SessionId;
use facet::Facet;
use std::path::PathBuf;

/// Read-only overview of one persisted Repo-RAM session combined with live daemon memory state.
#[derive(Debug, Clone, PartialEq, Facet)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Flat read-only session cache and health flags mirrored directly from SessionStatus"
)]
pub struct DaemonSessionOverview {
    pub session_id: SessionId,
    pub state_dir: Option<PathBuf>,
    pub roots: Vec<DaemonWorkspaceRootRef>,
    pub warmed: bool,
    pub in_memory_warm: bool,
    pub prompt_version_matches: bool,
    pub needs_compaction: bool,
    pub base_tokens: usize,
    pub delta_tokens: usize,
    pub delta_count: usize,
    pub max_tokens: u64,
    pub calls: usize,
    pub prompt_tokens: usize,
    pub cached_tokens: usize,
    pub completion_tokens: usize,
    pub cost_usd: f64,
    pub prefix_sha256: Option<String>,
    pub prompt_cache_key: Option<String>,
    pub last_used_unix_ms: Option<u64>,
    pub active_query_count: usize,
}
