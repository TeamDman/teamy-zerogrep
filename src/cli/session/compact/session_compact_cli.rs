use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;

/// Repack current roots and clear deltas.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionCompactArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionCompactArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Compact(SessionId::new(self.id)?);
        let report =
            auth_helper::run_session_routed(request, self.state_dir.map(PathBuf::from), routing, c)
                .await?;
        Ok(CliOutput::facet(report))
    }
}
