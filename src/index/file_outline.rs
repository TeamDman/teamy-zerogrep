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

impl FileOutline {
    /// Python also tracks block ends in the indentation-based fallback.
    /// Generic "code" outlines only know where the next definition starts.
    pub(crate) fn has_exact_spans(&self) -> bool {
        matches!(
            self.language.as_str(),
            "python" | "rust" | "typescript" | "tsx" | "javascript" | "go"
        )
    }
}
