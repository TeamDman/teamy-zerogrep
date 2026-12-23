use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SnapshotSha256;

#[derive(Debug, Clone, facet::Facet)]
pub struct SessionStatus {
    pub session_id: SessionId,
    pub roots: RootSet,
    pub base_sha256: SnapshotSha256,
    pub prefix_sha256: SnapshotSha256,
    pub prompt_cache_key: String,
    pub prompt_version_matches: bool,
    pub base_tokens: usize,
    pub delta_tokens: usize,
    pub delta_count: usize,
    pub needs_compaction: bool,
    pub calls: usize,
    pub warmed: bool,
}
