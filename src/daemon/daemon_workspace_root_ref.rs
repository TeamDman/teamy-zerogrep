use crate::domain::RootRole;
use facet::Facet;
use std::path::PathBuf;

/// One repository root belonging to a persisted Repo-RAM session.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonWorkspaceRootRef {
    pub alias: String,
    pub role: RootRole,
    pub path: PathBuf,
    pub exists_on_disk: bool,
}
