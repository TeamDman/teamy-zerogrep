use crate::activity::ActivitySource;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::daemon::resolve_client_state_dir;
use crate::domain::ReasoningEffort;
use crate::operations::WarmRequest;
use crate::operations::warm;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

/// Send a repository snapshot and current deltas to Savant to warm the prompt cache.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct WarmArgs {
    /// Saved session ID. Omit when supplying roots.
    #[facet(args::named, args::alias = "session-id")]
    pub session: Option<String>,
    /// Peer checkout as PATH or ALIAS=PATH. Repeat to include more peers.
    #[facet(args::named, default)]
    pub root: Vec<String>,
    /// Dependency checkout as ALIAS=PATH. Requires --root.
    #[facet(args::named, args::alias = "extra-repo", default)]
    pub dep_root: Vec<String>,
    /// Override the session state directory.
    #[facet(args::named)]
    pub state_dir: Option<PathBuf>,
    /// Savant reasoning effort (`low`, `high`, or `max`). Defaults to `low`.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    /// Log in through the configured provider for this invocation. May prompt via Teamy Broker.
    #[facet(args::named, default)]
    pub login: bool,
}

impl WarmArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let target =
            spawn_blocking(move || roots::target(self.session, self.root, self.dep_root)).await??;
        let state_dir = resolve_client_state_dir(self.state_dir)?;
        let request = WarmRequest {
            target,
            state_dir,
            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Warm(report) = client
                .call(
                    DaemonOperation::Warm(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for warm");
            };
            return Ok(CliOutput::facet(report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "warm",
            &request.target,
            None,
            Some("savant_ram"),
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_warm, || {
                warm(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
