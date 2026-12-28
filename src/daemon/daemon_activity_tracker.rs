use super::DaemonActiveQuery;
use super::DaemonCompletedQuery;
use crate::activity::RequestActivityRecord;
use crate::activity::RequestPhase;
use crate::credentials::AuthSessionStore;
use crate::domain::SessionId;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqProgressSink;
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Instant;
use teamy_cancellation::CancellationToken;

const MAX_RECENT_QUERIES: usize = 64;

struct ActiveQueryRecord {
    id: u64,
    request_id: Option<String>,
    operation: String,
    session_id: Option<SessionId>,
    target_summary: String,
    route: Option<String>,
    endpoint: Option<String>,
    model: Option<String>,
    phase: String,
    phase_detail: Option<String>,
    started_at_unix_ms: u64,
    started_at: Instant,
    last_progress_unix_ms: u64,
    last_sse_activity_unix_ms: Option<u64>,
    est_input_tokens: usize,
    chunks_received: u64,
    bytes_received: u64,
    reasoning_chars: usize,
    content_chars: usize,
    ttft_ms: Option<u64>,
    stall_deadline_s: Option<f64>,
    stall_deadline_at: Option<Instant>,
    attempt: usize,
    prompt_tokens: Option<usize>,
    cached_tokens: Option<usize>,
    completion_tokens: Option<usize>,
    cancel_token: CancellationToken,
}

impl ActiveQueryRecord {
    fn snapshot(&self, now: Instant) -> DaemonActiveQuery {
        let elapsed_ms = u64::try_from(now.saturating_duration_since(self.started_at).as_millis())
            .unwrap_or(u64::MAX);
        let stall_remaining_ms = self.stall_deadline_at.map(|deadline| {
            u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX)
        });
        DaemonActiveQuery {
            id: self.id,
            request_id: self.request_id.clone(),
            operation: self.operation.clone(),
            session_id: self.session_id.clone(),
            target_summary: self.target_summary.clone(),
            route: self.route.clone(),
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            phase: self.phase.clone(),
            phase_detail: self.phase_detail.clone(),
            started_at_unix_ms: self.started_at_unix_ms,
            elapsed_ms,
            last_progress_unix_ms: self.last_progress_unix_ms,
            last_sse_activity_unix_ms: self.last_sse_activity_unix_ms,
            est_input_tokens: self.est_input_tokens,
            chunks_received: self.chunks_received,
            bytes_received: self.bytes_received,
            reasoning_chars: self.reasoning_chars,
            content_chars: self.content_chars,
            ttft_ms: self.ttft_ms,
            stall_deadline_s: self.stall_deadline_s,
            stall_remaining_ms,
            attempt: self.attempt,
            cancelling: self.cancel_token.is_cancelled(),
        }
    }
}

#[derive(Default)]
struct TrackerInner {
    active: BTreeMap<u64, ActiveQueryRecord>,
    recent: VecDeque<DaemonCompletedQuery>,
}

/// Thread-safe in-process registry of active and recent daemon queries with live progress updates
/// and per-query cancellation triggers.
pub struct DaemonActivityTracker {
    next_id: AtomicU64,
    revision: AtomicU64,
    inner: Mutex<TrackerInner>,
    on_change: RwLock<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Default for DaemonActivityTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for DaemonActivityTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("DaemonActivityTracker")
            .field("revision", &self.revision.load(Ordering::Relaxed))
            .field("active_count", &inner.active.len())
            .field("recent_count", &inner.recent.len())
            .finish_non_exhaustive()
    }
}

