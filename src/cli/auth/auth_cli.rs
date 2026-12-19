use super::login::AuthLoginArgs;
use super::logout::AuthLogoutArgs;
use super::status::AuthStatusArgs;
use crate::cli::output::CliOutput;
use crate::credentials::AuthSessionStore;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage credentials for this process only.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct AuthArgs {
    #[facet(args::subcommand)]
    pub command: AuthCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum AuthCommand {
    /// Acquire credentials until this process exits.
    Login(AuthLoginArgs),
    /// Inspect this process without acquiring credentials.
    Status(AuthStatusArgs),
    /// Drop this process's cached credential.
    Logout(AuthLogoutArgs),
}

impl AuthArgs {
    pub(crate) async fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let store = AuthSessionStore::default();
        match self.command {
            AuthCommand::Login(args) => args.invoke(home, &store, cancellation).await,
            AuthCommand::Status(args) => args.invoke(home, &store, cancellation).await,
            AuthCommand::Logout(args) => args.invoke(home, &store, cancellation).await,
        }
    }
}
