use crate::verify::RouteInfo;
use facet::Facet;

#[derive(Debug, Clone, Facet)]
pub struct RouteReport {
    pub task: String,
    pub route: RouteInfo,
}
