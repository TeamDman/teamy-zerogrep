use facet::Facet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Facet)]
#[repr(u8)]
#[facet(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CitationStatus {
    Exact,
    Shifted,
    #[default]
    Ungrounded,
}
