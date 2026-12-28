use crate::domain::SessionId;
use facet::Facet;

/// Read-only snapshot of one currently executing daemon query.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct DaemonActiveQuery {
    pub id: u64,
    pub request_id: Option<String>,
    pub operation: String,
    pub session_id: Option<SessionId>,
    pub target_summary: String,
    pub route: Option<String>,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub phase: String,
    pub phase_detail: Option<String>,
    pub started_at_unix_ms: u64,
    pub elapsed_ms: u64,
    pub last_progress_unix_ms: u64,
    pub last_sse_activity_unix_ms: Option<u64>,
    pub est_input_tokens: usize,
    pub chunks_received: u64,
    pub bytes_received: u64,
    pub reasoning_chars: usize,
    pub content_chars: usize,
    pub ttft_ms: Option<u64>,
    pub stall_deadline_s: Option<f64>,
    pub stall_remaining_ms: Option<u64>,
    pub attempt: usize,
    pub cancelling: bool,
}
