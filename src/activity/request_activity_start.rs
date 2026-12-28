use super::ActivitySource;
use crate::daemon::DaemonOperation;
use crate::domain::SessionId;
use crate::domain::SessionTarget;

/// Initial non-secret metadata describing a newly started tracked request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestActivityStart {
    pub source: ActivitySource,
    pub tool_name: String,
    pub session_id: Option<SessionId>,
    pub target_summary: String,
    pub initial_route: Option<String>,
}

impl RequestActivityStart {
    /// Construct initial telemetry metadata from a typed [`DaemonOperation`].
    #[must_use]
    pub fn for_daemon_operation(source: ActivitySource, operation: &DaemonOperation) -> Self {
        let initial_route = match operation {
            DaemonOperation::Warm(_)
            | DaemonOperation::Brief(_)
            | DaemonOperation::Verify(_)
            | DaemonOperation::Blast(_)
            | DaemonOperation::Invariants(_)
            | DaemonOperation::Archaeology(_)
            | DaemonOperation::Calibrate(_) => Some("savant_ram".to_owned()),
            DaemonOperation::Locate(_) | DaemonOperation::Sweep(_) => Some("snap".to_owned()),
            _ => None,
        };
        Self {
            source,
            tool_name: operation.activity_tool_name().to_owned(),
            session_id: operation.session_id_hint(),
            target_summary: operation.target_summary(),
            initial_route,
        }
    }

    /// Construct initial telemetry metadata for a direct CLI or CTMP analysis invocation.
    #[must_use]
    pub fn for_target(
        source: ActivitySource,
        tool_name: impl Into<String>,
        target: &SessionTarget,
        detail: Option<&str>,
        initial_route: Option<&str>,
    ) -> Self {
        let session_id = Some(match target {
            SessionTarget::Named(id) => id.clone(),
            SessionTarget::AdHoc(roots) => SessionId::auto_from_roots(roots.as_slice()),
        });
        let target_label = match target {
            SessionTarget::Named(id) => id.as_str().to_owned(),
            SessionTarget::AdHoc(roots) => roots
                .as_slice()
                .iter()
                .map(|r| r.alias.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        };
        let target_summary = match detail.map(str::trim).filter(|s| !s.is_empty()) {
            Some(text) => format!("{target_label} · {}", truncate_summary(text)),
            None => target_label,
        };
        Self {
            source,
            tool_name: tool_name.into(),
            session_id,
            target_summary,
            initial_route: initial_route.map(str::to_owned),
        }
    }
}

fn truncate_summary(text: &str) -> String {
    let single: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single.chars();
    let prefix: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
