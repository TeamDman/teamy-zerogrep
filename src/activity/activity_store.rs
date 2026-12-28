use super::ActivitySnapshot;
use super::ObservedActiveRequest;
use super::RequestActivityRecord;
use super::is_pid_alive;
use crate::credentials::AuthSessionStore;
use crate::paths::ActivityHome;
use std::fs;
use std::io::ErrorKind;
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

/// Maximum number of completed/timed-out/failed/cancelled records retained under `recent/`.
pub const MAX_RECENT_ACTIVITY_RECORDS: usize = 50;

/// Atomic, cross-process, non-fatal filesystem store for live and recent ZeroGrep request records.
///
/// Every write/remove/prune operation swallows I/O failures with a `tracing::debug!` log so
/// telemetry persistence can never fail or abort a real ZeroGrep query.
#[derive(Debug, Clone)]
pub struct ActivityStore {
    home: ActivityHome,
    max_recent: usize,
}

impl ActivityStore {
    /// Construct a store rooted at `home` retaining the newest [`MAX_RECENT_ACTIVITY_RECORDS`].
    #[must_use]
    pub const fn new(home: ActivityHome) -> Self {
        Self {
            home,
            max_recent: MAX_RECENT_ACTIVITY_RECORDS,
        }
    }

    /// Override the bounded recent-history capacity (useful in deterministic retention tests).
    #[must_use]
    pub const fn with_max_recent(mut self, max_recent: usize) -> Self {
        self.max_recent = max_recent;
        self
    }

    /// Directory backing this telemetry store.
    #[must_use]
    pub const fn home(&self) -> &ActivityHome {
        &self.home
    }

    /// Atomically persist an active in-flight request record under `active/<request_id>.json`.
    /// Never fails the caller on I/O errors.
    pub fn write_active(&self, record: &RequestActivityRecord) {
        if let Err(error) =
            self.try_write_json(&self.home.active_record_path(&record.request_id), record)
        {
            tracing::debug!(
                %error,
                request_id = %record.request_id,
                "ignoring non-fatal active telemetry write failure"
            );
        }
    }

    /// Move a finished request into `recent/<request_id>.json`, remove its `active/` entry, and
    /// prune `recent/` to the bounded ring size. Never fails the caller on I/O errors.
    pub fn finish_record(&self, record: &RequestActivityRecord) {
        if let Err(error) =
            self.try_write_json(&self.home.recent_record_path(&record.request_id), record)
        {
            tracing::debug!(
                %error,
                request_id = %record.request_id,
                "ignoring non-fatal recent telemetry write failure"
            );
        }
        self.remove_active(&record.request_id);
        self.prune_recent();
    }

