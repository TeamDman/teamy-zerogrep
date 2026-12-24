use super::ZeroGrepRoute;

/// Command delivered from the tray icon, IPC `daemon show`, or daemon shutdown to the GUI loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZeroGrepUiCommand {
    Show { route: Option<ZeroGrepRoute> },
    Shutdown,
}
