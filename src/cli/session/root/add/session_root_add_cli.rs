use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonRoutingMode;
use crate::domain::NamedRoot;
use crate::domain::RootRole;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Add a peer or dependency.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionRootAddArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Peer checkout as PATH or ALIAS=PATH.
    #[facet(args::named)]
    pub root: String,
    /// Root role, either peer (default) or dependency.
    #[facet(args::named)]
    pub role: Option<RootRole>,
    /// Replace the base snapshot even if the session is warmed.
    #[facet(args::named, default)]
    pub repack: bool,
    /// Save changes in a new named session and preserve the original.
    #[facet(args::named)]
    pub promote_to: Option<String>,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionRootAddArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let id = SessionId::new(self.id)?;
        let promote_to = self.promote_to.map(SessionId::new).transpose()?;
        let role = self.role.unwrap_or_default();
        let spec = self.root;
        let named = spawn_blocking(move || NamedRoot::parse_cli_spec(&spec, role)).await??;
        let request = SessionRequest::Add(id, named, self.repack, promote_to);
        let report =
            auth_helper::run_session_routed(request, self.state_dir.map(PathBuf::from), routing, c)
                .await?;
        Ok(CliOutput::facet(report))
    }
}
