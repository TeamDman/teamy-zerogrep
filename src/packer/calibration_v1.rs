#[derive(facet::Facet)]
pub(super) struct CalibrationV1 {
    pub schema_version: u32,
    pub multiplier: f64,
    pub source: String,
}
