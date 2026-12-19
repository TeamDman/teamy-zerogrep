use crate::session::SessionStatus;
use crate::subq::SavantUsage;

#[derive(Debug, facet::Facet)]
pub struct WarmReport {
    pub status: SessionStatus,
    pub usage: SavantUsage,
    pub cost_usd: f64,
    pub latency_s: f64,
}
