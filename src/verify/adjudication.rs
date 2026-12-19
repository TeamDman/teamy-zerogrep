use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct Adjudication {
    pub adjudicated: bool,
    pub sufficient_evidence: Option<f64>,
    pub dropped_findings: usize,
    pub kept_findings: usize,
    pub snap_latency_s: f64,
    pub snap_cost_usd: f64,
    pub note: String,
}
