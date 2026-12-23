use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage persisted Repo-RAM sessions.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct SessionArgs {
    #[facet(args::subcommand)]
    pub command: SessionCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum SessionCommand {
    /// Pack and save a new session.
    Create(super::create::SessionCreateArgs),
    /// List persisted IDs.
    List(super::list::SessionListArgs),
    /// Check snapshot hashes, prompt version and compaction status.
    Status(super::status::SessionStatusArgs),
    /// Add or remove a checkout.
    Root(super::root::SessionRootArgs),
    /// Repack current files and clear deltas.
    Compact(super::compact::SessionCompactArgs),
    /// Delete a saved session.
    Delete(super::delete::SessionDeleteArgs),
}

impl SessionArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            SessionCommand::Create(a) => a.invoke(routing, c).await,
            SessionCommand::List(a) => a.invoke(routing, c).await,
            SessionCommand::Status(a) => a.invoke(routing, c).await,
            SessionCommand::Root(a) => a.invoke(routing, c).await,
            SessionCommand::Compact(a) => a.invoke(routing, c).await,
            SessionCommand::Delete(a) => a.invoke(routing, c).await,
        }
    }
}
