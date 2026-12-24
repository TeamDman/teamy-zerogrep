use std::time::Instant;

/// Incremental runtime progress reported by an in-flight SubQ request.
///
/// Never includes prompt text, reasoning text, or credentials.
#[derive(Debug, Clone)]
pub struct SubqProgressEvent {
    pub phase: String,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub tag: Option<String>,
    pub attempt: usize,
    pub received_headers: bool,
    pub est_input_tokens: usize,
    pub reasoning_chars: usize,
    pub content_chars: usize,
    pub ttft_s: Option<f64>,
    pub deadline_s: Option<f64>,
    pub deadline_at: Option<Instant>,
    pub prompt_tokens: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
}
