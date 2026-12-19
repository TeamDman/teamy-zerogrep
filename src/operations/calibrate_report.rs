#[derive(Debug, facet::Facet)]
pub struct CalibrateReport {
    pub multiplier: f64,
    pub source: String,
    pub persisted: bool,
}
