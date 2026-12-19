use super::GroundingStats;
use super::VerifiedCitation;
use facet::Facet;

#[derive(Debug, Clone, Default, Facet)]
pub struct GroundingResult {
    pub verified: Vec<VerifiedCitation>,
    pub stripped: Vec<VerifiedCitation>,
    pub stats: GroundingStats,
}
