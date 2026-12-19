use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use std::path::PathBuf;

#[derive(Debug)]
pub struct WarmRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub effort: ReasoningEffort,
}
