use crate::cli::output::CliOutput;
use crate::operations::ConfigModelSetRequest;
use crate::operations::config_model_set;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct ConfigModelSetArgs {
    /// Pinned Savant model name.
    #[facet(args::named)]
    pub savant: Option<String>,
    /// Pinned Snap model name.
    #[facet(args::named)]
    pub snap: Option<String>,
}

impl ConfigModelSetArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = ConfigModelSetRequest {
            savant: self.savant,
            snap: self.snap,
        };
        Ok(CliOutput::facet(config_model_set(
            request,
            home,
            cancellation,
        )?))
    }
}
