use crate::cli::output::CliOutput;
use crate::daemon::DaemonClient;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Inspect the local daemon without starting one.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct DaemonStatusArgs {}

impl DaemonStatusArgs {
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        let home = spawn_blocking(AppHome::resolve).await??;
        let report = DaemonClient::status(&home, cancellation).await?;
        Ok(CliOutput::facet(report))
    }
}
