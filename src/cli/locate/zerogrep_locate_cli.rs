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
use crate::operations::LocateRequest;
use crate::operations::locate;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Find the files a change requires and optionally hydrate their source.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent CLI switches for login, hydration and read modes"
)]
pub struct LocateArgs {
    /// Task to analyze. Alternatively pass it as a positional argument.
    #[facet(args::named)]
    pub task: Option<String>,
    /// Positional task.
    #[facet(args::positional)]
    pub input: Option<String>,
    /// Use a focused Savant read. Use --no-deep for Snap only.
    #[facet(args::named, default = true)]
    pub deep: bool,
    /// Rerank candidates with Savant instead of the deep read.
    #[facet(args::named, default)]
    pub precise: bool,
    /// Attach source snippets and related tests.
    #[facet(args::named, default)]
    pub hydrate: bool,
    /// Limit the returned files, best first.
    #[facet(args::named)]
    pub max_files: Option<usize>,
    /// Savant reasoning effort (low, high, max). Defaults to low.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl LocateArgs {
    pub(crate) async fn invoke(
        self,
        routing: DaemonRoutingMode,
        c: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = LocateRequest {
            target,
            state_dir,
            task: analysis_args::input("task", self.task, self.input)?,
            deep: self.deep,
            precise: self.precise,
            hydrate: self.hydrate,
            max_files: self.max_files,
            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        if let Some(client) = auth_helper::try_daemon(routing, c).await? {
            let DaemonReply::Locate(report) = client
                .call(
                    DaemonOperation::Locate(request),
                    DaemonAuthPolicy::for_cli(self.login),
                    c,
                )
                .await?
            else {
                eyre::bail!("unexpected daemon reply for locate");
            };
            return Ok(CliOutput::facet(report));
        }
        let runtime = auth_helper::runtime(self.login, c).await?;
        let start = RequestActivityStart::for_target(
            ActivitySource::Cli,
            "locate",
            &request.target,
            Some(&request.task),
            Some("snap"),
        );
        let report =
            auth_helper::run_tracked(start, c, RequestCompletionSummary::from_locate, || {
                locate(request, &runtime, c)
            })
            .await?;
        Ok(CliOutput::facet(report))
    }
}
