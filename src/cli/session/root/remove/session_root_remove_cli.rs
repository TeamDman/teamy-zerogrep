use crate::cli::output::CliOutput;
use crate::domain::RootAlias;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use crate::operations::run_session;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Remove a root by alias.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionRootRemoveArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Alias of the root to remove.
    #[facet(args::named)]
    pub alias: String,
    /// Rebuild the prefix to scrub removed content. Warm sessions otherwise keep it and append deletion deltas.
    #[facet(args::named, default)]
    pub repack: bool,
    /// Save changes in a new named session and preserve the original.
    #[facet(args::named)]
    pub promote_to: Option<String>,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionRootRemoveArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Remove(
            SessionId::new(self.id)?,
            RootAlias::new(self.alias)?,
            self.repack,
            self.promote_to.map(SessionId::new).transpose()?,
        );
        let store = SessionStore::new(
            &CacheHome::resolve()?,
            self.state_dir.as_deref().map(std::path::Path::new),
        )?;
        Ok(CliOutput::facet(run_session(request, &store, c)?))
    }
}
