use crate::verify::VerifiedCitation;
use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct VerifiedFinding {
    pub kind: String,
    pub claim: String,
    pub detail: String,
    pub citations: Vec<VerifiedCitation>,
    pub commits: Vec<String>,
    pub status: Option<String>,
    pub invariant: Option<String>,
    pub likely_breaks: Option<bool>,
    pub relevance: Option<f64>,
    pub support: Option<f64>,
    pub severity: Option<String>,
    pub severity_score: Option<f64>,
}
