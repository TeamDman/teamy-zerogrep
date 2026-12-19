use super::SavantManyResult;
use super::SavantRequest;
use crate::domain::ReasoningEffort;
use facet::Facet;

#[derive(Facet, Debug)]
pub struct SavantLedgerEntry {
    pub event: String,
    pub model: String,
    pub tag: Option<String>,
    pub n: usize,
    pub prompt_tokens: usize,
    pub cached_tokens: usize,
    pub completion_tokens: usize,
    pub reasoning_tokens: usize,
    pub cache_hit_pct: f64,
    pub cost_usd: f64,
    pub latency_s: f64,
    pub ttft_s: Option<f64>,
    pub attempts: usize,
    pub max_tokens: usize,
    pub effort: ReasoningEffort,
    pub early_closed: bool,
    pub pacer_wait_s: f64,
}
impl SavantLedgerEntry {
    pub(super) fn new(
        request: &SavantRequest,
        result: &SavantManyResult,
        pacer_wait_s: f64,
    ) -> Self {
        let usage = result.usage;
        Self {
            event: "savant".into(),
            model: result.model.clone(),
            tag: result.tag.clone(),
            n: request.n,
            prompt_tokens: usage.prompt_tokens,
            cached_tokens: usage.cached_tokens,
            completion_tokens: usage.completion_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cache_hit_pct: usage.cache_hit_pct(),
            cost_usd: result.cost_usd,
            latency_s: result.latency_s,
            ttft_s: result.ttft_s,
            attempts: result.attempts,
            max_tokens: request.max_tokens,
            effort: request.reasoning_effort,
            early_closed: result.early_closed,
            pacer_wait_s,
        }
    }
}
