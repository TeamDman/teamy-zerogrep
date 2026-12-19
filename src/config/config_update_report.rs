use facet::Facet;

#[derive(Debug, Facet)]
pub struct ConfigUpdateReport {
    pub path: String,
    pub updated: bool,
}
