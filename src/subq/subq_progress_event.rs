use std::time::Instant;

/// Incremental runtime progress reported by an in-flight SubQ request.
///
/// Never includes prompt text, reasoning text, or credentials.
#[derive(Debug, Clone)]
pub struct SubqProgressEvent {
    pub phase: String,
    pub route: Option<String>,
    pub phase_detail: Option<String>,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub tag: Option<String>,
    pub attempt: usize,
    pub received_headers: bool,
    pub sse_activity: bool,
    pub est_input_tokens: usize,
    pub chunks_delta: u64,
    pub bytes_delta: u64,
    pub reasoning_chars: usize,
    pub content_chars: usize,
    pub ttft_s: Option<f64>,
    pub deadline_s: Option<f64>,
    pub deadline_at: Option<Instant>,
    pub prompt_tokens: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
}

impl SubqProgressEvent {
    /// Build a phase-only progress event for pre-HTTP preparation or routing steps.
    #[must_use]
    pub fn phase(
        phase: impl Into<String>,
        route: Option<impl Into<String>>,
        detail: Option<impl Into<String>>,
    ) -> Self {
        Self {
            phase: phase.into(),
            route: route.map(Into::into),
            phase_detail: detail.map(Into::into),
            model: None,
            endpoint: None,
            tag: None,
            attempt: 0,
            received_headers: false,
            sse_activity: false,
            est_input_tokens: 0,
            chunks_delta: 0,
            bytes_delta: 0,
            reasoning_chars: 0,
            content_chars: 0,
            ttft_s: None,
            deadline_s: None,
            deadline_at: None,
            prompt_tokens: None,
            cached_tokens: None,
            completion_tokens: None,
        }
    }
}
