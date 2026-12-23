use crate::cli::output::CliOutput;
use crate::config::AppConfig;
use crate::daemon::DaemonServer;
use crate::daemon::resolve_client_state_dir;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Run a resident local daemon holding shared SubQ credentials and warm Repo-RAM sessions.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct DaemonServeArgs {
    /// Override the default directory containing persisted session folders.
    #[facet(args::named)]
    pub state_dir: Option<PathBuf>,
    /// Authenticate through the configured credential provider before accepting requests.
    #[facet(args::named, default)]
    pub login: bool,
}

impl DaemonServeArgs {
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        let state_dir = resolve_client_state_dir(self.state_dir)?;
        let (home, cache, config) = spawn_blocking(|| -> eyre::Result<_> {
            let home = AppHome::resolve()?;
            let cache = CacheHome::resolve()?;
            let config = AppConfig::load(&home)?;
            Ok((home, cache, config))
        })
        .await??;

        let server =
            DaemonServer::bind(home, cache, state_dir, &config, self.login, cancellation).await?;
        server.serve(cancellation).await?;
        Ok(CliOutput::none())
    }
}
