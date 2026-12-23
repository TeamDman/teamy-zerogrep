use crate::cli::output::CliOutput;
use crate::paths::APP_HOME;
use arbitrary::Arbitrary;
use eyre::Result;
use facet::Facet;

#[derive(Facet, Debug)]
pub struct HomeShowReport {
    pub path: String,
}

/// Show the home path.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct HomeShowArgs {}

impl HomeShowArgs {
    /// # Errors
    ///
    /// This function does not return any errors.
    pub fn invoke(self) -> Result<CliOutput> {
        Ok(CliOutput::facet(HomeShowReport {
            path: APP_HOME.display().to_string(),
        }))
    }
}
