use facet::Facet;

#[derive(Debug, Facet)]
pub struct ConfigShowReport {
    pub path: String,
    pub source: String,
    pub config: super::RedactedAppConfig,
}
