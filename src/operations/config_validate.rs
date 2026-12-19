use super::ConfigValidateRequest;
use crate::config::AppConfig;
use crate::config::ConfigValidateReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Validate configuration offline without writing.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_validate(
    _request: ConfigValidateRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigValidateReport> {
    cancellation.bail_if_cancelled()?;
    let (_, source) = AppConfig::load_with_source(home)?;
    Ok(ConfigValidateReport {
        path: AppConfig::path(home).display().to_string(),
        source: source.into(),
        valid: true,
    })
}
