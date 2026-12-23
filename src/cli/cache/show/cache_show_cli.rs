use super::cache_show_report::CacheShowReport;
use crate::cli::output::CliOutput;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use eyre::Result;
use facet::Facet;

/// Show the cache path.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct CacheShowArgs {}

impl CacheShowArgs {
    /// # Errors
    ///
    /// Returns an error if the cache directory cannot be resolved.
    pub fn invoke(self) -> Result<CliOutput> {
        Ok(CliOutput::facet(CacheShowReport {
            path: CacheHome::resolve()?.display().to_string(),
        }))
    }
}
