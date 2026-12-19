use crate::cli::output::CliOutput;
use crate::cli::roots;
use crate::paths::CacheHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Build an offline canonical snapshot.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct PackArgs {
    /// Peer checkout as PATH or ALIAS=PATH.
    #[facet(args::named, default)]
    pub root: Vec<String>,
    /// Dependency checkout as ALIAS=PATH. Repeat for additional dependencies.
    #[facet(args::named, default)]
    pub dep_root: Vec<String>,
    /// Maximum estimated tokens in the snapshot.
    #[facet(args::named)]
    pub max_tokens: Option<u32>,
    /// Omit Git commits from the snapshot.
    #[facet(args::named, default)]
    pub no_git_history: bool,
    /// Write the snapshot body to this file.
    #[facet(args::named)]
    pub output: Option<String>,
}

impl PackArgs {
    pub(crate) fn invoke(self, c: &CancellationScope) -> eyre::Result<CliOutput> {
        use crate::operations::PackRequest;
        use crate::operations::run_pack;
        let request = PackRequest {
            config: roots::config(
                self.root,
                self.dep_root,
                self.max_tokens,
                self.no_git_history,
            )?,
            output: self.output.map(Into::into),
        };
        Ok(CliOutput::facet(run_pack(
            request,
            &CacheHome::resolve()?,
            c,
        )?))
    }
}
