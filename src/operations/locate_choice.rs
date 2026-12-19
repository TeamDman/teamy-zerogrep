use facet::Facet;

#[derive(Debug, Facet)]
pub(super) struct LocateChoice {
    pub file: String,
    #[facet(default)]
    pub role: Option<String>,
    pub why: String,
}
