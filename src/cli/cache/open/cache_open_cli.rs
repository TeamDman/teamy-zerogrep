use crate::cli::output::CliOutput;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use eyre::Context;
use eyre::Result;
use facet::Facet;
use std::fs;

/// Open the cache path in the platform file manager.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct CacheOpenArgs;

impl CacheOpenArgs {
    /// # Errors
    ///
    /// This function will return an error if the cache directory cannot be created
    /// or the file manager cannot be launched.
    pub fn invoke(self) -> Result<CliOutput> {
        let cache = CacheHome::resolve()?;
        fs::create_dir_all(&cache.0)?;
        open::that_detached(&cache.0)
            .wrap_err_with(|| format!("Failed to open {} in file manager", cache.display()))?;
        Ok(CliOutput::none())
    }
}
