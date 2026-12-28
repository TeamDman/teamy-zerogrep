use crate::activity::ActivitySnapshot;
use crate::activity::ActivityStore;
use crate::cli::output::CliOutput;
use crate::paths::ActivityHome;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use eyre::WrapErr;
use facet::Facet;
use figue as args;
use std::io;
use std::io::IsTerminal;
use std::io::Write;
use std::time::Duration;
use teamy_cancellation::CancellableWriter;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

const DEFAULT_WATCH_INTERVAL_MS: u64 = 1_000;
const MIN_WATCH_INTERVAL_MS: u64 = 200;
const MAX_WATCH_INTERVAL_MS: u64 = 30_000;

/// Inspect live in-flight and recent ZeroGrep requests across MCP, CLI, CTMP, and daemon processes.
#[derive(Facet, Arbitrary, Debug, Default, PartialEq)]
#[facet(rename_all = "kebab-case")]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent CLI switches for live watch, JSON rendering, active-only filtering, and stale cleanup"
)]
pub struct ActivityArgs {
    /// Continuously refresh activity until cancelled (Ctrl+C or --stop-after).
    #[facet(args::named, default)]
    pub watch: bool,
    /// Refresh interval in milliseconds when --watch is active (default 1000, clamped 200..30000).
    #[facet(args::named)]
    pub interval_ms: Option<u64>,
    /// Emit structured JSON instead of the concise text table, even on interactive terminals.
    #[facet(args::named, default)]
    pub json: bool,
    /// Show only active in-flight requests and omit recent completed history.
    #[facet(args::named, default)]
    pub active_only: bool,
    /// Maximum number of recent completed/failed entries to show in text mode (default 15).
    #[facet(args::named)]
    pub limit: Option<usize>,
    /// Remove stale active telemetry records whose owning OS process has exited before displaying.
    #[facet(args::named, default)]
    pub prune_stale: bool,
}

impl ActivityArgs {
    pub(crate) async fn invoke(self, cancellation: &CancellationScope) -> eyre::Result<CliOutput> {
        cancellation.bail_if_cancelled()?;
        let store = spawn_blocking(resolve_store).await??;
        if self.prune_stale {
            let prune_store = store.clone();
            let removed = spawn_blocking(move || prune_store.prune_stale_active()).await?;
            tracing::info!(removed, "pruned stale active telemetry records");
        }
        if self.watch {
            return self.run_watch(store, cancellation).await;
        }
        let snapshot = spawn_blocking(move || store.read_snapshot()).await?;
        let limit = self.limit;
        let active_only = self.active_only;
        Ok(CliOutput::facet_with_text(
            snapshot,
            self.json,
            move |snap, writer| snap.write_text(writer, limit, active_only),
        ))
    }

    async fn run_watch(
        self,
        store: ActivityStore,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let interval_ms = self
            .interval_ms
            .unwrap_or(DEFAULT_WATCH_INTERVAL_MS)
            .clamp(MIN_WATCH_INTERVAL_MS, MAX_WATCH_INTERVAL_MS);
        let interval = Duration::from_millis(interval_ms);
        let stdout_is_terminal = io::stdout().is_terminal();

        loop {
            let read_store = store.clone();
            let snapshot = spawn_blocking(move || read_store.read_snapshot()).await?;
            let render_result = render_watch_frame(
                &snapshot,
                self.json,
                self.limit,
                self.active_only,
                stdout_is_terminal,
                cancellation,
            );
            render_result?;

            tokio::select! {
                biased;
                () = cancellation.cancelled() => return Ok(CliOutput::none()),
                () = tokio::time::sleep(interval) => {}
            }
        }
    }
}

fn resolve_store() -> eyre::Result<ActivityStore> {
    let home = AppHome::resolve()?;
    Ok(ActivityStore::new(ActivityHome::for_app_home(&home)))
}

fn render_watch_frame(
    snapshot: &ActivitySnapshot,
    json: bool,
    limit: Option<usize>,
    active_only: bool,
    stdout_is_terminal: bool,
    cancellation: &CancellationScope,
) -> eyre::Result<()> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    let mut writer = CancellableWriter::new(&mut lock, cancellation);
    write_watch_frame_to(
        snapshot,
        json,
        limit,
        active_only,
        stdout_is_terminal,
        &mut writer,
    )?;
    writer.flush().wrap_err("failed to flush watch output")
}

/// Write one watch refresh frame into `writer` (NDJSON when `json`, concise text otherwise).
///
/// # Errors
/// Propagates serialization or writer I/O failures.
pub fn write_watch_frame_to<W: Write + ?Sized>(
    snapshot: &ActivitySnapshot,
    json: bool,
    limit: Option<usize>,
    active_only: bool,
    is_terminal: bool,
    writer: &mut W,
) -> eyre::Result<()> {
    if json {
        let encoded =
            facet_json::to_string(snapshot).wrap_err("failed to encode activity watch snapshot")?;
        writeln!(writer, "{encoded}").wrap_err("failed to write JSON watch frame")?;
    } else {
        if is_terminal {
            writer
                .write_all(b"\x1b[2J\x1b[H")
                .wrap_err("failed to clear terminal screen")?;
        }
        snapshot.write_text(writer, limit, active_only)?;
        if !is_terminal {
            writeln!(writer, "---").wrap_err("failed to write frame separator")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivitySource;
    use crate::activity::ObservedActiveRequest;
    use crate::activity::RequestActivityRecord;
    use std::path::PathBuf;

    #[test]
    fn watch_frame_emits_single_line_json_or_concise_text() -> eyre::Result<()> {
        let rec = RequestActivityRecord::new_active(
            "watch-1".into(),
            ActivitySource::Mcp,
            "warm",
            None,
            "demo",
            1_000,
        );
        let snapshot = ActivitySnapshot {
            captured_at_unix_ms: 2_500,
            activity_dir: PathBuf::from("C:/tmp/activity"),
            active: vec![ObservedActiveRequest::observe(rec, 2_500, |_, _| true)],
            recent: Vec::new(),
        };

        let mut json_buf = Vec::new();
        write_watch_frame_to(&snapshot, true, None, false, false, &mut json_buf)?;
        let json_line = String::from_utf8(json_buf)?;
        assert_eq!(json_line.lines().count(), 1);
        let parsed: ActivitySnapshot = facet_json::from_str(json_line.trim())?;
        assert_eq!(parsed.active.len(), 1);

        let mut text_buf = Vec::new();
        write_watch_frame_to(&snapshot, false, None, false, false, &mut text_buf)?;
        let text = String::from_utf8(text_buf)?;
        assert!(text.contains("ZeroGrep Activity (1 active"), "{text}");
        assert!(text.contains("warm"), "{text}");
        assert!(text.contains("---"), "{text}");
        Ok(())
    }
}
