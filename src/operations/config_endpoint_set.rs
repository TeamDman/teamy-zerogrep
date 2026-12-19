use super::ConfigEndpointSetRequest;
use crate::config::AppConfig;
use crate::config::ConfigUpdateReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_endpoint_set(
    request: ConfigEndpointSetRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigUpdateReport> {
    cancellation.bail_if_cancelled()?;
    let mut config = AppConfig::load(home)?;
    config.values.subq_base_url = request.url;
    cancellation.bail_if_cancelled()?;
    config.save(home)?;
    Ok(ConfigUpdateReport {
        path: AppConfig::path(home).display().to_string(),
        updated: true,
    })
}
