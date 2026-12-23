use super::CleanResult;
use directories_next::ProjectDirs;
use eyre::bail;
use eyre::ensure;
use std::env;
use std::fs;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;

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
        if let Some(override_dir) = env::var_os(super::APP_CACHE_ENV_VAR) {
            ensure!(
                !override_dir.to_string_lossy().trim().is_empty(),
                "{} must name a cache directory",
                super::APP_CACHE_ENV_VAR
            );
            return Ok(CacheHome(PathBuf::from(override_dir)));
        }
        if let Some(project_dirs) = ProjectDirs::from("", "TeamDman", super::APP_CACHE_DIR_NAME) {
            Ok(CacheHome(project_dirs.cache_dir().to_path_buf()))
        } else {
            bail!("Could not determine cache directory");
        }
    }

    /// Remove only recognized entries after inspecting the entire cache directory.
    ///
    /// # Errors
    ///
    /// Refuses filesystem roots, checkouts and unrelated entries. Propagates I/O failures.
    pub fn clean(&self) -> eyre::Result<CleanResult> {
        let cache_dir = self.0.as_path();
        let mut result = CleanResult {
            path: cache_dir.display().to_string(),
            entries_removed: 0,
        };

        if !cache_dir.try_exists()? {
            return Ok(result);
        }

        let canon = fs::canonicalize(cache_dir)?;
        ensure!(
            canon.parent().is_some(),
            "refusing to clean a filesystem root"
        );
        ensure!(
            !canon.join(".git").try_exists()?,
            "refusing to clean Git checkout {}",
            canon.display()
        );

        let mut entries = Vec::new();
        for entry in fs::read_dir(&canon)? {
            let entry = entry?;
            ensure!(
                matches!(
                    entry.file_name().to_str(),
                    Some("sessions" | "calibration.json" | "locks" | ".teamy-zerogrep-cache")
                ),
                "refusing to clean unrecognized cache entry {}",
                entry.path().display()
            );
            entries.push((entry.path(), entry.file_type()?));
        }
        for (path, file_type) in entries {
            if file_type.is_dir() {
                fs::remove_dir_all(&path)?;
            } else {
                fs::remove_file(&path)?;
            }
            result.entries_removed += 1;
        }

        if fs::read_dir(&canon)?.next().transpose()?.is_none() {
            fs::remove_dir(&canon)?;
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
    CacheHome::resolve()?.clean()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_refuses_checkout_before_touching_cache_entries() -> eyre::Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join(".git"))?;
        let file = root.path().join("calibration.json");
        fs::write(&file, "{}")?;
        let error = CacheHome(root.path().into()).clean().unwrap_err();
        assert!(error.to_string().contains("Git checkout"));
        assert_eq!(fs::read_to_string(file)?, "{}");
        Ok(())
    }

    #[test]
    fn clean_preflights_every_entry_before_removing_anything() -> eyre::Result<()> {
        let root = tempfile::tempdir()?;
        let sessions = root.path().join("sessions");
        fs::create_dir(&sessions)?;
        let unrelated = root.path().join("work.txt");
        fs::write(&unrelated, "preserve")?;
        let error = CacheHome(root.path().into()).clean().unwrap_err();
        assert!(error.to_string().contains("work.txt"));
        assert_eq!(fs::read_to_string(unrelated)?, "preserve");
        assert!(sessions.is_dir());
        Ok(())
    }

    #[test]
    fn clean_removes_files_and_nested_directories_in_isolated_cache() {
        let temp = tempfile::tempdir().expect("create cache fixture");
        let root = temp.path().join("cache");
        let nested = root.join("sessions").join("demo");
        fs::create_dir_all(&nested).expect("create nested fixture");
        fs::write(nested.join("session.json"), b"{}").expect("write nested file");
        fs::write(root.join("calibration.json"), b"{}").expect("write root file");

        let cache_home = CacheHome(root.clone());
        let report = cache_home.clean().expect("clean isolated cache");

        assert_eq!(report.entries_removed, 2);
        assert!(!root.exists());
        assert_eq!(cache_home.clean().unwrap().entries_removed, 0);
    }
}