impl DaemonActivityTracker {
    #[must_use]
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            revision: AtomicU64::new(1),
            inner: Mutex::new(TrackerInner::default()),
            on_change: RwLock::new(None),
        }
    }

    /// Monotonic revision bumped on every query lifecycle or streaming progress change.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    /// Register or clear a lightweight repaint callback notified whenever activity changes.
    pub fn set_on_change(&self, callback: Option<Arc<dyn Fn() + Send + Sync>>) {
        *self
            .on_change
            .write()
            .unwrap_or_else(PoisonError::into_inner) = callback;
    }

    fn notify_change(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
        let callback = self
            .on_change
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(callback) = callback {
            callback();
        }
    }

    /// Register a newly started query and return its unique activity ID.
    #[must_use]
    pub fn begin(
        &self,
        operation: impl Into<String>,
        session_id: Option<SessionId>,
        target_summary: impl Into<String>,
        cancel_token: CancellationToken,
    ) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let now_ms = AuthSessionStore::now_unix_ms();
        let record = ActiveQueryRecord {
            id,
            request_id: None,
            operation: operation.into(),
            session_id,
            target_summary: target_summary.into(),
            route: None,
            endpoint: None,
            model: None,
            phase: "preparing-snapshot".to_owned(),
            phase_detail: None,
            started_at_unix_ms: now_ms,
            started_at: Instant::now(),
            last_progress_unix_ms: now_ms,
            last_sse_activity_unix_ms: None,
            est_input_tokens: 0,
            chunks_received: 0,
            bytes_received: 0,
            reasoning_chars: 0,
            content_chars: 0,
            ttft_ms: None,
            stall_deadline_s: None,
            stall_deadline_at: None,
            attempt: 1,
            prompt_tokens: None,
            cached_tokens: None,
            completion_tokens: None,
            cancel_token,
        };
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .active
            .insert(id, record);
        self.notify_change();
        id
    }

    /// Associate a cross-process telemetry `request_id` with active query `id`.
    pub fn set_request_id(&self, id: u64, request_id: String) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(record) = inner.active.get_mut(&id) {
            record.request_id = Some(request_id);
        }
    }

    /// Update the heartbeat timestamp for active query `id` without changing its phase.
    pub fn touch_heartbeat(&self, id: u64, now_ms: u64) {
        let updated = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(record) = inner.active.get_mut(&id) {
                record.last_progress_unix_ms = now_ms;
                true
            } else {
                false
            }
        };
        if updated {
            self.notify_change();
        }
    }

    /// Build a `SubqProgressSink` updating active query `id` from streaming SubQ events.
    #[must_use]
    pub fn progress_sink(self: &Arc<Self>, id: u64) -> SubqProgressSink {
        let tracker = Arc::clone(self);
        Arc::new(move |event: SubqProgressEvent| {
            tracker.apply_progress(id, event);
        })
    }

    /// Update streaming/phase metadata for active query `id`.
    pub fn apply_progress(&self, id: u64, event: SubqProgressEvent) {
        let now_ms = AuthSessionStore::now_unix_ms();
        let updated = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(record) = inner.active.get_mut(&id) {
                record.phase = event.phase;
                if event.phase_detail.is_some() {
                    record.phase_detail = event.phase_detail;
                }
                if event.route.is_some() {
                    record.route = event.route;
                }
                if event.model.is_some() {
                    record.model = event.model;
                }
                if event.endpoint.is_some() {
                    record.endpoint = event.endpoint;
                }
                if event.attempt > 0 {
                    record.attempt = event.attempt;
                }
                if event.est_input_tokens > 0 {
                    record.est_input_tokens = event.est_input_tokens;
                }
                record.chunks_received = record.chunks_received.saturating_add(event.chunks_delta);
                record.bytes_received = record.bytes_received.saturating_add(event.bytes_delta);
                if event.sse_activity || event.chunks_delta > 0 || event.bytes_delta > 0 {
                    record.last_sse_activity_unix_ms = Some(now_ms);
                }
                if event.reasoning_chars > 0 || record.phase == "streaming" {
                    record.reasoning_chars = event.reasoning_chars;
                }
                if event.content_chars > 0 || record.phase == "streaming" {
                    record.content_chars = event.content_chars;
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "clamped nonnegative TTFT seconds converted to whole milliseconds"
                )]
                if let Some(ttft_s) = event.ttft_s {
                    record.ttft_ms = Some((ttft_s.max(0.0) * 1000.0).round() as u64);
                }
                record.stall_deadline_s = event.deadline_s;
                record.stall_deadline_at = event.deadline_at;
                if event.prompt_tokens.is_some() {
                    record.prompt_tokens = event.prompt_tokens;
                }
                if event.cached_tokens.is_some() {
                    record.cached_tokens = event.cached_tokens;
                }
                if event.completion_tokens.is_some() {
                    record.completion_tokens = event.completion_tokens;
                }
                record.last_progress_unix_ms = now_ms;
                true
            } else {
                false
            }
        };
        if updated {
            self.notify_change();
        }
    }

    /// Move query `id` from active to recent history using a finalized [`RequestActivityRecord`].
    pub fn finish_with_record(&self, id: u64, record: &RequestActivityRecord) {
        let recorded = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(active) = inner.active.remove(&id) else {
                return;
            };
            let entry = DaemonCompletedQuery {
                id: active.id,
                request_id: Some(record.request_id.clone()),
                operation: active.operation,
                session_id: active.session_id,
                target_summary: active.target_summary,
                route: record.route.clone().or(active.route),
                model: record.model.clone().or(active.model),
                started_at_unix_ms: active.started_at_unix_ms,
                finished_at_unix_ms: record
                    .finished_at_unix_ms
                    .unwrap_or_else(AuthSessionStore::now_unix_ms),
                duration_ms: record.elapsed_ms,
                succeeded: record.phase == RequestPhase::Completed,
                timed_out: record.phase == RequestPhase::TimedOut,
                cancelled: record.phase == RequestPhase::Cancelled,
                prompt_tokens: record.repo_tokens_read.or(active.prompt_tokens),
                cached_tokens: record.cached_tokens.or(active.cached_tokens),
                completion_tokens: record.completion_tokens.or(active.completion_tokens),
                compressed_output_tokens: record.compressed_output_tokens,
                cost_usd: record.cost_usd,
                diagnostic: record.error_reason.clone(),
            };
            inner.recent.push_front(entry);
            while inner.recent.len() > MAX_RECENT_QUERIES {
                inner.recent.pop_back();
            }
            true
        };
        if recorded {
            self.notify_change();
        }
    }

    /// Move query `id` from active to recent history with outcome and optional diagnostic text.
    pub fn finish(&self, id: u64, succeeded: bool, cancelled: bool, diagnostic: Option<String>) {
        let finished_ms = AuthSessionStore::now_unix_ms();
        let now = Instant::now();
        let recorded = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(active) = inner.active.remove(&id) else {
                return;
            };
            let duration_ms =
                u64::try_from(now.saturating_duration_since(active.started_at).as_millis())
                    .unwrap_or(u64::MAX);
            let entry = DaemonCompletedQuery {
                id: active.id,
                request_id: active.request_id,
                operation: active.operation,
                session_id: active.session_id,
                target_summary: active.target_summary,
                route: active.route,
                model: active.model,
                started_at_unix_ms: active.started_at_unix_ms,
                finished_at_unix_ms: finished_ms,
                duration_ms,
                succeeded,
                timed_out: false,
                cancelled,
                prompt_tokens: active.prompt_tokens,
                cached_tokens: active.cached_tokens,
                completion_tokens: active.completion_tokens,
                compressed_output_tokens: None,
                cost_usd: None,
                diagnostic,
            };
            inner.recent.push_front(entry);
            while inner.recent.len() > MAX_RECENT_QUERIES {
                inner.recent.pop_back();
            }
            true
        };
        if recorded {
            self.notify_change();
        }
    }

    /// Request cooperative cancellation for active query `id`. Returns `true` if found.
    pub fn cancel(&self, id: u64, reason: impl Into<String>) -> bool {
        let cancelled = {
            let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(record) = inner.active.get(&id) {
                record.cancel_token.request_cancel(reason.into());
                true
            } else {
                false
            }
        };
        if cancelled {
            self.notify_change();
        }
        cancelled
    }

    /// Return point-in-time snapshots of all active and recent queries.
    #[must_use]
    pub fn snapshot(&self) -> (Vec<DaemonActiveQuery>, Vec<DaemonCompletedQuery>) {
        let now = Instant::now();
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let active = inner
            .active
            .values()
            .map(|record| record.snapshot(now))
            .collect();
        let recent = inner.recent.iter().cloned().collect();
        (active, recent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tracker_records_progress_cancellation_and_recent_diagnostics() {
        let tracker = Arc::new(DaemonActivityTracker::new());
        let token = CancellationToken::new();
        let id = tracker.begin(
            "brief",
            Some(SessionId::new("demo-session").unwrap()),
            "session=demo-session",
            token.clone(),
        );

        let sink = tracker.progress_sink(id);
        sink(SubqProgressEvent {
            phase: "streaming".to_owned(),
            route: Some("savant_ram".to_owned()),
            phase_detail: Some("receiving streamed tokens".to_owned()),
            model: Some("subq/savant-1.5".to_owned()),
            endpoint: Some("https://api.subq.ai/v1/chat/completions".to_owned()),
            tag: Some("brief".to_owned()),
            attempt: 1,
            received_headers: true,
            sse_activity: true,
            est_input_tokens: 120_000,
            chunks_delta: 4,
            bytes_delta: 1024,
            reasoning_chars: 420,
            content_chars: 180,
            ttft_s: Some(1.25),
            deadline_s: Some(110.0),
            deadline_at: Some(Instant::now() + Duration::from_secs(90)),
            prompt_tokens: Some(119_500),
            cached_tokens: Some(115_000),
            completion_tokens: Some(600),
        });

        let (active, recent) = tracker.snapshot();
        assert_eq!(active.len(), 1);
        assert_eq!(recent.len(), 0);
        assert_eq!(active[0].phase, "streaming");
        assert_eq!(active[0].chunks_received, 4);
        assert_eq!(active[0].bytes_received, 1024);
        assert_eq!(active[0].reasoning_chars, 420);
        assert_eq!(active[0].content_chars, 180);
        assert_eq!(active[0].ttft_ms, Some(1250));
        assert!(active[0].stall_remaining_ms.is_some());
        assert!(!active[0].cancelling);

        assert!(tracker.cancel(id, "cancelled from test UI"));
        assert!(token.is_cancelled());
        let (active, _) = tracker.snapshot();
        assert!(active[0].cancelling);

        tracker.finish(id, false, true, Some("cancelled from test UI".to_owned()));
        let (active, recent) = tracker.snapshot();
        assert_eq!(active.len(), 0);
        assert_eq!(recent.len(), 1);
        assert!(recent[0].cancelled);
        assert!(!recent[0].succeeded);
        assert_eq!(recent[0].prompt_tokens, Some(119_500));
        assert_eq!(
            recent[0].diagnostic.as_deref(),
            Some("cancelled from test UI")
        );
    }
}
