use super::Delta;
use super::SessionStats;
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
    pub prompt_version: String,
    pub manifest: PackManifest,
    pub deltas: Vec<Delta>,
    pub stats: SessionStats,
    pub excluded_baseline_hashes: Files,
    pub last_hashes: Files,
    pub owners: Files,
    pub needs_compaction: bool,
}
