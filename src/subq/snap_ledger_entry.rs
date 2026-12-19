use facet::Facet;

/// Usage from one billed Snap batch. State, questions and answers stay out of the ledger.
#[derive(Debug, Facet)]
pub struct SnapLedgerEntry {
    pub event: String,
    pub model: String,
    pub tag: Option<String>,
    pub questions: usize,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub latency_s: f64,
    pub cost_usd: f64,
    pub attempts: usize,
}
