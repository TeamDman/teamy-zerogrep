use super::AuthLoginRequest;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::credentials::provider_from_config;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Acquire credentials until this process exits.
/// # Errors
/// Propagates cancellation and session or configuration errors.
pub async fn auth_login(
    _request: AuthLoginRequest,
    home: &AppHome,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    let config = AppConfig::load(home)?;
    let provider = provider_from_config(&config)?;
    Ok(store
        .login(
            provider.as_ref(),
            config.values.credential.cache_mode,
            cancellation,
        )
        .await?)
}
