use crate::cli::analysis_args::AnalysisArgs;
use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::domain::ReasoningEffort;
use crate::operations::InvariantsRequest;
use crate::operations::invariants;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Check a plan or live changes against repository conventions.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct InvariantsArgs {
    /// Proposed change or unified diff. Omit to inspect the working trees.
    #[facet(args::named, default)]
    pub diff_or_plan: String,

    /// Savant reasoning effort (low, high, max). Defaults to high.
    #[facet(args::named)]
    pub effort: Option<ReasoningEffort>,
    #[facet(flatten, default)]
    pub target: AnalysisArgs,
    /// Log in through the configured provider for this invocation.
    #[facet(args::named, default)]
    pub login: bool,
}

impl InvariantsArgs {
    pub(crate) async fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let (target, state_dir) = self.target.resolve().await?;
        let request = InvariantsRequest {
            target,
            state_dir,
            diff_or_plan: self.diff_or_plan,

            effort: self.effort.unwrap_or(ReasoningEffort::High),
        };
        let runtime = auth_helper::runtime(self.login, c).await?;
        Ok(CliOutput::facet(invariants(request, &runtime, c).await?))
    }
}
