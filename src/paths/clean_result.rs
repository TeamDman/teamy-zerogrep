/// Result of a cache clean operation.
#[derive(facet::Facet, Debug, Default, PartialEq, Eq)]
pub struct CleanResult {
    /// Cache directory path that was cleaned.
    pub path: String,
    /// Number of cache entries removed.
    pub entries_removed: usize,
}
