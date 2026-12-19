use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct SweepRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub effort: ReasoningEffort,
    pub rule: String,
    pub under: Option<String>,
    pub confirm: bool,
}
