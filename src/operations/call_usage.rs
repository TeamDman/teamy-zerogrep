use crate::session::SessionStats;
use crate::subq::SavantResult;
use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct CallUsage {
    pub prompt_tokens: usize,
    pub cached_tokens: usize,
    pub completion_tokens: usize,
    pub reasoning_tokens: usize,
    pub cache_hit_pct: f64,
    pub latency_s: f64,
    pub ttft_s: Option<f64>,
    pub cost_usd: f64,
    pub uncached_equivalent_usd: f64,
}

impl From<&SavantResult> for CallUsage {
    fn from(result: &SavantResult) -> Self {
        let usage = result.usage;
        Self {
            prompt_tokens: usage.prompt_tokens,
            cached_tokens: usage.cached_tokens,
            completion_tokens: usage.completion_tokens,
            reasoning_tokens: usage.reasoning_tokens,
            cache_hit_pct: usage.cache_hit_pct(),
            latency_s: result.latency_s,
            ttft_s: result.ttft_s,
            cost_usd: result.cost_usd,
            uncached_equivalent_usd: result.uncached_equivalent_usd,
        }
    }
}

impl From<&CallUsage> for SessionStats {
    fn from(usage: &CallUsage) -> Self {
        Self {
            calls: 1,
            prompt_tokens: usage.prompt_tokens,
            cached_tokens: usage.cached_tokens,
            completion_tokens: usage.completion_tokens,
            cost_usd: usage.cost_usd,
        }
    }
}
