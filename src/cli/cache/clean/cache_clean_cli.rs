use crate::cli::output::CliOutput;
use crate::paths::clean_cache;
use arbitrary::Arbitrary;
use eyre::Result;
use facet::Facet;

/// Delete rebuildable cache entries (snapshots, sessions, calibration).
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct CacheCleanArgs;

impl CacheCleanArgs {
    /// # Errors
    ///
    /// Returns an error if removing entries under the resolved cache directory fails.
    pub fn invoke(self) -> Result<CliOutput> {
        let result = clean_cache()?;
        Ok(CliOutput::facet(result))
    }
}
