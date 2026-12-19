#[derive(Debug, Clone, facet::Facet, PartialEq, Eq)]
pub struct Message {
    pub role: String,
    pub content: String,
}
