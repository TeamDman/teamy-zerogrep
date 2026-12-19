use crate::cli::output::CliOutput;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Change session roots.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct SessionRootArgs {
    #[facet(args::subcommand)]
    pub command: SessionRootCommand,
}

#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[repr(u8)]
pub enum SessionRootCommand {
    Add(super::add::SessionRootAddArgs),
    Remove(super::remove::SessionRootRemoveArgs),
}

impl SessionRootArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        match self.command {
            SessionRootCommand::Add(a) => a.invoke(c),
            SessionRootCommand::Remove(a) => a.invoke(c),
        }
    }
}
