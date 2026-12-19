use facet::Facet;

#[derive(Debug, Facet)]
pub struct ConfigValidateReport {
    pub path: String,
    pub source: String,
    pub valid: bool,
}
