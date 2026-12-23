use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Change session roots.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct SessionRootArgs {
    #[facet(args::subcommand)]
    pub command: SessionRootCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum SessionRootCommand {
    Add(super::add::SessionRootAddArgs),
    Remove(super::remove::SessionRootRemoveArgs),
}

impl SessionRootArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            SessionRootCommand::Add(a) => a.invoke(routing, c).await,
            SessionRootCommand::Remove(a) => a.invoke(routing, c).await,
        }
    }
}
