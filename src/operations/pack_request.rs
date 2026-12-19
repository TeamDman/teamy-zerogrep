use crate::packer::PackConfig;
use std::path::PathBuf;

#[derive(Debug)]
pub struct PackRequest {
    pub config: PackConfig,
    pub output: Option<PathBuf>,
}
