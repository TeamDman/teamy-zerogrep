use super::raw_finding::RawFinding;
use facet::Facet;

#[derive(Debug, Facet)]
pub(super) struct RawBrief {
    #[facet(default)]
    pub abstain: bool,
    #[facet(default)]
    pub abstain_reason: String,
    #[facet(default)]
    pub summary: String,
    pub findings: Vec<RawFinding>,
    #[facet(default)]
    pub plan_steps: Vec<String>,
    #[facet(default)]
    pub recommended_tests: Vec<String>,
    #[facet(default)]
    pub verdict: Option<String>,
    #[facet(default)]
    pub risk_level: Option<String>,
}
