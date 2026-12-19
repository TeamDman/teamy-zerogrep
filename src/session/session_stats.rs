#[derive(Debug, Clone, Default, facet::Facet)]
pub struct SessionStats {
    pub calls: usize,
    pub prompt_tokens: usize,
    pub cached_tokens: usize,
    pub completion_tokens: usize,
    pub cost_usd: f64,
}
