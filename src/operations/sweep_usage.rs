use crate::subq::SnapResponse;
use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct SweepUsage {
    pub snap_calls: usize,
    pub questions: usize,
    pub input_tokens: usize,
    pub cost_usd: f64,
    pub latency_s: f64,
    pub errors: Vec<String>,
}

impl SweepUsage {
    pub(super) fn record(&mut self, response: &SnapResponse) {
        self.snap_calls += response.calls;
        self.questions += response.answers.len();
        self.input_tokens += response.input_tokens;
        self.cost_usd += response.cost_usd;
        self.latency_s += response.latency_s;
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.snap_calls += other.snap_calls;
        self.questions += other.questions;
        self.input_tokens += other.input_tokens;
        self.cost_usd += other.cost_usd;
        self.latency_s += other.latency_s;
        self.errors.extend(other.errors);
    }
}
