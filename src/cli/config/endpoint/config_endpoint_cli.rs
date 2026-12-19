use super::set::ConfigEndpointSetArgs;
use crate::cli::output::CliOutput;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Configure the SubQ API endpoint.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct ConfigEndpointArgs {
    #[facet(args::subcommand)]
    pub command: ConfigEndpointCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum ConfigEndpointCommand {
    /// Update configuration and save atomically.
    Set(ConfigEndpointSetArgs),
}

impl ConfigEndpointArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            ConfigEndpointCommand::Set(args) => args.invoke(home, cancellation),
        }
    }
}
