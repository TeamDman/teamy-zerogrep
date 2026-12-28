use super::DaemonActiveQuery;
use super::DaemonCompletedQuery;
use super::DaemonSessionOverview;
use super::DaemonWorkspaceSummary;
use crate::activity::ActivitySnapshot;
use crate::build_version_info::BuildVersionInfo;
use crate::config::CredentialProviderKind;
use facet::Facet;
use std::path::PathBuf;

/// Read-only observability snapshot of the running daemon for the GUI and `daemon` diagnostics.
///
/// Never includes credentials or local IPC authentication nonces.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct DaemonObservabilitySnapshot {
    pub instance_id: String,
    pub pid: u32,
    pub endpoint: Option<String>,
    pub started_at_unix_ms: u64,
    pub uptime_ms: u64,
    pub captured_at_unix_ms: u64,
    pub app_home: PathBuf,
    pub cache_dir: PathBuf,
    pub default_state_dir: Option<PathBuf>,
    pub version: BuildVersionInfo,
    pub logged_in: bool,
    pub credential_provider: CredentialProviderKind,
    pub savant_model: String,
    pub snap_model: String,
    pub max_context_tokens: u64,
    pub max_input_tpm: u64,
    pub first_token_timeout_secs: u64,
    pub calibration_multiplier: f64,
    pub calibration_source: String,
    pub window_visible: bool,
    pub tray_active: bool,
    pub active_queries: Vec<DaemonActiveQuery>,
    pub recent_queries: Vec<DaemonCompletedQuery>,
    pub live_activity: ActivitySnapshot,
    pub sessions: Vec<DaemonSessionOverview>,
    pub workspaces: Vec<DaemonWorkspaceSummary>,
}
