use super::ConfigCredentialSetRequest;
use crate::config::AppConfig;
use crate::config::ConfigUpdateReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_credential_set(
    request: ConfigCredentialSetRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigUpdateReport> {
    cancellation.bail_if_cancelled()?;
    let mut config = AppConfig::load(home)?;
    eyre::ensure!(
        request.provider.is_some()
            || request.cache_mode.is_some()
            || request.broker_account.is_some()
            || request.broker_secret_ref.is_some()
            || request.broker_executable.is_some(),
        "provide at least one credential setting"
    );
    let credential = &mut config.values.credential;
    if let Some(value) = request.provider {
        credential.provider = value;
    }
    if let Some(value) = request.cache_mode {
        credential.cache_mode = value;
    }
    if let Some(value) = request.broker_account {
        credential.broker_account = Some(value);
    }
    if let Some(value) = request.broker_secret_ref {
        credential.broker_secret_ref = Some(value);
    }
    if let Some(value) = request.broker_executable {
        credential.broker_executable = Some(value);
    }
    cancellation.bail_if_cancelled()?;
    config.save(home)?;
    Ok(ConfigUpdateReport {
        path: AppConfig::path(home).display().to_string(),
        updated: true,
    })
}
