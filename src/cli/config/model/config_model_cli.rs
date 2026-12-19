use super::set::ConfigModelSetArgs;
use crate::cli::output::CliOutput;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Configure pinned model identifiers.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct ConfigModelArgs {
    #[facet(args::subcommand)]
    pub command: ConfigModelCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum ConfigModelCommand {
    /// Update configuration and save atomically.
    Set(ConfigModelSetArgs),
}

impl ConfigModelArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        match self.command {
            ConfigModelCommand::Set(args) => args.invoke(home, cancellation),
        }
    }
}
