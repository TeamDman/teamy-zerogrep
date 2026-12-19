use crate::domain::SessionTarget;
use std::path::PathBuf;

#[derive(Debug)]
pub struct CalibrateRequest {
    pub target: SessionTarget,
    pub state_dir: Option<PathBuf>,
    pub persist: bool,
}
