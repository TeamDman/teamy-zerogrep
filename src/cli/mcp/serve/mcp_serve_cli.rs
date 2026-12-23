use crate::cli::output::CliOutput;
use crate::config::AppConfig;
use crate::daemon::DaemonRoutingMode;
use crate::daemon::resolve_client_state_dir;
use crate::mcp::McpServer;
use crate::mcp::McpState;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;
use tokio::io;
use tokio::io::BufReader;

/// Run a stdio MCP server. Call `zerogrep_login` to enable SubQ.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct McpServeArgs {
    /// Override the directory containing persisted session folders.
    #[facet(args::named)]
    pub state_dir: Option<PathBuf>,
}

impl McpServeArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let state_dir = resolve_client_state_dir(self.state_dir)?;
        let home = AppHome::resolve()?;
        let cache = CacheHome::resolve()?;
        let config = AppConfig::load(&home)?;
        let state = McpState::new(home, cache, state_dir, &config)?.with_daemon_routing(routing);
        McpServer::serve(
            Arc::new(state),
            BufReader::new(io::stdin()),
            io::stdout(),
            cancellation,
        )
        .await?;
        Ok(CliOutput::none())
    }
}
