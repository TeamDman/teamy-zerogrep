use facet::Facet;

/// One definition, with a one-based, inclusive line span in the scanned file.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct FunctionUnit {
    pub file: String,
    pub qualname: String,
    pub start: usize,
    pub end: usize,
    pub kind: String,
    /// First decorator line, or the definition line for an undecorated unit.
    pub first: usize,
}

impl FunctionUnit {
    #[must_use]
    pub fn name(&self) -> &str {
        self.qualname.rsplit('.').next().unwrap_or_default()
    }
}
