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
    /// Short operation label suitable for structured `tracing` fields.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Status => "daemon.status",
            Self::Stop => "daemon.stop",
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
}
