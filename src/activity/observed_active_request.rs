use super::ProcessLiveness;
use super::RequestActivityRecord;
use super::RequestPhase;
use facet::Facet;

/// Heartbeat age beyond which a still-living process is flagged as having a stale heartbeat.
pub const STALE_HEARTBEAT_THRESHOLD_MS: u64 = 15_000;

/// Live point-in-time view of an active telemetry record enriched with OS PID liveness and
/// wall-clock heartbeat/wait ages.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct ObservedActiveRequest {
    pub record: RequestActivityRecord,
    pub liveness: ProcessLiveness,
    pub heartbeat_age_ms: u64,
    pub last_sse_age_ms: Option<u64>,
    pub live_elapsed_ms: u64,
    pub live_first_token_wait_ms: Option<u64>,
    pub cancellable_in_daemon: bool,
}

impl ObservedActiveRequest {
    /// Evaluate process liveness and live wall-clock durations against `now_ms`.
    #[must_use]
    pub fn observe(
        record: RequestActivityRecord,
        now_ms: u64,
        is_pid_alive: impl FnOnce(u32, u64) -> bool,
    ) -> Self {
        let heartbeat_age_ms = now_ms.saturating_sub(record.last_heartbeat_unix_ms);
        let last_sse_age_ms = record
            .last_sse_activity_unix_ms
            .map(|ts| now_ms.saturating_sub(ts));
        let pid_alive = is_pid_alive(record.pid, record.started_at_unix_ms);
        let liveness = if !pid_alive {
            ProcessLiveness::StalePidExited
        } else if heartbeat_age_ms > STALE_HEARTBEAT_THRESHOLD_MS {
            ProcessLiveness::StaleHeartbeatExpired
        } else {
            ProcessLiveness::Alive
        };

        let live_elapsed_ms = if pid_alive {
            now_ms
                .saturating_sub(record.started_at_unix_ms)
                .max(record.elapsed_ms)
        } else {
            record.elapsed_ms
        };

        let live_first_token_wait_ms = match record.phase {
            RequestPhase::WaitingForFirstToken | RequestPhase::SendingRequest
                if record.ttft_ms.is_none() =>
            {
                if pid_alive {
                    record
                        .first_token_wait_started_unix_ms
                        .map(|started| {
                            now_ms
                                .saturating_sub(started)
                                .max(record.first_token_wait_elapsed_ms.unwrap_or(0))
                        })
                        .or(record.first_token_wait_elapsed_ms)
                } else {
                    record.first_token_wait_elapsed_ms
                }
            }
            _ => record.first_token_wait_elapsed_ms,
        };

        Self {
            record,
            liveness,
            heartbeat_age_ms,
            last_sse_age_ms,
            live_elapsed_ms,
            live_first_token_wait_ms,
            cancellable_in_daemon: false,
        }
    }

    /// Compact human description of process heartbeat freshness (`"alive 1.2s ago"` vs stale).
    #[must_use]
    pub fn liveness_summary(&self) -> String {
        match self.liveness {
            ProcessLiveness::Alive => {
                format!(
                    "alive {} ago",
                    format_compact_duration_ms(self.heartbeat_age_ms)
                )
            }
            ProcessLiveness::StalePidExited => "Stale (PID exited)".to_owned(),
            ProcessLiveness::StaleHeartbeatExpired => {
                format!(
                    "Stale (no heartbeat for {})",
                    format_compact_duration_ms(self.heartbeat_age_ms)
                )
            }
        }
    }
}

/// Format milliseconds compactly (`420ms`, `1.2s`, `42.1s`, `3m 18s`).
#[must_use]
pub fn format_compact_duration_ms(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "sub-minute durations fit cleanly in f64 seconds"
        )]
        let seconds = ms as f64 / 1000.0;
        format!("{seconds:.1}s")
    } else {
        let total_s = ms / 1000;
        let hours = total_s / 3600;
        let minutes = (total_s % 3600) / 60;
        let seconds = total_s % 60;
        if hours > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{minutes}m {seconds}s")
        }
    }
}

/// Format byte counts compactly (`512 B`, `14.2 KB`, `1.45 MB`).
#[must_use]
pub fn format_compact_bytes(bytes: u64) -> String {
    #[expect(
        clippy::cast_precision_loss,
        reason = "human byte display uses approximate decimal units"
    )]
    if bytes >= 1_048_576 {
        format!("{:.2} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1_024 {
        format!("{:.1} KB", bytes as f64 / 1_024.0)
    } else {
        format!("{bytes} B")
    }
}

/// Format token counts compactly (`850`, `42.1k`, `1.25M`).
#[must_use]
pub fn format_compact_tokens(tokens: u64) -> String {
    #[expect(
        clippy::cast_precision_loss,
        reason = "human token display uses approximate k/M units"
    )]
    if tokens >= 1_000_000 {
        format!("{:.2}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivitySource;

    #[test]
    fn distinguishes_alive_stale_pid_and_expired_heartbeat() {
        let mut record = RequestActivityRecord::new_active(
            "req-1".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            None,
            "demo · inspect",
            10_000,
        );
        record.phase = RequestPhase::WaitingForFirstToken;
        record.first_token_wait_started_unix_ms = Some(11_000);
        record.first_token_timeout_ms = Some(180_000);
        record.last_heartbeat_unix_ms = 50_800;
        record.elapsed_ms = 40_800;

        let alive = ObservedActiveRequest::observe(record.clone(), 52_000, |_, _| true);
        assert_eq!(alive.liveness, ProcessLiveness::Alive);
        assert_eq!(alive.heartbeat_age_ms, 1_200);
        assert_eq!(alive.live_elapsed_ms, 42_000);
        assert_eq!(alive.live_first_token_wait_ms, Some(41_000));
        assert_eq!(alive.liveness_summary(), "alive 1.2s ago");

        let dead = ObservedActiveRequest::observe(record.clone(), 90_000, |_, _| false);
        assert_eq!(dead.liveness, ProcessLiveness::StalePidExited);
        assert_eq!(dead.live_elapsed_ms, 40_800);
        assert_eq!(dead.liveness_summary(), "Stale (PID exited)");

        let hung = ObservedActiveRequest::observe(record, 75_000, |_, _| true);
        assert_eq!(hung.liveness, ProcessLiveness::StaleHeartbeatExpired);
        assert!(hung.liveness_summary().contains("Stale"));
    }
}
