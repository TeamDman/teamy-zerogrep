use super::CalibrateReport;
use super::CalibrateRequest;
use crate::credentials::AuthSessionStore;
use crate::domain::CommandBudget;
use crate::domain::SessionTarget;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::raw_token_count;
use crate::packer::scan_repo;
use crate::paths::CacheHome;
use crate::session::SessionStore;
use crate::subq::SubqError;
use crate::subq::SubqRuntime;
use crate::subq::constants::CALIBRATION_LARGE_TOKENS;
use std::path::Path;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

fn sample_text(
    target: SessionTarget,
    state_dir: Option<&Path>,
    cache: &CacheHome,
    c: &CancellationScope,
) -> eyre::Result<String> {
    c.bail_if_cancelled()?;
    let roots = match target {
        SessionTarget::Named(id) => {
            return Ok(SessionStore::new(cache, state_dir)?
                .load(&id)?
                .into_snapshot());
        }
        SessionTarget::AdHoc(roots) => roots,
    };
    let mut sample = String::new();
    for root in roots.as_slice() {
        let (files, _) = scan_repo(root, DEFAULT_MAX_DATA_FILE_BYTES, c)?;
        for text in files.into_values() {
            c.bail_if_cancelled()?;
            sample.push_str(&text);
            if raw_token_count(&sample) >= CALIBRATION_LARGE_TOKENS {
                return Ok(sample);
            }
        }
    }
    eyre::ensure!(!sample.trim().is_empty(), "no source text to calibrate");
    Ok(sample)
}

/// Fit local token counts to two samples of redacted repository text.
///
/// # Errors
/// Propagates authentication, cancellation, scanning, API, fitting and persistence errors.
pub async fn calibrate(
    request: CalibrateRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<CalibrateReport> {
    c.bail_if_cancelled()?;
    runtime
        .auth
        .require_api_key(AuthSessionStore::now_unix_ms())
        .await
        .map_err(SubqError::from)?;
    let timer = CommandBudget::new("calibrate", Duration::from_secs(60));
    let cache = runtime.cache_home.clone();
    let scope = c.clone();
    let sample = spawn_blocking(move || {
        sample_text(request.target, request.state_dir.as_deref(), &cache, &scope)
    })
    .await??;
    let calibration = runtime
        .savant
        .calibrate(&sample, request.persist.then_some(&runtime.cache_home), c)
        .await?;
    timer.finish();
    Ok(CalibrateReport {
        multiplier: calibration.multiplier,
        source: calibration.source,
        persisted: request.persist,
    })
}
