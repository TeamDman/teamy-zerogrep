use super::PackReport;
use super::PackRequest;
use crate::packer::Calibration;
use crate::packer::TokenCounter;
use crate::packer::pack;
use crate::paths::CacheHome;
use crate::session::atomic_write;
use teamy_cancellation::CancellationScope;

/// # Errors
/// Propagates packing, calibration or output errors.
pub fn run_pack(
    request: PackRequest,
    home: &CacheHome,
    c: &CancellationScope,
) -> eyre::Result<PackReport> {
    let result = pack(
        &request.config,
        &TokenCounter {
            calibration: Calibration::load(home)?,
        },
        c,
    )?;
    if let Some(path) = request.output {
        c.bail_if_cancelled()?;
        atomic_write(&path, result.body.as_bytes())?;
    }
    Ok(PackReport {
        base_sha256: result.base_sha256,
        manifest: result.manifest,
    })
}
