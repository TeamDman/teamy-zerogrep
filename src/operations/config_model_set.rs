use super::ConfigModelSetRequest;
use crate::config::AppConfig;
use crate::config::ConfigUpdateReport;
use crate::paths::AppHome;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
/// # Errors
/// Propagates cancellation and configuration errors.
pub fn config_model_set(
    request: ConfigModelSetRequest,
    home: &AppHome,
    cancellation: &CancellationScope,
) -> eyre::Result<ConfigUpdateReport> {
    cancellation.bail_if_cancelled()?;
    let mut config = AppConfig::load(home)?;
    eyre::ensure!(
        request.savant.is_some() || request.snap.is_some(),
        "provide --savant or --snap"
    );
    if let Some(model) = request.savant {
        config.values.savant_model = model;
    }
    if let Some(model) = request.snap {
        config.values.snap_model = model;
    }
    cancellation.bail_if_cancelled()?;
    config.save(home)?;
    Ok(ConfigUpdateReport {
        path: AppConfig::path(home).display().to_string(),
        updated: true,
    })
}
