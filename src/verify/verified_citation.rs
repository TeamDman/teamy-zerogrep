use super::Citation;
use super::CitationStatus;
use facet::Facet;

#[derive(Debug, Clone, Default, PartialEq, Eq, Facet)]
pub struct VerifiedCitation {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub symbol: String,
    pub quote: String,
    pub why: String,
    pub status: CitationStatus,
    pub original_start: usize,
    pub original_end: usize,
    pub resolved_path: String,
    pub evidence: String,
    pub snippet: Option<String>,
    pub reason: String,
}

impl From<&Citation> for VerifiedCitation {
    fn from(c: &Citation) -> Self {
        Self {
            file: c.file.clone(),
            start_line: c.start_line,
            end_line: c.end_line,
            symbol: c.symbol.clone(),
            quote: c.quote.clone(),
            why: c.why.clone(),
            original_start: c.start_line,
            original_end: c.end_line,
            ..Self::default()
        }
    }
}
