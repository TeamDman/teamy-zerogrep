use crate::daemon::DaemonWorkspaceSummary;
use crate::domain::SessionId;
use facet::Facet;
use std::path::PathBuf;

/// Flattened, Facet-reflected table row for the `Workspaces` inventory view.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct ZeroGrepWorkspaceRow {
    pub aliases: String,
    pub path: PathBuf,
    pub disk_status: String,
    pub session_count: usize,
    pub sessions: String,
    pub primary_session_id: Option<String>,
    pub total_base_tokens: usize,
}

impl ZeroGrepWorkspaceRow {
    #[must_use]
    pub fn from_summary(summary: &DaemonWorkspaceSummary) -> Self {
        let aliases = if summary.aliases.is_empty() {
            "—".to_owned()
        } else {
            summary.aliases.join(", ")
        };
        let sessions = summary
            .session_ids
            .iter()
            .map(SessionId::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let primary_session_id = summary.session_ids.first().map(|id| id.as_str().to_owned());
        Self {
            aliases,
            path: summary.path.clone(),
            disk_status: if summary.exists_on_disk {
                "Present".to_owned()
            } else {
                "Missing".to_owned()
            },
            session_count: summary.session_ids.len(),
            sessions,
            primary_session_id,
            total_base_tokens: summary.total_base_tokens,
        }
    }
}
