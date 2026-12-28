use crate::domain::SessionId;
use facet::Facet;

/// Read-only record of a recently completed, timed-out, cancelled, or failed daemon query.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct DaemonCompletedQuery {
    pub id: u64,
    pub request_id: Option<String>,
    pub operation: String,
    pub session_id: Option<SessionId>,
    pub target_summary: String,
    pub route: Option<String>,
    pub model: Option<String>,
    pub started_at_unix_ms: u64,
    pub finished_at_unix_ms: u64,
    pub duration_ms: u64,
    pub succeeded: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub prompt_tokens: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub compressed_output_tokens: Option<usize>,
    pub cost_usd: Option<f64>,
    pub diagnostic: Option<String>,
}
