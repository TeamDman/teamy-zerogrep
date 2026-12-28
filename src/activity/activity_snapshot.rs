use super::ObservedActiveRequest;
use super::ProcessLiveness;
use super::RequestActivityRecord;
use super::RequestPhase;
use super::observed_active_request::format_compact_bytes;
use super::observed_active_request::format_compact_duration_ms;
use super::observed_active_request::format_compact_tokens;
use facet::Facet;
use std::io::Write;
use std::path::PathBuf;

/// Point-in-time snapshot of all active in-flight and recent completed/failed ZeroGrep requests.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct ActivitySnapshot {
    pub captured_at_unix_ms: u64,
    pub activity_dir: PathBuf,
    pub active: Vec<ObservedActiveRequest>,
    pub recent: Vec<RequestActivityRecord>,
}

impl ActivitySnapshot {
    /// Count of active records whose owning process is currently alive.
    #[must_use]
    pub fn alive_active_count(&self) -> usize {
        self.active
            .iter()
            .filter(|entry| entry.liveness == ProcessLiveness::Alive)
            .count()
    }

    /// Count of active records detected as stale (exited PID or expired heartbeat).
    #[must_use]
    pub fn stale_active_count(&self) -> usize {
        self.active
            .iter()
            .filter(|entry| entry.liveness.is_stale())
            .count()
    }

    /// Render a concise, human- and agent-readable status summary to `writer`.
    ///
    /// # Errors
    /// Propagates write errors from `writer`.
    pub fn write_text<W: Write + ?Sized>(
        &self,
        writer: &mut W,
        recent_limit: Option<usize>,
        active_only: bool,
    ) -> eyre::Result<()> {
        let alive = self.alive_active_count();
        let stale = self.stale_active_count();
        if stale > 0 {
            writeln!(
                writer,
                "ZeroGrep Activity ({alive} active, {stale} stale · {} recent)",
                self.recent.len()
            )?;
        } else {
            writeln!(
                writer,
                "ZeroGrep Activity ({} active · {} recent)",
                self.active.len(),
                self.recent.len()
            )?;
        }
        writeln!(writer, "Activity dir: {}", self.activity_dir.display())?;

        if self.active.is_empty() {
            writeln!(writer, "\nACTIVE: none (idle)")?;
        } else {
            writeln!(writer, "\nACTIVE ({}):", self.active.len())?;
            for entry in &self.active {
                write_active_entry(writer, entry)?;
            }
        }

        if !active_only {
            let max_recent = recent_limit.unwrap_or(15);
            let shown = self.recent.len().min(max_recent);
            if self.recent.is_empty() {
                writeln!(writer, "\nRECENT: none")?;
            } else {
                writeln!(writer, "\nRECENT ({shown} of {}):", self.recent.len())?;
                for record in self.recent.iter().take(shown) {
                    write_recent_entry(writer, record, self.captured_at_unix_ms)?;
                }
            }
        }
        Ok(())
    }
}

fn write_active_entry<W: Write + ?Sized>(
    writer: &mut W,
    entry: &ObservedActiveRequest,
) -> eyre::Result<()> {
    let record = &entry.record;
    let badge = if entry.liveness.is_stale() {
        "STALE"
    } else {
        record.phase.badge()
    };
    write!(writer, "  [{badge}] {}", record.tool_name)?;
    if let Some(session_id) = &record.session_id {
        write!(writer, "  session={}", session_id.as_str())?;
    }
    if let Some(route) = &record.route {
        write!(writer, "  route={route}")?;
    }
    if let Some(model) = &record.model {
        write!(writer, "  model={model}")?;
    }
    writeln!(writer)?;

    let short_id: String = record.request_id.chars().take(8).collect();
    write!(
        writer,
        "    id={short_id}  src={}  pid={}  {}",
        record.source.label(),
        record.pid,
        entry.liveness_summary()
    )?;
    if let Some(detail) = &record.phase_detail {
        write!(writer, "  ({detail})")?;
    }
    writeln!(writer)?;

    write!(
        writer,
        "    elapsed {}  attempt {}",
        format_compact_duration_ms(entry.live_elapsed_ms),
        record.attempt
    )?;
    if let (Some(wait_ms), Some(timeout_ms)) = (
        entry.live_first_token_wait_ms,
        record.first_token_timeout_ms,
    ) && timeout_ms > 0
        && record.ttft_ms.is_none()
    {
        #[expect(
            clippy::cast_precision_loss,
            reason = "wait budget percentage is an approximate display value"
        )]
        let pct = ((100.0 * wait_ms as f64) / timeout_ms as f64).clamp(0.0, 100.0);
        write!(
            writer,
            " · wait {} / {} ({pct:.0}%)",
            format_compact_duration_ms(wait_ms),
            format_compact_duration_ms(timeout_ms),
        )?;
    }
    if let Some(ttft_ms) = record.ttft_ms {
        write!(writer, " · ttft {}", format_compact_duration_ms(ttft_ms))?;
    }
    if record.est_input_tokens > 0 {
        write!(
            writer,
            " · est_in {} tok",
            format_compact_tokens(record.est_input_tokens as u64)
        )?;
    }
    if record.chunks_received > 0 || record.bytes_received > 0 {
        write!(
            writer,
            " · {} chunks ({})",
            record.chunks_received,
            format_compact_bytes(record.bytes_received)
        )?;
    }
    if let Some(tps) = record.tokens_per_sec
        && tps > 0.0
    {
        write!(writer, " · ~{tps:.1} tok/s")?;
    }
    if let Some(sse_age_ms) = entry.last_sse_age_ms {
        write!(
            writer,
            " · SSE {} ago",
            format_compact_duration_ms(sse_age_ms)
        )?;
    }
    writeln!(writer)?;

    if !record.target_summary.is_empty() {
        writeln!(writer, "    target: {}", record.target_summary)?;
    }
    Ok(())
}

