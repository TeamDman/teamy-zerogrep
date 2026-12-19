use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct LocateRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub effort: ReasoningEffort,
    pub task: String,
    pub deep: bool,
    pub precise: bool,
    pub hydrate: bool,
    /// Zero or omitted keeps the standard relevance cutoff.
    pub max_files: Option<usize>,
}
