use super::login::AuthLoginArgs;
use super::logout::AuthLogoutArgs;
use super::status::AuthStatusArgs;
use crate::cli::output::CliOutput;
use crate::credentials::AuthSessionStore;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonClient;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage credentials for the running local daemon, or this process when no daemon is running.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct AuthArgs {
    #[facet(args::subcommand)]
    pub command: AuthCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum AuthCommand {
    /// Acquire credentials in the running daemon (or until this process exits if no daemon runs).
    Login(AuthLoginArgs),
    /// Inspect credential status without acquiring credentials.
    Status(AuthStatusArgs),
    /// Drop the cached credential.
    Logout(AuthLogoutArgs),
}

impl AuthArgs {
    pub(crate) async fn invoke(
        self,
        home: &AppHome,
        routing: DaemonRoutingMode,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        if routing == DaemonRoutingMode::Auto {
            let cache = CacheHome::resolve()?;
            if let Some(client) = DaemonClient::try_connect(home, &cache).await? {
                let operation = match self.command {
                    AuthCommand::Login(_) => DaemonOperation::AuthLogin,
                    AuthCommand::Status(_) => DaemonOperation::AuthStatus,
                    AuthCommand::Logout(_) => DaemonOperation::AuthLogout,
                };
                let DaemonReply::Auth(report) = client
                    .call(operation, DaemonAuthPolicy::ExistingOnly, cancellation)
                    .await?
                else {
                    eyre::bail!("unexpected daemon reply for auth command");
                };
                return Ok(CliOutput::facet(report));
            }
        }
        let store = AuthSessionStore::default();
        match self.command {
            AuthCommand::Login(args) => args.invoke(home, &store, cancellation).await,
            AuthCommand::Status(args) => args.invoke(home, &store, cancellation).await,
            AuthCommand::Logout(args) => args.invoke(home, &store, cancellation).await,
        }
    }
}
