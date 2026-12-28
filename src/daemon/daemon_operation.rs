use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::operations::ArchaeologyRequest;
use crate::operations::AskRequest;
use crate::operations::BlastRequest;
use crate::operations::BriefRequest;
use crate::operations::CalibrateRequest;
use crate::operations::InvariantsRequest;
use crate::operations::LocateRequest;
use crate::operations::RouteRequest;
use crate::operations::SessionRequest;
use crate::operations::SweepRequest;
use crate::operations::VerifyRequest;
use crate::operations::WarmRequest;
use facet::Facet;
use std::path::PathBuf;

/// Typed operation dispatched over the local daemon IPC channel.
#[derive(Debug, Clone, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonOperation {
    Status,
    Stop,
    ShowWindow {
        route: Option<String>,
    },
    Snapshot,
    AuthLogin,
    AuthStatus,
    AuthLogout,
    Session {
        request: SessionRequest,
        state_dir: Option<PathBuf>,
    },
    Locate(LocateRequest),
    Sweep(SweepRequest),
    Brief(BriefRequest),
    Verify(VerifyRequest),
    Blast(BlastRequest),
    Invariants(InvariantsRequest),
    Archaeology(ArchaeologyRequest),
    Route(RouteRequest),
    Ask(AskRequest),
    Warm(WarmRequest),
    Calibrate(CalibrateRequest),
}

impl DaemonOperation {
    /// Short operation label suitable for structured `tracing` fields and activity views.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Status => "daemon.status",
            Self::Stop => "daemon.stop",
            Self::ShowWindow { .. } => "daemon.show",
            Self::Snapshot => "daemon.snapshot",
            Self::AuthLogin => "auth.login",
            Self::AuthStatus => "auth.status",
            Self::AuthLogout => "auth.logout",
            Self::Session { .. } => "session",
            Self::Locate(_) => "locate",
            Self::Sweep(_) => "sweep",
            Self::Brief(_) => "brief",
            Self::Verify(_) => "verify",
            Self::Blast(_) => "blast",
            Self::Invariants(_) => "invariants",
            Self::Archaeology(_) => "archaeology",
            Self::Route(_) => "route",
            Self::Ask(_) => "ask",
            Self::Warm(_) => "warm",
            Self::Calibrate(_) => "calibrate",
        }
    }

    /// Canonical tool name used in out-of-band live activity telemetry records.
    #[must_use]
    pub const fn activity_tool_name(&self) -> &'static str {
        match self {
            Self::Status => "daemon_status",
            Self::Stop => "daemon_stop",
            Self::ShowWindow { .. } => "daemon_show",
            Self::Snapshot => "daemon_snapshot",
            Self::AuthLogin => "auth_login",
            Self::AuthStatus => "auth_status",
            Self::AuthLogout => "auth_logout",
            Self::Session { .. } => "session",
            Self::Locate(_) => "locate",
            Self::Sweep(_) => "sweep",
            Self::Brief(_) => "surgical_brief",
            Self::Verify(_) => "verify_change",
            Self::Blast(_) => "blast_radius",
            Self::Invariants(_) => "check_invariants",
            Self::Archaeology(_) => "git_archaeology",
            Self::Route(_) => "route",
            Self::Ask(_) => "smart_query",
            Self::Warm(_) => "warm",
            Self::Calibrate(_) => "calibrate",
        }
    }

    /// Whether this operation should appear in the daemon's active/recent query tracker.
    #[must_use]
    pub const fn tracks_activity(&self) -> bool {
        !matches!(
            self,
            Self::Status | Self::Stop | Self::ShowWindow { .. } | Self::Snapshot | Self::AuthStatus
        )
    }

    /// Associated Repo-RAM session ID when the request targets a session or explicit root set.
    #[must_use]
    pub fn session_id_hint(&self) -> Option<SessionId> {
        match self {
            Self::Locate(r) => Some(target_session_id(&r.target)),
            Self::Sweep(r) => Some(target_session_id(&r.target)),
            Self::Brief(r) => Some(target_session_id(&r.target)),
            Self::Verify(r) => Some(target_session_id(&r.target)),
            Self::Blast(r) => Some(target_session_id(&r.target)),
            Self::Invariants(r) => Some(target_session_id(&r.target)),
            Self::Archaeology(r) => Some(target_session_id(&r.target)),
            Self::Route(r) => Some(target_session_id(&r.target)),
            Self::Ask(r) => Some(target_session_id(&r.target)),
            Self::Warm(r) => Some(target_session_id(&r.target)),
            Self::Calibrate(r) => Some(target_session_id(&r.target)),
            Self::Session { request, .. } => match request {
                SessionRequest::List => None,
                SessionRequest::Create(id, _)
                | SessionRequest::Status(id)
                | SessionRequest::Add(id, ..)
                | SessionRequest::Remove(id, ..)
                | SessionRequest::Compact(id)
                | SessionRequest::Delete(id) => Some(id.clone()),
            },
            Self::Status
            | Self::Stop
            | Self::ShowWindow { .. }
            | Self::Snapshot
            | Self::AuthLogin
            | Self::AuthStatus
            | Self::AuthLogout => None,
        }
    }

    /// Concise, non-secret human summary of what this operation is targeting.
    #[must_use]
    pub fn target_summary(&self) -> String {
        match self {
            Self::Locate(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.task)
            ),
            Self::Sweep(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.rule)
            ),
            Self::Brief(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.task)
            ),
            Self::Verify(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.task)
            ),
            Self::Blast(r) => describe_target(&r.target),
            Self::Invariants(r) => describe_target(&r.target),
            Self::Archaeology(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.question)
            ),
            Self::Route(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.task)
            ),
            Self::Ask(r) => format!(
                "{} · {}",
                describe_target(&r.target),
                truncate_line(&r.task)
            ),
            Self::Warm(r) => format!("warm {}", describe_target(&r.target)),
            Self::Calibrate(r) => format!("calibrate {}", describe_target(&r.target)),
            Self::Session { request, .. } => match request {
                SessionRequest::List => "list sessions".to_owned(),
                SessionRequest::Create(id, _) => format!("create {}", id.as_str()),
                SessionRequest::Status(id) => format!("status {}", id.as_str()),
                SessionRequest::Add(id, ..) => format!("add root to {}", id.as_str()),
                SessionRequest::Remove(id, ..) => format!("remove root from {}", id.as_str()),
                SessionRequest::Compact(id) => format!("compact {}", id.as_str()),
                SessionRequest::Delete(id) => format!("delete {}", id.as_str()),
            },
            Self::ShowWindow { route } => route
                .as_deref()
                .map_or_else(|| "show window".to_owned(), |r| format!("show {r}")),
            Self::Status
            | Self::Stop
            | Self::Snapshot
            | Self::AuthLogin
            | Self::AuthStatus
            | Self::AuthLogout => self.label().to_owned(),
        }
    }
}

fn target_session_id(target: &SessionTarget) -> SessionId {
    match target {
        SessionTarget::Named(id) => id.clone(),
        SessionTarget::AdHoc(roots) => SessionId::auto_from_roots(roots.as_slice()),
    }
}

fn describe_target(target: &SessionTarget) -> String {
    match target {
        SessionTarget::Named(id) => id.as_str().to_owned(),
        SessionTarget::AdHoc(roots) => roots
            .as_slice()
            .iter()
            .map(|r| r.alias.as_str())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

fn truncate_line(text: &str) -> String {
    let single: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single.chars();
    let prefix: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}