    /// Remove an active record file if present. Never fails the caller.
    pub fn remove_active(&self, request_id: &str) {
        let path = self.home.active_record_path(request_id);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                tracing::debug!(
                    %error,
                    path = %path.display(),
                    "ignoring non-fatal active telemetry removal failure"
                );
            }
        }
    }

    /// Remove stale `active/*.json` entries whose owning process is no longer alive.
    /// Returns the number of stale files removed.
    #[must_use]
    pub fn prune_stale_active(&self) -> usize {
        self.prune_stale_active_with_liveness(is_pid_alive)
    }

    /// Remove stale `active/*.json` entries using a caller-provided PID liveness predicate.
    #[must_use]
    pub fn prune_stale_active_with_liveness(&self, pid_alive: impl Fn(u32, u64) -> bool) -> usize {
        let mut removed = 0;
        for (path, record) in read_records_in_dir(&self.home.active_dir()) {
            if !pid_alive(record.pid, record.started_at_unix_ms) && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// Read a point-in-time snapshot of all active and recent records using live OS PID checks.
    #[must_use]
    pub fn read_snapshot(&self) -> ActivitySnapshot {
        self.read_snapshot_with_liveness(AuthSessionStore::now_unix_ms(), is_pid_alive)
    }

    /// Read a point-in-time snapshot using explicit wall-clock time and PID liveness check.
    #[must_use]
    pub fn read_snapshot_with_liveness(
        &self,
        now_ms: u64,
        pid_alive: impl Fn(u32, u64) -> bool,
    ) -> ActivitySnapshot {
        let mut active: Vec<ObservedActiveRequest> = read_records_in_dir(&self.home.active_dir())
            .into_iter()
            .map(|(_, record)| ObservedActiveRequest::observe(record, now_ms, &pid_alive))
            .collect();
        active.sort_by(|left, right| {
            left.liveness
                .is_stale()
                .cmp(&right.liveness.is_stale())
                .then_with(|| {
                    right
                        .record
                        .started_at_unix_ms
                        .cmp(&left.record.started_at_unix_ms)
                })
                .then_with(|| left.record.request_id.cmp(&right.record.request_id))
        });

        let mut recent: Vec<RequestActivityRecord> = read_records_in_dir(&self.home.recent_dir())
            .into_iter()
            .map(|(_, record)| record)
            .collect();
        recent.sort_by(|left, right| {
            right
                .recency_unix_ms()
                .cmp(&left.recency_unix_ms())
                .then_with(|| right.started_at_unix_ms.cmp(&left.started_at_unix_ms))
                .then_with(|| right.request_id.cmp(&left.request_id))
        });
        recent.truncate(self.max_recent);

        ActivitySnapshot {
            captured_at_unix_ms: now_ms,
            activity_dir: self.home.0.clone(),
            active,
            recent,
        }
    }

    fn try_write_json(&self, path: &Path, record: &RequestActivityRecord) -> eyre::Result<()> {
        self.home.ensure_dirs()?;
        let mut json = facet_json::to_string_pretty(record)?;
        json.push('\n');
        atomic_write_best_effort(path, json.as_bytes())
    }

    fn prune_recent(&self) {
        let mut entries = read_records_in_dir(&self.home.recent_dir());
        if entries.len() <= self.max_recent {
            return;
        }
        entries.sort_by(|(_, left), (_, right)| {
            right
                .recency_unix_ms()
                .cmp(&left.recency_unix_ms())
                .then_with(|| right.started_at_unix_ms.cmp(&left.started_at_unix_ms))
                .then_with(|| right.request_id.cmp(&left.request_id))
        });
        for (path, _) in entries.into_iter().skip(self.max_recent) {
            if let Err(error) = fs::remove_file(&path)
                && error.kind() != ErrorKind::NotFound
            {
                tracing::debug!(
                    %error,
                    path = %path.display(),
                    "ignoring non-fatal recent telemetry prune failure"
                );
            }
        }
    }
}

fn read_records_in_dir(dir: &Path) -> Vec<(std::path::PathBuf, RequestActivityRecord)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::debug!(%error, dir = %dir.display(), "ignoring unreadable activity directory");
            return Vec::new();
        }
    };
    let mut records = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                tracing::debug!(%error, path = %path.display(), "skipping unreadable telemetry record");
                continue;
            }
        };
        match facet_json::from_slice::<RequestActivityRecord>(&bytes) {
            Ok(record) => records.push((path, record)),
            Err(error) => {
                tracing::debug!(%error, path = %path.display(), "skipping corrupt telemetry record");
            }
        }
    }
    records
}

