use crate::activity::ActivitySource;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::cli::analysis_args;
use crate::cli::analysis_args::AnalysisArgs;
use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::operations::RouteRequest;
use crate::operations::route;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Select a local or SubQ tool for a query.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct RouteArgs {
    /// Task to analyze. Alternatively pass it as a positional argument.
    #[facet(args::named)]
    pub task: Option<String>,
    /// Positional task.
    #[facet(args::positional)]
    pub input: Option<String>,

    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl RouteArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = RouteRequest {
            target,
            state_dir,
            task: analysis_args::input("task", self.task, self.input)?,
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Route(report) = client
                .call(
                    DaemonOperation::Route(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for route");
            };
            return Ok(CliOutput::facet(report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "route",
            &request.target,
            Some(&request.task),
            None,
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_route, || {
                route(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
