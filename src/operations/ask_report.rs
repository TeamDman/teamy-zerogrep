use super::LocateReport;
use super::OmniscientBrief;
use super::SweepReport;
use crate::verify::RouteInfo;
use facet::Facet;

#[derive(Debug, Clone, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum AskReport {
    Brief(Box<OmniscientBrief>),
    Locate {
        task: String,
        route: RouteInfo,
        result: Box<LocateReport>,
    },
    Sweep {
        task: String,
        route: RouteInfo,
        result: Box<SweepReport>,
    },
}
