use crate::cli::output::CliOutput;
use crate::daemon::DaemonClient;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Open or focus the running local daemon's native shell window.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct DaemonShowArgs {
    /// Optional initial route (`home`, `activity`, `sessions`, `session/<id>`, `workspaces`).
    #[facet(args::named)]
    pub route: Option<String>,
}

impl DaemonShowArgs {
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        let home = spawn_blocking(AppHome::resolve).await??;
        let report = DaemonClient::show(&home, self.route, cancellation).await?;
        Ok(CliOutput::facet(report))
    }
}
