use super::clear::ConfigCredentialClearArgs;
use super::set::ConfigCredentialSetArgs;
use crate::cli::output::CliOutput;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Manage credential provider settings.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct ConfigCredentialArgs {
    #[facet(args::subcommand)]
    pub command: ConfigCredentialCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum ConfigCredentialCommand {
    /// Update configuration and save atomically.
    Set(ConfigCredentialSetArgs),
    /// Reset credential settings to defaults.
    Clear(ConfigCredentialClearArgs),
}

impl ConfigCredentialArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            ConfigCredentialCommand::Set(args) => args.invoke(home, cancellation),
            ConfigCredentialCommand::Clear(args) => args.invoke(home, cancellation),
        }
    }
}
