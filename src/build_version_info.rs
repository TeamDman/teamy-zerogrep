use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use facet::Facet;

/// Structured build and runtime identity for the running `teamy-zerogrep` binary.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct BuildVersionInfo {
    /// Crate/binary package name.
    pub name: String,
    /// Cargo package version (`CARGO_PKG_VERSION`).
    pub package_version: String,
    /// Short Git commit SHA compiled into the binary (`GIT_REVISION`).
    pub git_revision: String,
    /// Git branch or tag compiled into the binary (`GIT_BRANCH`).
    pub git_branch: String,
    /// Git worktree cleanliness at build time (`clean`, `dirty`, or `unknown`).
    pub worktree_status: String,
    /// Upstream repository URL (`GIT_REPOSITORY_URL`).
    pub repository_url: String,
    /// Unix epoch timestamp in seconds when the binary was built.
    pub build_timestamp_unix: Option<i64>,
    /// Human-readable build timestamp in the local timezone.
    pub built_at: String,
    /// Current operating-system process ID serving the CLI or MCP request.
    pub pid: u32,
    /// Resolved executable path reported by the OS, when available.
    pub executable_path: Option<String>,
}

impl BuildVersionInfo {
    /// Capture build metadata and process identity for the currently running binary.
    #[must_use]
    pub fn current() -> Self {
        let build_timestamp_unix =
            option_env!("BUILD_TIMESTAMP_UNIX").and_then(|value| value.parse::<i64>().ok());
        let built_at = build_timestamp_unix
            .and_then(|timestamp| DateTime::<Utc>::from_timestamp(timestamp, 0))
            .map_or_else(
                || "unknown build time".to_string(),
                |timestamp| {
                    timestamp
                        .with_timezone(&Local)
                        .format("%Y-%m-%d %H:%M:%S %Z")
                        .to_string()
                },
            );

        Self {
            name: env!("CARGO_PKG_NAME").to_string(),
            package_version: env!("CARGO_PKG_VERSION").to_string(),
            git_revision: env!("GIT_REVISION").to_string(),
            git_branch: env!("GIT_BRANCH").to_string(),
            worktree_status: env!("GIT_WORKTREE_STATUS").to_string(),
            repository_url: env!("GIT_REPOSITORY_URL").to_string(),
            build_timestamp_unix,
            built_at,
            pid: std::process::id(),
            executable_path: std::env::current_exe()
                .ok()
                .map(|path| path.display().to_string()),
        }
    }

    /// SemVer+build string exposed in MCP `initialize.serverInfo.version`.
    #[must_use]
    pub fn mcp_server_version() -> String {
        format!("{}+{}", env!("CARGO_PKG_VERSION"), env!("GIT_REVISION"))
    }

    /// Single-line version banner used by `--version`.
    #[must_use]
    pub fn cli_version_string(&self) -> String {
        format!(
            "{} (repo {}, branch {}, rev {}, worktree {}, built {})",
            self.package_version,
            self.repository_url,
            self.git_branch,
            self.git_revision,
            self.worktree_status,
            self.built_at,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_populates_embedded_metadata_and_roundtrips_json() -> eyre::Result<()> {
        let info = BuildVersionInfo::current();
        assert_eq!(info.name, env!("CARGO_PKG_NAME"));
        assert_eq!(info.package_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.git_revision, env!("GIT_REVISION"));
        assert_eq!(info.pid, std::process::id());
        assert!(BuildVersionInfo::mcp_server_version().contains(env!("GIT_REVISION")));
        assert!(info.cli_version_string().contains(env!("GIT_REVISION")));

        let json = facet_json::to_string(&info)?;
        let decoded: BuildVersionInfo = facet_json::from_str(&json)?;
        assert_eq!(decoded, info);
        Ok(())
    }
}
