use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct WarmRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub effort: ReasoningEffort,
}
