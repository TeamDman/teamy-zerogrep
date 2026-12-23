use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::daemon::DaemonRoutingMode;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Create a frozen snapshot.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionCreateArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Peer checkout as PATH or ALIAS=PATH.
    #[facet(args::named, default)]
    pub root: Vec<String>,
    /// Dependency checkout as ALIAS=PATH. Repeat for additional dependencies.
    #[facet(args::named, default)]
    pub dep_root: Vec<String>,
    /// Maximum estimated tokens in the snapshot.
    #[facet(args::named)]
    pub max_tokens: Option<u32>,
    /// Omit Git commits from the snapshot.
    #[facet(args::named, default)]
    pub no_git_history: bool,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionCreateArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let id = SessionId::new(self.id)?;
        let config = spawn_blocking(move || {
            roots::config(
                self.root,
                self.dep_root,
                self.max_tokens,
                self.no_git_history,
            )
        })
        .await??;
        let request = SessionRequest::Create(id, config);
        let report =
            auth_helper::run_session_routed(request, self.state_dir.map(PathBuf::from), routing, c)
                .await?;
        Ok(CliOutput::facet(report))
    }
}
