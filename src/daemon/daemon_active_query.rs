use crate::domain::SessionId;
use facet::Facet;

/// Read-only snapshot of one currently executing daemon query.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct DaemonActiveQuery {
    pub id: u64,
    pub operation: String,
    pub session_id: Option<SessionId>,
    pub target_summary: String,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub phase: String,
    pub started_at_unix_ms: u64,
    pub elapsed_ms: u64,
    pub last_progress_unix_ms: u64,
    pub est_input_tokens: usize,
    pub reasoning_chars: usize,
    pub content_chars: usize,
    pub ttft_ms: Option<u64>,
    pub stall_deadline_s: Option<f64>,
    pub stall_remaining_ms: Option<u64>,
    pub attempt: usize,
    pub cancelling: bool,
}
