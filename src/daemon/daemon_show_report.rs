use facet::Facet;

/// Typed report returned by `teamy-zerogrep daemon show`.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonShowReport {
    pub shown: bool,
    pub launched_window: bool,
    pub route: Option<String>,
    pub pid: Option<u32>,
    pub endpoint: Option<String>,
    pub note: String,
}
