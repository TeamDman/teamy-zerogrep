use crate::cli::output::CliOutput;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use crate::operations::run_session;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Inspect session hashes and prompt compatibility.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionStatusArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionStatusArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Status(SessionId::new(self.id)?);
        let store = SessionStore::new(
            &CacheHome::resolve()?,
            self.state_dir.as_deref().map(std::path::Path::new),
        )?;
        Ok(CliOutput::facet(run_session(request, &store, c)?))
    }
}
