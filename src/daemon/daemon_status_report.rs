use super::DaemonSessionSummary;
use crate::build_version_info::BuildVersionInfo;
use crate::credentials::AuthStatusReport;
use facet::Facet;
use std::path::PathBuf;

/// Typed report returned by `teamy-zerogrep daemon status`.
///
/// Never exposes credentials or the local IPC authentication nonce.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonStatusReport {
    pub running: bool,
    pub reachable: bool,
    pub stale_discovery_cleaned: bool,
    pub endpoint: Option<String>,
    pub pid: Option<u32>,
    pub instance_id: Option<String>,
    pub protocol_version: Option<u32>,
    pub started_at_unix_ms: Option<u64>,
    pub uptime_ms: Option<u64>,
    pub in_flight_requests: usize,
    pub app_home: PathBuf,
    pub cache_dir: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub version: Option<BuildVersionInfo>,
    pub auth: Option<AuthStatusReport>,
    pub warm_sessions: Vec<DaemonSessionSummary>,
    pub note: String,
}
