use super::credential::ConfigCredentialArgs;
use super::endpoint::ConfigEndpointArgs;
use super::model::ConfigModelArgs;
use super::show::ConfigShowArgs;
use super::validate::ConfigValidateArgs;
use crate::cli::output::CliOutput;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage offline SubQ configuration.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct ConfigArgs {
    #[facet(args::subcommand)]
    pub command: ConfigCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum ConfigCommand {
    /// Show effective configuration with redacted broker references.
    Show(ConfigShowArgs),
    /// Validate configuration offline without writing.
    Validate(ConfigValidateArgs),
    /// Configure the SubQ API endpoint.
    Endpoint(ConfigEndpointArgs),
    /// Configure pinned model identifiers.
    Model(ConfigModelArgs),
    /// Manage credential provider settings.
    Credential(ConfigCredentialArgs),
}

impl ConfigArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            ConfigCommand::Show(args) => args.invoke(home, cancellation),
            ConfigCommand::Validate(args) => args.invoke(home, cancellation),
            ConfigCommand::Endpoint(args) => args.invoke(home, cancellation),
            ConfigCommand::Model(args) => args.invoke(home, cancellation),
            ConfigCommand::Credential(args) => args.invoke(home, cancellation),
        }
    }
}
