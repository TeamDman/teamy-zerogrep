use super::strict_schema::field;
use super::strict_schema::number;
use facet::Facet;
use facet_value::Value;
use std::ops::AddAssign;

#[derive(Default, Debug, Clone, Copy, Facet, PartialEq, Eq)]
pub struct SavantUsage {
    pub prompt_tokens: usize,
    pub cached_tokens: usize,
    pub completion_tokens: usize,
    pub reasoning_tokens: usize,
}
impl SavantUsage {
    #[must_use]
    pub fn from_api(usage: &Value) -> Self {
        let count = |v: &Value, k: &str| field(v, k).and_then(number).unwrap_or_default();
        let prompt_tokens = count(usage, "prompt_tokens");
        Self {
            prompt_tokens,
            cached_tokens: field(usage, "prompt_tokens_details")
                .map_or(0, |details| count(details, "cached_tokens"))
                .min(prompt_tokens),
            completion_tokens: count(usage, "completion_tokens"),
            reasoning_tokens: field(usage, "completion_tokens_details")
                .map_or(0, |details| count(details, "reasoning_tokens")),
        }
    }
    #[must_use]
    pub fn uncached_tokens(self) -> usize {
        self.prompt_tokens.saturating_sub(self.cached_tokens)
    }
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "API token counts fit exactly in the f64 mantissa"
    )]
    pub fn cache_hit_pct(self) -> f64 {
        100.0 * self.cached_tokens as f64 / self.prompt_tokens.max(1) as f64
    }
}
impl AddAssign for SavantUsage {
    fn add_assign(&mut self, rhs: Self) {
        self.prompt_tokens += rhs.prompt_tokens;
        self.cached_tokens += rhs.cached_tokens;
        self.completion_tokens += rhs.completion_tokens;
        self.reasoning_tokens += rhs.reasoning_tokens;
    }
}
