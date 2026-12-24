use crate::domain::SessionId;
use facet::Facet;
use std::path::PathBuf;

/// Unique repository/workspace root aggregated across persisted Repo-RAM sessions.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonWorkspaceSummary {
    pub path: PathBuf,
    pub aliases: Vec<String>,
    pub session_ids: Vec<SessionId>,
    pub exists_on_disk: bool,
    pub total_base_tokens: usize,
}
