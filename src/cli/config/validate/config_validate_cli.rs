use crate::cli::output::CliOutput;
use crate::operations::ConfigValidateRequest;
use crate::operations::config_validate;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Validate configuration offline without writing.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct ConfigValidateArgs {}

impl ConfigValidateArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let Self {} = self;
        let request = ConfigValidateRequest;
        Ok(CliOutput::facet(config_validate(
            request,
            home,
            cancellation,
        )?))
    }
}
