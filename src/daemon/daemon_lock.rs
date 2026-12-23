use super::DaemonDiscovery;
use crate::paths::AppHome;
use eyre::WrapErr;
use std::fs::File;
use std::fs::OpenOptions;
use std::fs::TryLockError;
use std::path::PathBuf;

/// Filename of the OS-enforced singleton lock in `AppHome`.
pub const DAEMON_LOCK_FILE_NAME: &str = "daemon.lock";

/// Exclusive OS file lock proving singleton ownership of a `teamy-zerogrep` daemon per `AppHome`.
///
/// The OS releases this lock automatically if the daemon exits or crashes, allowing clients and
/// future daemon startups to detect and clean stale discovery metadata without PID races.
#[derive(Debug)]
pub struct DaemonLock {
    _file: File,
    path: PathBuf,
}

impl DaemonLock {
    #[must_use]
    pub fn path(home: &AppHome) -> PathBuf {
        home.file_path(DAEMON_LOCK_FILE_NAME)
    }

    /// Attempt to acquire exclusive ownership of this `AppHome`'s daemon lock without blocking.
    ///
    /// Returns `Ok(None)` when another live daemon already holds the lock.
    ///
    /// # Errors
    /// Propagates filesystem creation or OS locking errors.
    pub fn try_acquire(home: &AppHome) -> eyre::Result<Option<Self>> {
        home.ensure_dir()?;
        let path = Self::path(home);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Permit competing readers/writers while forbidding unlinking under an active owner.
            options.share_mode(3)
        };
        let file = options
            .open(&path)
            .wrap_err_with(|| format!("cannot open daemon lock {}", path.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file, path })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => {
                Err(error).wrap_err_with(|| format!("cannot lock {}", path.display()))
            }
        }
    }

    #[must_use]
    pub fn lock_path(&self) -> &std::path::Path {
        &self.path
    }

    /// Remove stale `daemon.json` metadata when no live daemon holds the lock.
    ///
    /// Returns `Ok(true)` if a stale discovery file was removed, or `Ok(false)` if either no
    /// discovery file existed or a live daemon currently owns `daemon.lock`.
    ///
    /// # Errors
    /// Propagates filesystem errors other than `NotFound`.
    pub fn cleanup_stale_discovery(home: &AppHome) -> eyre::Result<bool> {
        let discovery_path = DaemonDiscovery::path(home);
        if !discovery_path.try_exists()? {
            return Ok(false);
        }
        let Some(_guard) = Self::try_acquire(home)? else {
            return Ok(false);
        };
        DaemonDiscovery::remove(home)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclusive_lock_rejects_second_owner_and_releases_on_drop() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let home = AppHome(dir.path().to_path_buf());
        let first = DaemonLock::try_acquire(&home)?.expect("first lock should succeed");
        assert!(DaemonLock::try_acquire(&home)?.is_none());
        drop(first);
        let second = DaemonLock::try_acquire(&home)?.expect("lock should be free after drop");
        drop(second);
        Ok(())
    }
}
