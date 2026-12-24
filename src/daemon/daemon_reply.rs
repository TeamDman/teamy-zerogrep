use super::DaemonObservabilitySnapshot;
use super::DaemonShowReport;
use super::DaemonStatusReport;
use super::DaemonStopReport;
use crate::credentials::AuthStatusReport;
use crate::operations::AskReport;
use crate::operations::CalibrateReport;
use crate::operations::LocateReport;
use crate::operations::OmniscientBrief;
use crate::operations::RouteReport;
use crate::operations::SessionReport;
use crate::operations::SweepReport;
use crate::operations::WarmReport;
use facet::Facet;

/// Typed result payload returned by a successful daemon RPC call.
#[derive(Debug, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonReply {
    Status(Box<DaemonStatusReport>),
    Stop(DaemonStopReport),
    Show(DaemonShowReport),
    Snapshot(Box<DaemonObservabilitySnapshot>),
    Auth(AuthStatusReport),
    Session(SessionReport),
    Locate(LocateReport),
    Sweep(SweepReport),
    Brief(Box<OmniscientBrief>),
    Route(RouteReport),
    Ask(Box<AskReport>),
    Warm(WarmReport),
    Calibrate(CalibrateReport),
}
