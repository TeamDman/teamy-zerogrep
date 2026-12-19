use super::ConfigShowRequest;
use crate::config::AppConfig;
use crate::config::ConfigShowReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Show effective configuration with redacted broker references.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_show(
    _request: ConfigShowRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigShowReport> {
    cancellation.bail_if_cancelled()?;
    let (config, source) = AppConfig::load_with_source(home)?;
    Ok(ConfigShowReport {
        path: AppConfig::path(home).display().to_string(),
        source: source.into(),
        config: config.redacted(),
    })
}