fn atomic_write_best_effort(path: &Path, data: &[u8]) -> eyre::Result<()> {
    let temp = path.with_file_name(format!(".{}.tmp", Uuid::new_v4()));
    let mut file = fs::File::create_new(&temp)?;
    let write_outcome = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.flush()?;
        drop(file);
        let mut last_error = None;
        for attempt in 0..3 {
            match fs::rename(&temp, path) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == ErrorKind::PermissionDenied && attempt < 2 => {
                    last_error = Some(error);
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error.unwrap_or_else(|| std::io::Error::other("atomic rename failed")))
    })();
    if let Err(error) = write_outcome {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivitySource;
    use crate::activity::ProcessLiveness;
    use crate::activity::RequestPhase;

    #[test]
    fn atomic_active_to_recent_bounded_retention_and_stale_pid_pruning() -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        let store =
            ActivityStore::new(ActivityHome(temp.path().join("activity"))).with_max_recent(5);

        // 1. Write two active records: one live PID, one exited PID.
        let mut live = RequestActivityRecord::new_active(
            "live-req".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            None,
            "demo · live",
            10_000,
        );
        live.pid = 4242;
        live.last_heartbeat_unix_ms = 12_000;
        store.write_active(&live);

        let mut stale = RequestActivityRecord::new_active(
            "stale-req".into(),
            ActivitySource::Cli,
            "warm",
            None,
            "demo · dead",
            9_000,
        );
        stale.pid = 9999;
        stale.last_heartbeat_unix_ms = 9_500;
        store.write_active(&stale);

        let snap = store.read_snapshot_with_liveness(13_000, |pid, _| pid == 4242);
        assert_eq!(snap.active.len(), 2);
        assert_eq!(snap.active[0].record.request_id, "live-req");
        assert_eq!(snap.active[0].liveness, ProcessLiveness::Alive);
        assert_eq!(snap.active[1].record.request_id, "stale-req");
        assert_eq!(snap.active[1].liveness, ProcessLiveness::StalePidExited);

        // 2. Prune stale active removes only the dead PID file.
        let pruned = store.prune_stale_active_with_liveness(|pid, _| pid == 4242);
        assert_eq!(pruned, 1);
        let after_prune = store.read_snapshot_with_liveness(13_500, |pid, _| pid == 4242);
        assert_eq!(after_prune.active.len(), 1);
        assert_eq!(after_prune.active[0].record.request_id, "live-req");

        // 3. Finishing 8 records retains only the newest 5 in `recent/`.
        for idx in 0_u64..8 {
            let mut rec = RequestActivityRecord::new_active(
                format!("done-{idx:02}"),
                ActivitySource::Mcp,
                "locate",
                None,
                format!("task-{idx}"),
                20_000 + idx * 1_000,
            );
            rec.phase = RequestPhase::Completed;
            rec.finished_at_unix_ms = Some(20_500 + idx * 1_000);
            rec.elapsed_ms = 500;
            store.write_active(&rec);
            store.finish_record(&rec);
        }

        let after_finish = store.read_snapshot_with_liveness(35_000, |pid, _| pid == 4242);
        assert_eq!(after_finish.recent.len(), 5);
        let ids: Vec<&str> = after_finish
            .recent
            .iter()
            .map(|r| r.request_id.as_str())
            .collect();
        assert_eq!(ids, ["done-07", "done-06", "done-05", "done-04", "done-03"]);
        Ok(())
    }

    #[test]
    fn non_fatal_on_unwritable_store_path_and_skips_corrupt_json() -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        // Place a regular file where the activity directory would be created.
        let blocked = temp.path().join("blocked");
        fs::write(&blocked, "not a directory")?;
        let broken_store = ActivityStore::new(ActivityHome(blocked));
        let rec = RequestActivityRecord::new_active(
            "req-1".into(),
            ActivitySource::Cli,
            "warm",
            None,
            "demo",
            1_000,
        );
        // Must not panic or return an error.
        broken_store.write_active(&rec);
        broken_store.finish_record(&rec);
        assert_eq!(broken_store.read_snapshot().active.len(), 0);

        // Corrupt JSON file in active/ must be ignored on read.
        let healthy = ActivityStore::new(ActivityHome(temp.path().join("healthy")));
        healthy.home().ensure_dirs()?;
        fs::write(healthy.home().active_dir().join("broken.json"), "{not json")?;
        healthy.write_active(&rec);
        let snap = healthy.read_snapshot_with_liveness(1_500, |_, _| true);
        assert_eq!(snap.active.len(), 1);
        assert_eq!(snap.active[0].record.request_id, "req-1");
        Ok(())
    }
}
