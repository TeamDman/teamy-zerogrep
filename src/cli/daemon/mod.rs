pub mod serve;
pub mod show;
pub mod status;
pub mod stop;
mod zerogrep_daemon_cli;

pub use zerogrep_daemon_cli::DaemonArgs;
pub use zerogrep_daemon_cli::DaemonCommand;
