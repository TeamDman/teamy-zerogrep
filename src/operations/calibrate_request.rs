use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct CalibrateRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub persist: bool,
}
