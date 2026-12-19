use super::NamedRoot;
use std::collections::HashSet;

/// Validated, non-empty set of roots with unique aliases and canonical directories.
#[derive(facet::Facet, Debug, Clone, PartialEq, Eq)]
#[facet(transparent)]
pub struct RootSet(Vec<NamedRoot>);

impl RootSet {
    /// # Errors
    /// Rejects empty root sets, duplicate aliases, and duplicate canonical directories.
    pub fn new(roots: Vec<NamedRoot>) -> eyre::Result<Self> {
        eyre::ensure!(!roots.is_empty(), "at least one root is required");
        let mut aliases = HashSet::new();
        let mut paths = HashSet::new();
        for root in &roots {
            eyre::ensure!(
                aliases.insert(&root.alias),
                "duplicate root alias: {}",
                root.alias.as_str()
            );
            eyre::ensure!(
                paths.insert(&root.path),
                "duplicate root directory: {}",
                root.path.as_path().display()
            );
        }
        Ok(Self(roots))
    }

    #[must_use]
    pub fn as_slice(&self) -> &[NamedRoot] {
        &self.0
    }

    #[must_use]
    pub fn into_vec(self) -> Vec<NamedRoot> {
        self.0
    }
}
