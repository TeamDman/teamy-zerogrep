use super::SavantUsage;
use facet_value::Value;

#[derive(Debug, Default)]
pub struct SavantResult {
    pub choice_index: usize,
    pub content: String,
    pub parsed: Option<Value>,
    pub finish_reason: Option<String>,
    pub usage: SavantUsage,
    pub latency_s: f64,
    pub ttft_s: Option<f64>,
    pub cost_usd: f64,
    pub uncached_equivalent_usd: f64,
    pub reasoning_chars: usize,
    pub attempts: usize,
    pub max_tokens_used: usize,
    pub model: String,
    pub streamed: bool,
    pub tag: Option<String>,
}
impl SavantResult {
    pub(super) fn stopped(&self) -> bool {
        self.finish_reason.as_deref() == Some("stop") && !self.content.trim().is_empty()
    }
}
