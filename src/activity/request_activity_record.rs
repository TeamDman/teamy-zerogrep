use super::ActivitySource;
use super::RequestPhase;
use crate::domain::SessionId;
use facet::Facet;

/// Schema version for on-disk request telemetry JSON records.
pub const ACTIVITY_RECORD_SCHEMA_VERSION: u32 = 1;

/// Facet-serialized out-of-band telemetry record for one in-flight or completed ZeroGrep request.
///
/// Persisted atomically under `<activity_home>/active/<request_id>.json` while running and moved
/// to `<activity_home>/recent/<request_id>.json` once terminal. Never stores prompt text,
/// reasoning text, or credentials.
#[derive(Debug, Clone, PartialEq, Facet)]
pub struct RequestActivityRecord {
    pub schema_version: u32,
    pub request_id: String,
    pub daemon_query_id: Option<u64>,
    pub pid: u32,
    pub source: ActivitySource,
    pub tool_name: String,
    pub session_id: Option<SessionId>,
    pub target_summary: String,
    pub route: Option<String>,
    pub model: Option<String>,
    pub endpoint: Option<String>,
    pub phase: RequestPhase,
    pub phase_detail: Option<String>,
    pub attempt: usize,
    pub started_at_unix_ms: u64,
    pub last_heartbeat_unix_ms: u64,
    pub last_sse_activity_unix_ms: Option<u64>,
    pub finished_at_unix_ms: Option<u64>,
    pub elapsed_ms: u64,
    pub first_token_wait_started_unix_ms: Option<u64>,
    pub first_token_wait_elapsed_ms: Option<u64>,
    pub first_token_timeout_ms: Option<u64>,
    pub ttft_ms: Option<u64>,
    pub stall_deadline_ms: Option<u64>,
    pub stall_remaining_ms: Option<u64>,
    pub est_input_tokens: usize,
    pub chunks_received: u64,
    pub bytes_received: u64,
    pub reasoning_chars: usize,
    pub content_chars: usize,
    pub tokens_per_sec: Option<f64>,
    pub repo_tokens_read: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub cached_pct: Option<f64>,
    pub completion_tokens: Option<usize>,
    pub compressed_output_tokens: Option<usize>,
    pub compression_ratio: Option<f64>,
    pub cost_usd: Option<f64>,
    pub error_reason: Option<String>,
    pub cancelling: bool,
}

impl RequestActivityRecord {
    /// Construct a fresh active telemetry record in [`RequestPhase::PreparingSnapshot`].
    #[must_use]
    pub fn new_active(
        request_id: String,
        source: ActivitySource,
        tool_name: impl Into<String>,
        session_id: Option<SessionId>,
        target_summary: impl Into<String>,
        started_at_unix_ms: u64,
    ) -> Self {
        Self {
            schema_version: ACTIVITY_RECORD_SCHEMA_VERSION,
            request_id,
            daemon_query_id: None,
            pid: std::process::id(),
            source,
            tool_name: tool_name.into(),
            session_id,
            target_summary: target_summary.into(),
            route: None,
            model: None,
            endpoint: None,
            phase: RequestPhase::PreparingSnapshot,
            phase_detail: None,
            attempt: 1,
            started_at_unix_ms,
            last_heartbeat_unix_ms: started_at_unix_ms,
            last_sse_activity_unix_ms: None,
            finished_at_unix_ms: None,
            elapsed_ms: 0,
            first_token_wait_started_unix_ms: None,
            first_token_wait_elapsed_ms: None,
            first_token_timeout_ms: None,
            ttft_ms: None,
            stall_deadline_ms: None,
            stall_remaining_ms: None,
            est_input_tokens: 0,
            chunks_received: 0,
            bytes_received: 0,
            reasoning_chars: 0,
            content_chars: 0,
            tokens_per_sec: None,
            repo_tokens_read: None,
            cached_tokens: None,
            cached_pct: None,
            completion_tokens: None,
            compressed_output_tokens: None,
            compression_ratio: None,
            cost_usd: None,
            error_reason: None,
            cancelling: false,
        }
    }

    /// Recompute derived cache-hit percentage and compression ratio from token counters.
    #[expect(
        clippy::cast_precision_loss,
        reason = "display percentages and compression ratios only need f64 precision"
    )]
    pub fn recompute_ratios(&mut self) {
        if let Some(read) = self.repo_tokens_read
            && read > 0
        {
            if let Some(cached) = self.cached_tokens {
                self.cached_pct = Some((100.0 * cached.min(read) as f64) / read as f64);
            }
            if let Some(out) = self.compressed_output_tokens
                && out > 0
            {
                self.compression_ratio = Some(read as f64 / out as f64);
            }
        }
    }

    /// Sort key used to order recent records newest-first.
    #[must_use]
    pub fn recency_unix_ms(&self) -> u64 {
        self.finished_at_unix_ms
            .unwrap_or(self.last_heartbeat_unix_ms.max(self.started_at_unix_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recomputes_cache_hit_and_compression_ratios_and_roundtrips_facet_json() -> eyre::Result<()> {
        let mut record = RequestActivityRecord::new_active(
            "req-42".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            Some(SessionId::new("demo-session")?),
            "demo-session · trace routing",
            1_700_000_000_000,
        );
        record.phase = RequestPhase::Completed;
        record.finished_at_unix_ms = Some(1_700_000_012_400);
        record.elapsed_ms = 12_400;
        record.repo_tokens_read = Some(200_000);
        record.cached_tokens = Some(180_000);
        record.compressed_output_tokens = Some(2_000);
        record.cost_usd = Some(0.0042);
        record.recompute_ratios();

        assert!((record.cached_pct.unwrap() - 90.0).abs() < 1e-6);
        assert!((record.compression_ratio.unwrap() - 100.0).abs() < 1e-6);

        let encoded = facet_json::to_string_pretty(&record)?;
        let decoded: RequestActivityRecord = facet_json::from_str(&encoded)?;
        assert_eq!(decoded, record);
        Ok(())
    }
}
