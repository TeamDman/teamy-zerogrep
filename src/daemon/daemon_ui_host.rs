use super::DaemonShowReport;
use std::fmt::Debug;

/// Host hook bridging the running headless daemon with an optional native shell window and tray.
pub trait DaemonUiHost: Debug + Send + Sync {
    /// Open (or restore and focus) the daemon shell window, optionally navigating to `route`.
    ///
    /// # Errors
    /// Reports window spawn or route-handling failures.
    fn show_window(&self, route: Option<String>) -> eyre::Result<DaemonShowReport>;

    /// Whether the native shell window is currently visible on screen.
    fn window_visible(&self) -> bool;

    /// Whether the platform system tray icon is currently active.
    fn tray_active(&self) -> bool;
}
