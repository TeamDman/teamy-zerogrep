use super::AuthStatusRequest;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Inspect this process without acquiring credentials.
/// # Errors
/// Propagates cancellation and session or configuration errors.
pub async fn auth_status(
    _request: AuthStatusRequest,
    home: &AppHome,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    let mut report = store.status(AuthSessionStore::now_unix_ms()).await;
    if !report.logged_in && report.lease_expires_unix_ms.is_none() {
        let credential = AppConfig::load(home)?.values.credential;
        report.provider = credential.provider;
        report.cache_mode = credential.cache_mode;
    }
    Ok(report)
}
