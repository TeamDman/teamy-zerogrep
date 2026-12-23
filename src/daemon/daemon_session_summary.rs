use crate::domain::SessionId;
use facet::Facet;
use std::path::PathBuf;

/// Summary of one Repo-RAM session tracked in memory by the running daemon.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonSessionSummary {
    pub session_id: SessionId,
    pub state_dir: Option<PathBuf>,
    pub warmed: bool,
    pub delta_count: usize,
    pub calls: usize,
    pub prefix_sha256: Option<String>,
    pub prompt_cache_key: Option<String>,
    pub last_used_unix_ms: u64,
}
