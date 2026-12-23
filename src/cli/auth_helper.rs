use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::operations::auth_login_with_config;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::subq::SubqRuntime;
use std::env;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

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
