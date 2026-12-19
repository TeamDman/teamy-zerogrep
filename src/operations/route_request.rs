use crate::domain::SessionTarget;
use facet::Facet;
use std::path::PathBuf;

#[derive(Debug, Clone, Facet)]
pub struct RouteRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub task: String,
}
