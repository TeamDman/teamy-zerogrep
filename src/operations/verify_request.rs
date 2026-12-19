use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct VerifyRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub task: String,
    pub diff: String,
    pub effort: ReasoningEffort,
}
