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
use crate::operations::SweepRequest;
use crate::operations::sweep;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Check every function under a path against a rule.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SweepArgs {
    /// Rule to analyze. Alternatively pass it as a positional argument.
    #[facet(args::named)]
    pub rule: Option<String>,
    /// Positional rule.
    #[facet(args::positional)]
    pub input: Option<String>,
    /// Limit the search to this snapshot path prefix.
    #[facet(args::named)]
    pub under: Option<String>,
    /// Confirm flagged functions with Savant.
    #[facet(args::named, default)]
    pub confirm: bool,
    /// Savant reasoning effort (low, high, max). Defaults to low.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl SweepArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = SweepRequest {
            target,
            state_dir,
            rule: analysis_args::input("rule", self.rule, self.input)?,
            under: self.under,
            confirm: self.confirm,
            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Sweep(report) = client
                .call(
                    DaemonOperation::Sweep(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for sweep");
            };
            return Ok(CliOutput::facet(report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "sweep",
            &request.target,
            Some(&request.rule),
            Some("snap"),
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_sweep, || {
                sweep(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
