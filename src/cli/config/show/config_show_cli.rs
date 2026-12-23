use crate::cli::output::CliOutput;
use crate::operations::ConfigShowRequest;
use crate::operations::config_show;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Show effective configuration with redacted broker references.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct ConfigShowArgs {}

impl ConfigShowArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let Self {} = self;
        let request = ConfigShowRequest;
        Ok(CliOutput::facet(config_show(request, home, cancellation)?))
    }
}
