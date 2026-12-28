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
use crate::operations::ArchaeologyRequest;
use crate::operations::archaeology;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Explain why code exists using repository history and current source.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct ArchaeologyArgs {
    /// Question to analyze. Alternatively pass it as a positional argument.
    #[facet(args::named)]
    pub question: Option<String>,
    /// Positional question.
    #[facet(args::positional)]
    pub input: Option<String>,

    /// Savant reasoning effort (low, high, max). Defaults to high.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl ArchaeologyArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = ArchaeologyRequest {
            target,
            state_dir,
            question: analysis_args::input("question", self.question, self.input)?,

            effort: self.effort.unwrap_or(ReasoningEffort::High),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Brief(report) = client
                .call(
                    DaemonOperation::Archaeology(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for archaeology");
            };
            return Ok(CliOutput::facet(*report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "git_archaeology",
            &request.target,
            Some(&request.question),
            Some("savant_ram"),
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_brief, || {
                archaeology(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
