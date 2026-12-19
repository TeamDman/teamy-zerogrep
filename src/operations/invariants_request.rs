use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct InvariantsRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub diff_or_plan: String,
    pub effort: ReasoningEffort,
}
