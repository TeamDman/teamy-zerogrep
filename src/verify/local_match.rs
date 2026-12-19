use facet::Facet;

#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct LocalMatch {
    pub path: String,
    pub line: usize,
    pub text: String,
}
