use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use crate::operations::run_session;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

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
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Create(
            SessionId::new(self.id)?,
            roots::config(
                self.root,
                self.dep_root,
                self.max_tokens,
                self.no_git_history,
            )?,
        );
        let store = SessionStore::new(
            &CacheHome::resolve()?,
            self.state_dir.as_deref().map(std::path::Path::new),
        )?;
        Ok(CliOutput::facet(run_session(request, &store, c)?))
    }
}
