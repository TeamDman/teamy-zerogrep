use super::AuthLoginRequest;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::credentials::provider_from_config;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Acquire credentials using the current on-disk configuration.
/// # Errors
/// Propagates cancellation and session or configuration errors.
pub async fn auth_login(
    _request: AuthLoginRequest,
    home: &AppHome,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    auth_login_with_config(&AppConfig::load(home)?, store, cancellation).await
}

/// Acquire credentials for the configuration that built the HTTP clients.
///
/// # Errors
/// Propagates cancellation and provider or session errors.
pub async fn auth_login_with_config(
    config: &AppConfig,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    let provider = provider_from_config(config)?;
    Ok(store
        .login(
            provider.as_ref(),
            config.values.credential.cache_mode,
            cancellation,
        )
        .await?)
}
