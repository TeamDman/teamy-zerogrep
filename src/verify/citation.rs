use facet::Facet;

#[derive(Debug, Clone, Default, PartialEq, Eq, Facet)]
pub struct Citation {
    pub file: String,
    #[facet(default)]
    pub start_line: usize,
    #[facet(default)]
    pub end_line: usize,
    #[facet(default)]
    pub symbol: String,
    #[facet(default)]
    pub quote: String,
    #[facet(default)]
    pub why: String,
}
