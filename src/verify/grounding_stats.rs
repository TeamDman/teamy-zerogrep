use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct GroundingStats {
    pub total_raw: usize,
    pub exact: usize,
    pub shifted: usize,
    pub stripped: usize,
    pub grounding_rate: f64,
    pub commits_raw: usize,
    pub commits_verified: usize,
    pub commits_stripped: usize,
}

impl GroundingStats {
    pub fn add(&mut self, other: &Self) {
        self.total_raw += other.total_raw;
        self.exact += other.exact;
        self.shifted += other.shifted;
        self.stripped += other.stripped;
        self.commits_raw += other.commits_raw;
        self.commits_verified += other.commits_verified;
        self.commits_stripped += other.commits_stripped;
        self.finalize();
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "citation counts fit exactly in a double within any supported context"
    )]
    pub fn finalize(&mut self) {
        self.grounding_rate = if self.total_raw == 0 {
            1.0
        } else {
            let rate = (self.exact + self.shifted) as f64 / self.total_raw as f64;
            (rate * 10_000.0).round() / 10_000.0
        };
    }
}
