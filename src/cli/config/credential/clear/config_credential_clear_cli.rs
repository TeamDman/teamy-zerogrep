use crate::cli::output::CliOutput;
use crate::operations::ConfigCredentialClearRequest;
use crate::operations::config_credential_clear;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Reset credential settings to defaults.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct ConfigCredentialClearArgs;

impl ConfigCredentialClearArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let Self = self;
        let request = ConfigCredentialClearRequest;
        Ok(CliOutput::facet(config_credential_clear(
            request,
            home,
            cancellation,
        )?))
    }
}
