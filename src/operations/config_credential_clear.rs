use super::ConfigCredentialClearRequest;
use crate::config::AppConfig;
use crate::config::ConfigUpdateReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Reset credential settings to defaults.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_credential_clear(
    _request: ConfigCredentialClearRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigUpdateReport> {
    cancellation.bail_if_cancelled()?;
    let mut config = AppConfig::load(home)?;
    config.values.credential = crate::config::CredentialConfig::default();
    cancellation.bail_if_cancelled()?;
    config.save(home)?;
    Ok(ConfigUpdateReport {
        path: AppConfig::path(home).display().to_string(),
        updated: true,
    })
}
