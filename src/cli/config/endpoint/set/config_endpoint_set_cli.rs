use crate::cli::output::CliOutput;
use crate::operations::ConfigEndpointSetRequest;
use crate::operations::config_endpoint_set;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct ConfigEndpointSetArgs {
    /// HTTP or HTTPS base URL.
    #[facet(args::named)]
    pub url: String,
}

impl ConfigEndpointSetArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = ConfigEndpointSetRequest { url: self.url };
        Ok(CliOutput::facet(config_endpoint_set(
            request,
            home,
            cancellation,
        )?))
    }
}
