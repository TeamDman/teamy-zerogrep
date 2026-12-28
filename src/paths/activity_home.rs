use super::AppHome;
use directories_next::ProjectDirs;
use eyre::bail;
use eyre::ensure;
use std::env;
use std::fs;
use std::ops::Deref;
use std::path::Path;
use std::path::PathBuf;

/// Directory holding out-of-band live and recent request telemetry records.
///
/// Production runs resolve to `%LOCALAPPDATA%\TeamDman\teamy-zerogrep\activity` on Windows
/// (or the platform local data directory's `activity` subdirectory elsewhere), while isolated
/// test checkouts with an explicit [`AppHome`] override resolve under `<app_home>/activity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivityHome(pub PathBuf);

impl ActivityHome {
    /// Resolve the activity telemetry directory for the current process environment:
    /// * If [`super::APP_ACTIVITY_ENV_VAR`] is set, use that directory directly.
    /// * Else if [`super::APP_HOME_ENV_VAR`] is set, isolate activity under `<home>/activity`.
    /// * Otherwise use `%LOCALAPPDATA%\TeamDman\teamy-zerogrep\activity` on Windows
    ///   (or `<data_local_dir>/activity` on other platforms).
    ///
    /// # Errors
    /// Returns an error if an explicit override is blank or the platform local app-data directory
    /// cannot be determined.
    pub fn resolve() -> eyre::Result<Self> {
        if let Some(override_dir) = env::var_os(super::APP_ACTIVITY_ENV_VAR) {
            ensure!(
                !override_dir.to_string_lossy().trim().is_empty(),
                "{} must name an activity directory",
                super::APP_ACTIVITY_ENV_VAR
            );
            return Ok(Self(PathBuf::from(override_dir)));
        }
        if let Some(home_override) = env::var_os(super::APP_HOME_ENV_VAR) {
            ensure!(
                !home_override.to_string_lossy().trim().is_empty(),
                "{} must name a home directory",
                super::APP_HOME_ENV_VAR
            );
            return Ok(Self(PathBuf::from(home_override).join("activity")));
        }
        if let Some(project_dirs) = ProjectDirs::from("", "TeamDman", super::APP_HOME_DIR_NAME) {
            let local_data = project_dirs.data_local_dir();
            #[cfg(windows)]
            let base = local_data.parent().unwrap_or(local_data);
            #[cfg(not(windows))]
            let base = local_data;
            Ok(Self(base.join("activity")))
        } else {
            bail!("Could not determine local app-data directory for activity telemetry");
        }
    }

    /// Resolve the activity directory paired with a specific [`AppHome`].
    ///
    /// Non-default `AppHome` instances (such as temporary test homes) stay isolated under
    /// `<app_home>/activity` so tests never touch host telemetry files.
    #[must_use]
    pub fn for_app_home(home: &AppHome) -> Self {
        if let Some(override_dir) = env::var_os(super::APP_ACTIVITY_ENV_VAR)
            && !override_dir.to_string_lossy().trim().is_empty()
        {
            return Self(PathBuf::from(override_dir));
        }
        if !home.is_default() {
            return Self(home.0.join("activity"));
        }
        Self::resolve().unwrap_or_else(|_| Self(home.0.join("activity")))
    }

    /// Subdirectory storing one atomic JSON file per currently active request.
    #[must_use]
    pub fn active_dir(&self) -> PathBuf {
        self.0.join("active")
    }

    /// Subdirectory storing bounded recent completed/timed-out/failed/cancelled request files.
    #[must_use]
    pub fn recent_dir(&self) -> PathBuf {
        self.0.join("recent")
    }

    /// Path to an active request record file.
    #[must_use]
    pub fn active_record_path(&self, request_id: &str) -> PathBuf {
        self.active_dir().join(format!("{request_id}.json"))
    }

    /// Path to a recent completed/failed request record file.
    #[must_use]
    pub fn recent_record_path(&self, request_id: &str) -> PathBuf {
        self.recent_dir().join(format!("{request_id}.json"))
    }

    /// Ensure both `active/` and `recent/` directories exist.
    ///
    /// # Errors
    /// Propagates filesystem creation failures.
    pub fn ensure_dirs(&self) -> eyre::Result<()> {
        fs::create_dir_all(self.active_dir())?;
        fs::create_dir_all(self.recent_dir())?;
        Ok(())
    }
}

impl Deref for ActivityHome {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        self.0.as_path()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_app_home_isolates_activity_under_that_home() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = AppHome(dir.path().join("isolated-home"));
        let activity = ActivityHome::for_app_home(&home);
        assert_eq!(activity.0, home.0.join("activity"));
        assert_eq!(
            activity.active_dir(),
            home.0.join("activity").join("active")
        );
        assert_eq!(
            activity.recent_dir(),
            home.0.join("activity").join("recent")
        );
        assert_eq!(
            activity.active_record_path("req-1"),
            home.0.join("activity").join("active").join("req-1.json")
        );
        assert_eq!(
            activity.recent_record_path("req-1"),
            home.0.join("activity").join("recent").join("req-1.json")
        );
    }
}
