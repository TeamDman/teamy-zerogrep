use crate::cli::output::CliOutput;
use crate::domain::NamedRoot;
use crate::domain::RootRole;
use crate::domain::SessionId;
use crate::operations::SessionRequest;
use crate::operations::run_session;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Add a peer or dependency.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct SessionRootAddArgs {
    /// Session ID.
    #[facet(args::named)]
    pub id: String,
    /// Peer checkout as PATH or ALIAS=PATH.
    #[facet(args::named)]
    pub root: String,
    /// Root role, either peer (default) or dependency.
    #[facet(args::named)]
    pub role: Option<RootRole>,
    /// Replace the base snapshot even if the session is warmed.
    #[facet(args::named, default)]
    pub repack: bool,
    /// Save changes in a new named session and preserve the original.
    #[facet(args::named)]
    pub promote_to: Option<String>,
    /// Override the directory containing session folders.
    #[facet(args::named)]
    pub state_dir: Option<String>,
}

impl SessionRootAddArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        let request = SessionRequest::Add(
            SessionId::new(self.id)?,
            NamedRoot::parse_cli_spec(&self.root, self.role.unwrap_or_default())?,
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
