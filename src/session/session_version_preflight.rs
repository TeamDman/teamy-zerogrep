#[derive(facet::Facet)]
pub(super) struct SessionVersionPreflight {
    pub schema_version: u32,
}
