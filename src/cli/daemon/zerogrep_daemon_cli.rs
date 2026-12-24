use super::serve;
use super::show;
use super::status;
use super::stop;
use crate::cli::output::CliOutput;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage the local resident daemon holding shared credentials and warm Repo-RAM sessions.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct DaemonArgs {
    #[facet(args::subcommand)]
    pub command: DaemonCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum DaemonCommand {
    /// Run the resident local daemon until stopped or cancelled.
    Serve(serve::DaemonServeArgs),
    /// Open or focus the running local daemon's native shell window.
    Show(show::DaemonShowArgs),
    /// Inspect the local daemon without starting one.
    Status(status::DaemonStatusArgs),
    /// Gracefully drain and stop the running local daemon.
    Stop(stop::DaemonStopArgs),
}

impl DaemonArgs {
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        match self.command {
            DaemonCommand::Serve(args) => args.invoke(cancellation).await,
            DaemonCommand::Show(args) => args.invoke(cancellation).await,
            DaemonCommand::Status(args) => args.invoke(cancellation).await,
            DaemonCommand::Stop(args) => args.invoke(cancellation).await,
        }
    }
}
