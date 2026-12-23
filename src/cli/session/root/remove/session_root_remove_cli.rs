use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use crate::domain::RootAlias;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;

/// Remove a root by alias.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionRootRemoveArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Alias of the root to remove.
    #[facet(args::named)]
    pub alias: String,
    /// Rebuild the prefix to scrub removed content. Warm sessions otherwise keep it and append deletion deltas.
    #[facet(args::named, default)]
    pub repack: bool,
    /// Save changes in a new named session and preserve the original.
    #[facet(args::named)]
    pub promote_to: Option<String>,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionRootRemoveArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Remove(
            SessionId::new(self.id)?,
            RootAlias::new(self.alias)?,
            self.repack,
            self.promote_to.map(SessionId::new).transpose()?,
        );
        let report =
            auth_helper::run_session_routed(request, self.state_dir.map(PathBuf::from), routing, c)
                .await?;
        Ok(CliOutput::facet(report))
    }
}
