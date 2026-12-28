use crate::activity::ActivitySource;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::cli::analysis_args::AnalysisArgs;
use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::domain::ReasoningEffort;
use crate::operations::VerifyRequest;
use crate::operations::verify_change;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Review a supplied diff or live changes against a task.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct VerifyArgs {
    /// Original change request.
    #[facet(args::named, default)]
    pub task: String,
    /// Unified diff. Omit to inspect the working trees.
    #[facet(args::named, default)]
    pub diff: String,

    /// Savant reasoning effort (low, high, max). Defaults to low.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl VerifyArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = VerifyRequest {
            target,
            state_dir,
            task: self.task,
            diff: self.diff,

            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Brief(report) = client
                .call(
                    DaemonOperation::Verify(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for verify");
            };
            return Ok(CliOutput::facet(*report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "verify_change",
            &request.target,
            Some(&request.task),
            Some("savant_ram"),
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_brief, || {
                verify_change(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
