use super::NamedRoot;
use super::RootSet;
use super::SessionId;

/// Explicit session target: either a named/persisted session ID or a validated ad-hoc root set.
#[derive(Debug, Clone, PartialEq, Eq, facet::Facet)]
#[repr(u8)]
pub enum SessionTarget {
    Named(SessionId),
    AdHoc(RootSet),
}

impl SessionTarget {
    #[must_use]
    pub const fn by_id(id: SessionId) -> Self {
        Self::Named(id)
    }

    /// # Errors
    /// Rejects empty or ambiguous root sets.
    pub fn ad_hoc(roots: Vec<NamedRoot>) -> eyre::Result<Self> {
        Ok(Self::AdHoc(RootSet::new(roots)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RootRole;

    #[test]
    fn rejects_empty_and_duplicate_roots() -> eyre::Result<()> {
        let d = tempfile::tempdir()?;
        let e = tempfile::tempdir()?;
        let a = NamedRoot::parse_cli_spec(&format!("a={}", d.path().display()), RootRole::Peer)?;
        let b = NamedRoot::parse_cli_spec(&format!("b={}", e.path().display()), RootRole::Peer)?;

        let _ = SessionTarget::ad_hoc(vec![]).unwrap_err();
        let valid = SessionTarget::ad_hoc(vec![a.clone(), b.clone()])?;
        assert!(matches!(valid, SessionTarget::AdHoc(set) if set.as_slice().len() == 2));

        let dup_path = SessionTarget::ad_hoc(vec![
            a.clone(),
            NamedRoot {
                path: a.path.clone(),
                ..b.clone()
            },
        ])
        .unwrap_err();
        assert!(dup_path.to_string().contains("duplicate root directory"));

        let dup_alias = SessionTarget::ad_hoc(vec![
            a.clone(),
            NamedRoot {
                alias: a.alias,
                ..b
            },
        ])
        .unwrap_err();
        assert!(dup_alias.to_string().contains("duplicate root alias"));
        Ok(())
    }
}
