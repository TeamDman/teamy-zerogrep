use super::SavantResult;
use super::SavantUsage;

#[derive(Debug)]
pub struct SavantManyResult {
    /// Per-choice usage and cost are zero. The server bills the batch once.
    pub results: Vec<SavantResult>,
    pub usage: SavantUsage,
    pub cost_usd: f64,
    pub uncached_equivalent_usd: f64,
    pub latency_s: f64,
    pub ttft_s: Option<f64>,
    pub attempts: usize,
    pub model: String,
    pub streamed: bool,
    pub tag: Option<String>,
    pub errors: Vec<String>,
    pub early_closed: bool,
}
