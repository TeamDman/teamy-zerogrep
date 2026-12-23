use super::serve;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Run a Model Context Protocol server.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct McpArgs {
    #[facet(args::subcommand)]
    pub command: McpCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum McpCommand {
    /// Serve newline-delimited JSON-RPC on stdin and stdout.
    Serve(serve::McpServeArgs),
}

impl McpArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            McpCommand::Serve(args) => args.invoke(routing, cancellation).await,
        }
    }
}
