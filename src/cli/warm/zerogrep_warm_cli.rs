use crate::cli::auth_helper;
use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::domain::ReasoningEffort;
use crate::operations::WarmRequest;
use crate::operations::warm;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;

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
    pub(crate) async fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let request = WarmRequest {
            target: roots::target(self.session, self.root, self.dep_root)?,
            state_dir: self.state_dir,
            effort: self.effort.unwrap_or(ReasoningEffort::Low),
        };
        let runtime = auth_helper::runtime(self.login, c).await?;
        Ok(CliOutput::facet(warm(request, &runtime, c).await?))
    }
}
