use super::AuthLogoutRequest;
use crate::credentials::AuthSessionStore;
use crate::credentials::AuthStatusReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Drop this process's cached credential.
/// # Errors
/// Propagates cancellation and session or configuration errors.
pub async fn auth_logout(
    _request: AuthLogoutRequest,
    _home: &AppHome,
    store: &AuthSessionStore,
    cancellation: &CancellationScope,
) -> eyre::Result<AuthStatusReport> {
    cancellation.bail_if_cancelled()?;
    Ok(store.logout().await)
}
