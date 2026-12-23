use crate::cli::roots;
use crate::daemon::resolve_client_state_dir;
use crate::domain::SessionTarget;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use std::path::PathBuf;
use tokio::task::spawn_blocking;

#[derive(Facet, Arbitrary, Debug, PartialEq, Default)]
#[facet(rename_all = "kebab-case")]
pub struct AnalysisArgs {
    /// Saved session ID. Omit when supplying roots.
    #[facet(args::named, args::alias = "session-id")]
    pub session: Option<String>,
    /// Peer checkout as PATH or ALIAS=PATH. Repeat for multiple peers.
    #[facet(args::named, default)]
    pub root: Vec<String>,
    /// Dependency checkout as ALIAS=PATH. Requires --root.
    #[facet(args::named, args::alias = "extra-repo", default)]
    pub dep_root: Vec<String>,
    /// Override the session state directory.
    #[facet(args::named)]
    pub state_dir: Option<PathBuf>,
}

impl AnalysisArgs {
    pub(crate) async fn resolve(self) -> eyre::Result<(SessionTarget, Option<PathBuf>)> {
        spawn_blocking(move || {
            Ok((
                roots::target(self.session, self.root, self.dep_root)?,
                resolve_client_state_dir(self.state_dir)?,
            ))
        })
        .await?
    }
}

pub(crate) fn input(
    name: &str,
    named: Option<String>,
    positional: Option<String>,
) -> eyre::Result<String> {
    match (named, positional) {
        (Some(s), None) | (None, Some(s)) if !s.trim().is_empty() => Ok(s),
        _ => Err(eyre::eyre!(
            "provide {name} once, either positionally or with --{name}"
        )),
    }
}
