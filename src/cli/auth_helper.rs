use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonClient;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::daemon::DaemonRoutingMode;
use crate::daemon::resolve_client_state_dir;
use crate::operations::SessionReport;
use crate::operations::SessionRequest;
use crate::operations::auth_login_with_config;
use crate::operations::run_session;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use crate::subq::SubqRuntime;
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

pub(super) async fn try_daemon(
    routing: DaemonRoutingMode,
    cancellation: &CancellationScope,
) -> eyre::Result<Option<DaemonClient>> {
    cancellation.bail_if_cancelled()?;
    if routing == DaemonRoutingMode::Direct {
        return Ok(None);
    }
    let (home, cache) =
        spawn_blocking(|| -> eyre::Result<_> { Ok((AppHome::resolve()?, CacheHome::resolve()?)) })
            .await??;
    DaemonClient::try_connect(&home, &cache).await
}

pub(super) async fn run_session_routed(
    request: SessionRequest,
    state_dir: Option<PathBuf>,
    routing: DaemonRoutingMode,
    cancellation: &CancellationScope,
) -> eyre::Result<SessionReport> {
    let state_dir = resolve_client_state_dir(state_dir)?;
    if let Some(client) = try_daemon(routing, cancellation).await? {
        let DaemonReply::Session(report) = client
            .call(
                DaemonOperation::Session { request, state_dir },
                DaemonAuthPolicy::ExistingOnly,
                cancellation,
            )
            .await?
        else {
            eyre::bail!("unexpected daemon reply for session command");
        };
        return Ok(report);
    }
    let scope = cancellation.clone();
    spawn_blocking(move || {
        let store = SessionStore::new(&CacheHome::resolve()?, state_dir.as_deref())?;
        run_session(request, &store, &scope)
    })
    .await?
}

pub(super) async fn runtime(
    login: bool,
    cancellation: &CancellationScope,
) -> eyre::Result<SubqRuntime> {
    cancellation.bail_if_cancelled()?;
    let (cache, config) = spawn_blocking(|| -> eyre::Result<_> {
        let home = AppHome::resolve()?;
        let cache = CacheHome::resolve()?;
        let config = AppConfig::load(&home)?;
        Ok((cache, config))
    })
    .await??;
    let auth = Arc::new(AuthSessionStore::default());
    let use_env = config.values.credential.provider == CredentialProviderKind::Env
        && env::var_os("SUBQ_API_KEY").is_some_and(|v| !v.is_empty());
    if login || use_env {
        auth_login_with_config(&config, &auth, cancellation).await?;
    }
    spawn_blocking(move || SubqRuntime::from_config(&config, &cache, auth)).await?
}
