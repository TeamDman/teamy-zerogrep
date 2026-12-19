use crate::credentials::AuthSessionStore;
use crate::domain::RootSet;
use crate::domain::SessionId;
use crate::domain::SessionTarget;
use crate::session::Ledger;
use crate::session::SessionStore;
use crate::subq::SubqError;
use crate::subq::SubqRuntime;
use std::fs;
use std::path::PathBuf;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

pub(super) async fn require_auth(
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> Result<(), SubqError> {
    c.bail_if_cancelled()?;
    runtime
        .auth
        .require_api_key(AuthSessionStore::now_unix_ms())
        .await?;
    Ok(())
}

// Resolving roots for local tools must never create a session or a ledger directory.
pub(super) async fn roots(
    target: SessionTarget,
    state_dir: Option<PathBuf>,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<RootSet> {
    c.bail_if_cancelled()?;
    match target {
        SessionTarget::AdHoc(roots) => RootSet::new(roots.into_vec()),
        SessionTarget::Named(id) => {
            let cache = runtime.cache_home.clone();
            spawn_blocking(move || {
                Ok(SessionStore::new(&cache, state_dir.as_deref())?
                    .load(&id)?
                    .state
                    .config
                    .roots)
            })
            .await?
        }
    }
}

// Snap and focused reads can record usage without packing a Repo-RAM prefix.
pub(super) async fn resolve(
    target: SessionTarget,
    state_dir: Option<PathBuf>,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<(RootSet, Ledger)> {
    let cache = runtime.cache_home.clone();
    c.bail_if_cancelled()?;
    spawn_blocking(move || {
        let store = SessionStore::new(&cache, state_dir.as_deref())?;
        let (roots, id) = match target {
            SessionTarget::AdHoc(roots) => {
                let roots = RootSet::new(roots.into_vec())?;
                let id = SessionId::auto_from_roots(roots.as_slice());
                (roots, id)
            }
            SessionTarget::Named(id) => (store.load(&id)?.state.config.roots, id),
        };
        fs::create_dir_all(store.path(&id))?;
        Ok((roots, store.ledger(&id)))
    })
    .await?
}
