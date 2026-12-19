use crate::domain::NamedRoot;
use crate::domain::RootRole;
use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::domain::TokenBudget;
use crate::packer::PackConfig;

pub(super) fn target(
    session: Option<String>,
    peers: Vec<String>,
    deps: Vec<String>,
) -> eyre::Result<SessionTarget> {
    if let Some(id) = session {
        eyre::ensure!(
            peers.is_empty() && deps.is_empty(),
            "choose either --session or --root with optional --dep-root"
        );
        return Ok(SessionTarget::Named(SessionId::new(id)?));
    }
    eyre::ensure!(
        !peers.is_empty(),
        "provide --session or at least one --root"
    );
    Ok(SessionTarget::AdHoc(parse(peers, deps)?))
}

pub(super) fn parse(peers: Vec<String>, deps: Vec<String>) -> eyre::Result<RootSet> {
    eyre::ensure!(!peers.is_empty(), "provide at least one --root");
    let mut roots = peers
        .into_iter()
        .map(|s| NamedRoot::parse_cli_spec(&s, RootRole::Peer))
        .collect::<eyre::Result<Vec<_>>>()?;
    for spec in deps {
        roots.push(NamedRoot::parse_cli_spec(&spec, RootRole::Dependency)?);
    }
    if roots.len() == 1 {
        roots[0].snapshot_prefix.clear();
    }
    RootSet::new(roots)
}
pub(super) fn config(
    peers: Vec<String>,
    deps: Vec<String>,
    max: Option<u32>,
    no_history: bool,
) -> eyre::Result<PackConfig> {
    let roots = parse(peers, deps)?;
    let mut cfg = PackConfig::new(roots.as_slice()[0].alias.as_str().into(), roots);
    cfg.max_tokens = max.map(TokenBudget::new).transpose()?.unwrap_or_default();
    cfg.include_git_history = !no_history;
    Ok(cfg)
}
