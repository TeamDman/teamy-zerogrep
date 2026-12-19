use facet::Facet;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Facet)]
pub struct RouteInfo {
    pub route: String,
    pub fallback: String,
    pub confidence: Option<f64>,
    pub probabilities: BTreeMap<String, f64>,
    pub used_snap: bool,
    pub latency_s: f64,
    pub reason: String,
    pub primitive: Option<String>,
}

impl Default for RouteInfo {
    fn default() -> Self {
        Self {
            route: "savant_ram".into(),
            fallback: "savant_ram".into(),
            confidence: None,
            probabilities: BTreeMap::new(),
            used_snap: false,
            latency_s: 0.0,
            reason: String::new(),
            primitive: None,
        }
    }
}
