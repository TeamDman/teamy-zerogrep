use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use crate::credentials::AuthSessionStore;
use crate::credentials::EnvSubqCredentialProvider;
use crate::operations::AuthLoginRequest;
use crate::operations::auth_login;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::subq::SubqRuntime;
use std::env;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;

pub(super) async fn runtime(
    login: bool,
    cancellation: &CancellationScope,
) -> eyre::Result<SubqRuntime> {
    cancellation.bail_if_cancelled()?;
    let home = AppHome::resolve()?;
    let cache = CacheHome::resolve()?;
    let config = AppConfig::load(&home)?;
    let auth = Arc::new(AuthSessionStore::default());
    if login {
        auth_login(AuthLoginRequest, &home, &auth, cancellation).await?;
    } else if config.values.credential.provider == CredentialProviderKind::Env
        && env::var_os("SUBQ_API_KEY").is_some_and(|v| !v.is_empty())
    {
        // Pin the implicit path to Env even if the config file changes during startup.
        auth.login(
            &EnvSubqCredentialProvider::default(),
            config.values.credential.cache_mode,
            cancellation,
        )
        .await?;
    }
    SubqRuntime::from_config(&config, &cache, auth)
}
