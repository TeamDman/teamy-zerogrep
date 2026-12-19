use super::Adjudication;
use crate::operations::VerifiedFinding;
use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct AdjudicationOutcome {
    pub kept: Vec<VerifiedFinding>,
    pub dropped: Vec<VerifiedFinding>,
    pub info: Adjudication,
    pub abstain: bool,
    pub abstain_reason: String,
}

impl AdjudicationOutcome {
    pub(super) fn skipped(kept: Vec<VerifiedFinding>, note: String) -> Self {
        Self {
            info: Adjudication {
                kept_findings: kept.len(),
                note,
                ..Adjudication::default()
            },
            kept,
            ..Self::default()
        }
    }
}
