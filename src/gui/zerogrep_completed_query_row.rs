use crate::activity::RequestActivityRecord;
use crate::activity::format_compact_duration_ms;
use chrono::DateTime;
use chrono::Utc;
use facet::Facet;

/// Flattened, Facet-reflected table row for recent completed, timed-out, cancelled, or failed
/// ZeroGrep requests across MCP, CLI, CTMP, and daemon processes.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct ZeroGrepCompletedQueryRow {
    pub request_id: String,
    pub status: String,
    pub tool_name: String,
    pub source: String,
    pub session_id: Option<String>,
    pub route: Option<String>,
    pub model: Option<String>,
    pub duration_ms: u64,
    pub duration: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub cached_pct: Option<String>,
    pub compression: Option<String>,
    pub cost_usd: Option<String>,
    pub repo_tokens_read: Option<usize>,
    pub cached_tokens: Option<usize>,
    pub compressed_output_tokens: Option<usize>,
    pub completion_tokens: Option<usize>,
    pub pid: u32,
    pub target_summary: String,
    pub error_reason: Option<String>,
}

impl ZeroGrepCompletedQueryRow {
    /// Convert a finalized [`RequestActivityRecord`] into a flat table row for `ReflectedTable`.
    #[must_use]
    pub fn from_record(record: &RequestActivityRecord) -> Self {
        let finished_ms = record.recency_unix_ms();
        Self {
            request_id: record.request_id.clone(),
            status: record.phase.badge().to_owned(),
            tool_name: record.tool_name.clone(),
            source: record.source.label().to_owned(),
            session_id: record.session_id.as_ref().map(|id| id.as_str().to_owned()),
            route: record.route.clone(),
            model: record.model.clone(),
            duration_ms: record.elapsed_ms,
            duration: format_compact_duration_ms(record.elapsed_ms),
            started_at: unix_ms_to_utc(record.started_at_unix_ms),
            finished_at: unix_ms_to_utc(finished_ms),
            cached_pct: record.cached_pct.map(|pct| format!("{pct:.1}%")),
            compression: record.compression_ratio.map(|ratio| format!("{ratio:.1}×")),
            cost_usd: record
                .cost_usd
                .filter(|cost| *cost > 0.0)
                .map(|cost| format!("${cost:.4}")),
            repo_tokens_read: record.repo_tokens_read,
            cached_tokens: record.cached_tokens,
            compressed_output_tokens: record.compressed_output_tokens,
            completion_tokens: record.completion_tokens,
            pid: record.pid,
            target_summary: record.target_summary.clone(),
            error_reason: record.error_reason.clone(),
        }
    }
}

fn unix_ms_to_utc(unix_ms: u64) -> DateTime<Utc> {
    i64::try_from(unix_ms)
        .ok()
        .and_then(DateTime::from_timestamp_millis)
        .unwrap_or(DateTime::UNIX_EPOCH)
}
