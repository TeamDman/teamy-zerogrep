use facet::Facet;

#[derive(Debug, Facet)]
pub struct AppConfigVersionPreflight {
    pub schema_version: u32,
}
