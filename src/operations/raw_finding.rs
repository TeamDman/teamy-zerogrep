use crate::verify::Citation;
use facet::Facet;

/// Model output before evidence is checked against the working tree.
#[derive(Debug, Facet)]
pub(super) struct RawFinding {
    pub kind: String,
    pub claim: String,
    #[facet(default)]
    pub detail: String,
    #[facet(default)]
    pub citations: Vec<Citation>,
    #[facet(default)]
    pub commits: Vec<String>,
    #[facet(default)]
    pub status: Option<String>,
    #[facet(default)]
    pub invariant: Option<String>,
    #[facet(default)]
    pub likely_breaks: Option<bool>,
}
