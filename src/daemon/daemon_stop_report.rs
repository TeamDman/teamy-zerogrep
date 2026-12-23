use facet::Facet;

/// Typed report returned by `teamy-zerogrep daemon stop`.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonStopReport {
    pub stopped: bool,
    pub was_running: bool,
    pub stale_discovery_cleaned: bool,
    pub pid: Option<u32>,
    pub instance_id: Option<String>,
    pub endpoint: Option<String>,
    pub drained_requests: usize,
    pub note: String,
}
