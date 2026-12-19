use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct ArchaeologyRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub question: String,
    pub effort: ReasoningEffort,
}
