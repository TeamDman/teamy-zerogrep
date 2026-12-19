use super::RootAlias;
use super::RootDir;
use super::RootRole;
use std::path::Path;

pub const DEFAULT_PEER_MAX_COMMITS: u32 = 400;
pub const DEFAULT_DEPENDENCY_MAX_COMMITS: u32 = 0;

#[derive(facet::Facet, Debug, Clone, PartialEq, Eq)]
pub struct NamedRoot {
    pub alias: RootAlias,
    pub path: RootDir,
    pub role: RootRole,
    pub snapshot_prefix: String,
    pub max_commits: u32,
    pub exclude_globs: Vec<String>,
}

impl NamedRoot {
    fn split(spec: &str) -> (Option<&str>, &str) {
        match spec.split_once('=') {
            Some((alias, path)) if !alias.contains(['\\', '/', ':']) => (Some(alias), path),
            _ => (None, spec),
        }
    }

    /// A server must never resolve a client's path against its own working directory.
    pub(crate) fn parse_absolute_spec(spec: &str, role: RootRole) -> eyre::Result<Self> {
        let (_, path) = Self::split(spec);
        eyre::ensure!(
            Path::new(path).is_absolute(),
            "provide an absolute root path or ALIAS=absolute_path"
        );
        Self::parse_cli_spec(spec, role)
    }

    /// # Errors
    /// Rejects an invalid alias or inaccessible directory.
    pub fn parse_cli_spec(spec: &str, role: RootRole) -> eyre::Result<Self> {
        let (alias, path) = Self::split(spec);
        let path = RootDir::new(path)?;
        let alias = alias
            .map(RootAlias::new)
            .transpose()?
            .unwrap_or_else(|| RootAlias::from_dir_name(&path));
        let max_commits = match role {
            RootRole::Peer => DEFAULT_PEER_MAX_COMMITS,
            RootRole::Dependency => DEFAULT_DEPENDENCY_MAX_COMMITS,
        };
        Ok(Self {
            snapshot_prefix: format!("{}/", alias.as_str()),
            alias,
            path,
            role,
            max_commits,
            exclude_globs: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_aliases_from_windows_paths() {
        assert_eq!(NamedRoot::split(r"C:\foo"), (None, r"C:\foo"));
        assert_eq!(NamedRoot::split(r"docs=C:\foo"), (Some("docs"), r"C:\foo"));
        assert_eq!(NamedRoot::split(r"C:\foo=bar"), (None, r"C:\foo=bar"));
    }

    #[test]
    fn parse_cli_spec_applies_role_commit_defaults_and_alias() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let peer =
            NamedRoot::parse_cli_spec(&format!("docs={}", dir.path().display()), RootRole::Peer)?;
        assert_eq!(peer.alias.as_str(), "docs");
        assert_eq!(peer.snapshot_prefix, "docs/");
        assert_eq!(peer.max_commits, DEFAULT_PEER_MAX_COMMITS);

        let dep =
            NamedRoot::parse_cli_spec(&dir.path().display().to_string(), RootRole::Dependency)?;
        assert_eq!(dep.max_commits, DEFAULT_DEPENDENCY_MAX_COMMITS);
        assert!(dep.snapshot_prefix.ends_with('/'));
        Ok(())
    }
}