fn write_recent_entry<W: Write + ?Sized>(
    writer: &mut W,
    record: &RequestActivityRecord,
    captured_at_unix_ms: u64,
) -> eyre::Result<()> {
    let badge = record.phase.badge();
    write!(
        writer,
        "  {badge:<9} {:<7} {:<16}",
        format_compact_duration_ms(record.elapsed_ms),
        record.tool_name,
    )?;
    if let Some(session_id) = &record.session_id {
        write!(writer, " session={}", session_id.as_str())?;
    }
    write!(writer, " [{}]", record.source.label())?;
    if let Some(route) = &record.route {
        write!(writer, " {route}")?;
    }
    if let Some(read) = record.repo_tokens_read
        && read > 0
    {
        write!(writer, " {} tok", format_compact_tokens(read as u64))?;
        if let Some(hit) = record.cached_pct {
            write!(writer, " ({hit:.1}% cached)")?;
        }
        if let Some(out) = record.compressed_output_tokens
            && out > 0
        {
            write!(writer, " -> {} out", format_compact_tokens(out as u64))?;
            if let Some(ratio) = record.compression_ratio {
                write!(writer, " ({ratio:.1}x)")?;
            }
        }
    }
    if let Some(cost) = record.cost_usd
        && cost > 0.0
    {
        write!(writer, " ${cost:.4}")?;
    }
    if record.phase != RequestPhase::Completed
        && let Some(err) = &record.error_reason
    {
        write!(writer, " err: {err}")?;
    }
    let age_ms = captured_at_unix_ms.saturating_sub(record.recency_unix_ms());
    if age_ms < 5_000 {
        writeln!(writer, " · just now")?;
    } else {
        writeln!(writer, " · {} ago", format_compact_duration_ms(age_ms))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivitySource;
    use crate::domain::SessionId;

    #[test]
    fn formats_active_stale_and_recent_entries_concisely() -> eyre::Result<()> {
        let mut active_rec = RequestActivityRecord::new_active(
            "abcdef12-3456".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            Some(SessionId::new("cloud-terrastodon")?),
            "cloud-terrastodon · trace routing",
            100_000,
        );
        active_rec.phase = RequestPhase::WaitingForFirstToken;
        active_rec.route = Some("savant_ram".into());
        active_rec.model = Some("subq-savant-1.5".into());
        active_rec.first_token_wait_started_unix_ms = Some(102_000);
        active_rec.first_token_timeout_ms = Some(180_000);
        active_rec.last_heartbeat_unix_ms = 143_000;
        active_rec.est_input_tokens = 312_400;

        let mut stale_rec = RequestActivityRecord::new_active(
            "deadbeef-0000".into(),
            ActivitySource::Cli,
            "warm",
            None,
            "warm demo",
            50_000,
        );
        stale_rec.elapsed_ms = 18_400;
        stale_rec.last_heartbeat_unix_ms = 68_400;

        let mut completed = RequestActivityRecord::new_active(
            "99999999-1111".into(),
            ActivitySource::Daemon,
            "surgical_brief",
            Some(SessionId::new("cloud-terrastodon")?),
            "cloud-terrastodon · inspect",
            10_000,
        );
        completed.phase = RequestPhase::Completed;
        completed.elapsed_ms = 12_400;
        completed.finished_at_unix_ms = Some(22_400);
        completed.route = Some("savant_ram".into());
        completed.repo_tokens_read = Some(200_000);
        completed.cached_tokens = Some(180_000);
        completed.compressed_output_tokens = Some(2_000);
        completed.cost_usd = Some(0.0082);
        completed.recompute_ratios();

        let snapshot = ActivitySnapshot {
            captured_at_unix_ms: 144_200,
            activity_dir: PathBuf::from("C:/tmp/activity"),
            active: vec![
                ObservedActiveRequest::observe(active_rec, 144_200, |_, _| true),
                ObservedActiveRequest::observe(stale_rec, 144_200, |_, _| false),
            ],
            recent: vec![completed],
        };

        let mut buf = Vec::new();
        snapshot.write_text(&mut buf, Some(10), false)?;
        let text = String::from_utf8(buf)?;
        assert!(text.contains("1 active, 1 stale"), "{text}");
        assert!(text.contains("[WAIT TTFT] surgical_brief"), "{text}");
        assert!(text.contains("alive 1.2s ago"), "{text}");
        assert!(text.contains("wait 42.2s / 3m 0s"), "{text}");
        assert!(text.contains("[STALE] warm"), "{text}");
        assert!(text.contains("Stale (PID exited)"), "{text}");
        assert!(text.contains("90.0% cached"), "{text}");
        assert!(text.contains("100.0x"), "{text}");
        assert!(text.contains("$0.0082"), "{text}");
        Ok(())
    }
}
