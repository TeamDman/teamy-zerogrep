use crate::cli::output::CliOutput;
use crate::config::AppConfig;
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
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        let home = AppHome::resolve()?;
        let cache = CacheHome::resolve()?;
        let config = AppConfig::load(&home)?;
        let state = McpState::new(home, cache, self.state_dir, &config)?;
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
