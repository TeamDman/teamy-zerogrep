use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use crate::operations::SessionRequest;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;

/// List persisted session IDs.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionListArgs {
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionListArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let report = auth_helper::run_session_routed(
            SessionRequest::List,
            self.state_dir.map(PathBuf::from),
            routing,
            c,
        )
        .await?;
        Ok(CliOutput::facet(report))
    }
}
