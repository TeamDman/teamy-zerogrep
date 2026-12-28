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
use crate::domain::ReasoningEffort;
use crate::operations::AskRequest;
use crate::operations::ask;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Route a query and run the selected tool.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct AskArgs {
    /// Task to analyze. Alternatively pass it as a positional argument.
    #[facet(args::named)]
    pub task: Option<String>,
    /// Positional task.
    #[facet(args::positional)]
    pub input: Option<String>,

    /// Savant reasoning effort (low, high, max). Defaults to low.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl AskArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = AskRequest {
            target,
            state_dir,
            task: analysis_args::input("task", self.task, self.input)?,

            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Ask(report) = client
                .call(
                    DaemonOperation::Ask(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for ask");
            };
            return Ok(CliOutput::facet(*report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "smart_query",
            &request.target,
            Some(&request.task),
            None,
        );
        let report = auth_helper::run_tracked(start, c, RequestCompletionSummary::from_ask, || {
            ask(request, &runtime, c)
        })
        .await?;
        Ok(CliOutput::facet(report))
    }
}
