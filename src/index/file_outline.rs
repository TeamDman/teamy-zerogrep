use super::FunctionUnit;
use facet::Facet;

#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct FileOutline {
    pub path: String,
    pub outline: String,
    pub lines: usize,
    pub functions: Vec<FunctionUnit>,
    pub language: String,
}
