use super::SessionStats;
use super::SessionStatus;
use facet::Facet;

/// Lightweight metadata loaded from `session.json` without reading `base_snapshot.txt`.
#[derive(Debug, Clone, Facet)]
pub struct SessionMetadataSummary {
    pub status: SessionStatus,
    pub stats: SessionStats,
    pub max_tokens: u64,
    pub multiplier: f64,
    pub modified_unix_ms: Option<u64>,
}
