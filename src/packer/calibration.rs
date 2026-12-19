use super::calibration_v1::CalibrationV1;
use crate::paths::CacheHome;
use crate::session::atomic_write;
use std::fs;
use std::io::ErrorKind;

pub const DEFAULT_TOKEN_MULTIPLIER: f64 = 1.08;
#[derive(Debug, Clone)]
pub struct Calibration {
    pub multiplier: f64,
    pub source: String,
}

impl Default for Calibration {
    fn default() -> Self {
        Self {
            multiplier: DEFAULT_TOKEN_MULTIPLIER,
            source: "default".into(),
        }
    }
}

impl Calibration {
    /// # Errors
    /// Rejects corrupt or incompatible calibration files.
    pub fn load(home: &CacheHome) -> eyre::Result<Self> {
        let data = match fs::read_to_string(home.0.join("calibration.json")) {
            Ok(x) => x,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
        };
        let v: CalibrationV1 = facet_json::from_str(&data)?;
        eyre::ensure!(
            v.schema_version == 1 && (0.5..=3.).contains(&v.multiplier),
            "invalid calibration"
        );
        Ok(Self {
            multiplier: v.multiplier,
            source: v.source,
        })
    }
    /// # Errors
    /// Reports invalid multipliers and persistence failures.
    pub fn save(&self, home: &CacheHome) -> eyre::Result<()> {
        eyre::ensure!((0.5..=3.).contains(&self.multiplier), "invalid multiplier");
        fs::create_dir_all(&home.0)?;
        let mut json = facet_json::to_string_pretty(&CalibrationV1 {
            schema_version: 1,
            multiplier: self.multiplier,
            source: self.source.clone(),
        })?;
        json.push('\n');
        atomic_write(&home.0.join("calibration.json"), json.as_bytes())
    }
}

/// # Errors
/// Requires increasing local counts and a plausible slope.
#[expect(
    clippy::cast_precision_loss,
    reason = "The fitted ratio is an estimate"
)]
pub fn fit_marginal_slope(
    local_small: usize,
    api_small: usize,
    local_large: usize,
    api_large: usize,
) -> eyre::Result<f64> {
    eyre::ensure!(local_large > local_small, "local counts must increase");
    let slope = api_large.saturating_sub(api_small) as f64 / (local_large - local_small) as f64;
    eyre::ensure!((0.5..=3.).contains(&slope), "implausible slope {slope}");
    Ok(slope)
}
