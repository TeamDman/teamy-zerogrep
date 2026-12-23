/// Controls whether a CLI invocation may route through an already running local daemon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DaemonRoutingMode {
    /// Route through a live daemon in `AppHome` when reachable; fall back to direct execution if absent.
    #[default]
    Auto,
    /// Always execute directly in this process without consulting a local daemon.
    Direct,
}
