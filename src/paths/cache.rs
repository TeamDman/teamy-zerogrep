use directories_next::ProjectDirs;
use eyre::bail;
use facet::Facet;
use std::env;
use std::fs;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;
use std::sync::LazyLock;
use tracing::warn;

/// The cache home directory for rebuildable snapshots, sessions, and telemetry.
/// This MUST NOT be used within functions outside of a top-level resolution function; any function relying on
/// a [`CacheHome`] must take it as a parameter to ensure testing is straightforward.
pub static CACHE_DIR: LazyLock<CacheHome> = LazyLock::new(|| match CacheHome::resolve() {
    Ok(c) => c,
    Err(e) => {
        warn!("Failed to resolve cache home: {}", e);
        CacheHome(env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
    }
});

/// Helper that resolves the application cache directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheHome(pub PathBuf);

impl CacheHome {
    /// Resolve the `CacheHome` according to:
    /// * If [`super::APP_CACHE_ENV_VAR`] env var is set, use that directory
    /// * Otherwise use the platform `ProjectDirs::cache_dir()`
    ///
    /// # Errors
    ///
    /// This function will return an error if the cache directory cannot be determined.
    pub fn resolve() -> eyre::Result<CacheHome> {
        if let Ok(override_dir) = env::var(super::APP_CACHE_ENV_VAR) {
            return Ok(CacheHome(PathBuf::from(override_dir)));
        }
        if let Some(project_dirs) = ProjectDirs::from("", "TeamDman", super::APP_CACHE_DIR_NAME) {
            Ok(CacheHome(project_dirs.cache_dir().to_path_buf()))
        } else {
            bail!("Could not determine cache directory");
        }
    }

    /// Clean all entries inside this cache directory.
    ///
    /// # Errors
    ///
    /// This function will return an error if removing files or directories fails.
    pub fn clean(&self) -> eyre::Result<CleanResult> {
        let cache_dir = self.0.as_path();
        let mut result = CleanResult {
            path: cache_dir.display().to_string(),
            entries_removed: 0,
        };

        if !cache_dir.exists() {
            return Ok(result);
        }

        for entry in fs::read_dir(cache_dir)? {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_file(&path)?;
            }
            result.entries_removed += 1;
        }

        if fs::read_dir(cache_dir)?.next().is_none() {
            fs::remove_dir(cache_dir)?;
        }

        Ok(result)
    }
}

impl Deref for CacheHome {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        self.0.as_path()
    }
}

/// Clean the default cache directory.
///
/// # Errors
///
/// This function will return an error if removing files or directories fails.
pub fn clean_cache() -> eyre::Result<CleanResult> {
    CACHE_DIR.clean()
}

/// Result of a cache clean operation.
#[derive(Facet, Debug, Default, PartialEq, Eq)]
pub struct CleanResult {
    /// Cache directory path that was cleaned.
    pub path: String,
    /// Number of cache entries removed.
    pub entries_removed: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::process;

    #[test]
    fn clean_removes_files_and_nested_directories_in_isolated_cache() {
        let unique = format!(
            "teamy-zerogrep-cache-test-{}-{}",
            process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        );
        let root = env::temp_dir().join(unique);
        let nested = root.join("sessions").join("demo");
        fs::create_dir_all(&nested).expect("create nested fixture");
        fs::write(nested.join("session.json"), b"{}").expect("write nested file");
        fs::write(root.join("calibration.json"), b"{}").expect("write root file");

        let cache_home = CacheHome(root.clone());
        let report = cache_home.clean().expect("clean isolated cache");

        assert_eq!(report.entries_removed, 2);
        assert!(!root.exists());
    }
}
