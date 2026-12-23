use super::AuthLogoutRequest;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Drop this process's cached credential.
/// # Errors
/// Propagates cancellation and session or configuration errors.
pub async fn auth_logout(
    _request: AuthLogoutRequest,
    home: &AppHome,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    auth_logout_with_config(&AppConfig::load(home)?, store, cancellation).await
}

/// Clear this process's credential and report the configured login policy.
///
/// # Errors
/// Propagates cancellation.
pub async fn auth_logout_with_config(
    config: &AppConfig,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    let mut report = store.logout().await;
    report.provider = config.values.credential.provider;
    report.cache_mode = config.values.credential.cache_mode;
    Ok(report)
}

#[tokio::test]
async fn logout_reports_the_configured_provider_and_cache_mode() -> eyre::Result<()> {
    use crate::config::CredentialCacheMode;
    use crate::config::CredentialProviderKind;
    use teamy_cancellation::CancellationToken;

    let temp = tempfile::tempdir()?;
    let home = AppHome(temp.path().to_owned());
    let mut config = AppConfig::default();
    config.values.credential.provider = CredentialProviderKind::TeamyBroker;
    config.values.credential.cache_mode = CredentialCacheMode::BrokerLease;
    config.save(&home)?;
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            let store = AuthSessionStore::default();
            let report = auth_logout(AuthLogoutRequest, &home, &store, &scope).await?;
            assert!(!report.logged_in);
            assert_eq!(report.provider, CredentialProviderKind::TeamyBroker);
            assert_eq!(report.cache_mode, CredentialCacheMode::BrokerLease);
            eyre::Ok(())
        })
        .await
}
