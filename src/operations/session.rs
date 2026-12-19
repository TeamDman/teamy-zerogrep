use super::SessionReport;
use super::SessionRequest;
use crate::session::SessionStore;
use teamy_cancellation::CancellationScope;

/// # Errors
/// Reports cancellation, invalid mutations, packing and storage errors.
pub fn run_session(
    request: SessionRequest,
    store: &SessionStore,
    c: &CancellationScope,
) -> eyre::Result<SessionReport> {
    c.bail_if_cancelled()?;
    let mut report = SessionReport::default();
    let s = match request {
        SessionRequest::List => {
            report.sessions = store.list()?;
            return Ok(report);
        }
        SessionRequest::Delete(id) => {
            store.delete(&id)?;
            report.deleted = Some(id);
            return Ok(report);
        }
        SessionRequest::Create(id, cfg) => store.create(id, cfg, c)?,
        SessionRequest::Status(id) => store.load(&id)?,
        SessionRequest::Compact(id) => {
            let mut s = store.load(&id)?;
            s.compact_snapshot(c)?;
            s
        }
        SessionRequest::Add(id, root, repack, promote) => {
            let mut s = store.load(&id)?;
            s.add_root(root, repack, promote, c)?;
            s
        }
        SessionRequest::Remove(id, alias, repack, promote) => {
            let mut s = store.load(&id)?;
            s.remove_root(&alias, repack, promote, c)?;
            s
        }
    };
    report.status = Some(s.status());
    Ok(report)
}
