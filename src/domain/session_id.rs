use super::NamedRoot;
use super::RootRole;

#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct SessionId(String);

impl SessionId {
    /// # Errors
    /// Rejects invalid session id values.
    pub fn new(value: impl AsRef<str>) -> eyre::Result<Self> {
        let s = value.as_ref();
        eyre::ensure!(
            !s.is_empty()
                && !matches!(s, "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "invalid SessionId: {s:?}"
        );
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn auto_from_roots(roots: &[NamedRoot]) -> Self {
        use sha2::Digest;
        use sha2::Sha256;

        let mut normalized: Vec<_> = roots
            .iter()
            .map(|root| {
                let mut excludes = root.exclude_globs.clone();
                excludes.sort_unstable();
                let role_tag = match root.role {
                    RootRole::Peer => "peer",
                    RootRole::Dependency => "dependency",
                };
                (
                    root.path.as_path().as_os_str().as_encoded_bytes().to_vec(),
                    root.alias.as_str().to_owned(),
                    role_tag,
                    root.max_commits,
                    excludes,
                )
            })
            .collect();
        normalized.sort_unstable();

        let mut hash = Sha256::new();
        for (path_bytes, alias, role_tag, max_commits, excludes) in normalized {
            hash.update(&path_bytes);
            hash.update([0]);
            hash.update(alias.as_bytes());
            hash.update([0]);
            hash.update(role_tag.as_bytes());
            hash.update([0]);
            hash.update(max_commits.to_le_bytes());
            hash.update([0]);
            for glob in excludes {
                hash.update(glob.as_bytes());
                hash.update([1]);
            }
            hash.update([2]);
        }
        Self(format!("auto-{}", &format!("{:x}", hash.finalize())[..12]))
    }

    #[must_use]
    pub fn is_auto(&self) -> bool {
        self.0.strip_prefix("auto-").is_some_and(|s| {
            s.len() == 12
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_order_independent_and_sensitive_to_role_and_alias() -> eyre::Result<()> {
        let d = tempfile::tempdir()?;
        let e = tempfile::tempdir()?;
        let a = NamedRoot::parse_cli_spec(&format!("a={}", d.path().display()), RootRole::Peer)?;
        let b = NamedRoot::parse_cli_spec(&format!("b={}", e.path().display()), RootRole::Peer)?;
        let b_dep =
            NamedRoot::parse_cli_spec(&format!("b={}", e.path().display()), RootRole::Dependency)?;
        let b_renamed =
            NamedRoot::parse_cli_spec(&format!("other={}", e.path().display()), RootRole::Peer)?;

        let id = SessionId::auto_from_roots(&[a.clone(), b.clone()]);
        assert!(id.is_auto());
        assert_eq!(id, SessionId::auto_from_roots(&[b, a.clone()]));
        assert_ne!(id, SessionId::auto_from_roots(std::slice::from_ref(&a)));
        assert_ne!(id, SessionId::auto_from_roots(&[a.clone(), b_dep]));
        assert_ne!(id, SessionId::auto_from_roots(&[a, b_renamed]));
        Ok(())
    }
}
