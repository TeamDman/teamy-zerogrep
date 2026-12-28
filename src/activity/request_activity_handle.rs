use super::ActivityStore;
use super::RequestActivityRecord;
use super::RequestActivityStart;
use super::RequestCompletionSummary;
use super::RequestPhase;
use crate::credentials::AuthSessionStore;
use crate::daemon::DaemonActivityTracker;
use crate::daemon::DaemonError;
use crate::daemon::DaemonErrorKind;
use crate::packer::redact_secrets;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqProgressSink;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationError;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// Default periodic heartbeat interval while a request is in flight.
pub const ACTIVITY_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);

/// Minimum spacing between disk flushes for high-frequency streaming progress updates.
const MIN_STREAMING_DISK_FLUSH: Duration = Duration::from_millis(400);

struct LiveRequestState {
    record: RequestActivityRecord,
    started_at: Instant,
    first_token_wait_started: Option<Instant>,
    streaming_started: Option<Instant>,
    stall_deadline_at: Option<Instant>,
    last_disk_flush: Instant,
    finished: bool,
}

impl LiveRequestState {
    fn refresh_timers(&mut self, now: Instant, now_ms: u64) {
        self.record.last_heartbeat_unix_ms = now_ms;
        self.record.elapsed_ms =
            u64::try_from(now.saturating_duration_since(self.started_at).as_millis())
                .unwrap_or(u64::MAX);
        if let Some(wait_started) = self.first_token_wait_started
            && self.record.ttft_ms.is_none()
        {
            self.record.first_token_wait_elapsed_ms = Some(
                u64::try_from(now.saturating_duration_since(wait_started).as_millis())
                    .unwrap_or(u64::MAX),
            );
        }
        self.record.stall_remaining_ms = self.stall_deadline_at.map(|deadline| {
            u64::try_from(deadline.saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX)
        });
        if let Some(stream_started) = self.streaming_started {
            let stream_s = now.saturating_duration_since(stream_started).as_secs_f64();
            let total_chars = self
                .record
                .reasoning_chars
                .saturating_add(self.record.content_chars);
            #[expect(
                clippy::cast_precision_loss,
                reason = "approximate streaming tokens/sec display metric"
            )]
            if stream_s >= 0.1 && total_chars > 0 {
                self.record.tokens_per_sec = Some((total_chars as f64 / 4.0) / stream_s);
            }
        }
    }

    fn apply_progress(&mut self, event: &SubqProgressEvent, now: Instant, now_ms: u64) -> bool {
        if self.finished {
            return false;
        }
        let previous_phase = self.record.phase;
        let next_phase = RequestPhase::from_subq_phase(&event.phase);
        self.record.phase = next_phase;
        if event.phase_detail.is_some() {
            self.record.phase_detail.clone_from(&event.phase_detail);
        }
        if event.route.is_some() {
            self.record.route.clone_from(&event.route);
        }
        if event.model.is_some() {
            self.record.model.clone_from(&event.model);
        }
        if event.endpoint.is_some() {
            self.record.endpoint.clone_from(&event.endpoint);
        }
        if event.attempt > 0 {
            self.record.attempt = event.attempt;
        }
        if event.est_input_tokens > 0 {
            self.record.est_input_tokens = event.est_input_tokens;
        }
        self.record.chunks_received = self
            .record
            .chunks_received
            .saturating_add(event.chunks_delta);
        self.record.bytes_received = self.record.bytes_received.saturating_add(event.bytes_delta);
        if event.sse_activity || event.chunks_delta > 0 || event.bytes_delta > 0 {
            self.record.last_sse_activity_unix_ms = Some(now_ms);
        }
        if event.reasoning_chars > 0 || next_phase == RequestPhase::Streaming {
            self.record.reasoning_chars = event.reasoning_chars;
        }
        if event.content_chars > 0 || next_phase == RequestPhase::Streaming {
            self.record.content_chars = event.content_chars;
        }
        self.apply_timing_and_tokens(event, next_phase, now, now_ms);

        let phase_changed = next_phase != previous_phase;
        let should_flush = phase_changed
            || now.saturating_duration_since(self.last_disk_flush) >= MIN_STREAMING_DISK_FLUSH;
        if should_flush {
            self.last_disk_flush = now;
        }
        should_flush
    }

    fn apply_timing_and_tokens(
        &mut self,
        event: &SubqProgressEvent,
        next_phase: RequestPhase,
        now: Instant,
        now_ms: u64,
    ) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped nonnegative duration seconds converted to whole milliseconds"
        )]
        if let Some(deadline_s) = event.deadline_s
            && deadline_s > 0.0
        {
            let deadline_ms = (deadline_s.max(0.0) * 1000.0).round() as u64;
            self.record.stall_deadline_ms = Some(deadline_ms);
            if self.record.ttft_ms.is_none() {
                self.record.first_token_timeout_ms = Some(deadline_ms);
            }
        }
        self.stall_deadline_at = event.deadline_at;

        if matches!(
            next_phase,
            RequestPhase::SendingRequest | RequestPhase::WaitingForFirstToken
        ) && self.first_token_wait_started.is_none()
            && self.record.ttft_ms.is_none()
        {
            self.first_token_wait_started = Some(now);
            self.record.first_token_wait_started_unix_ms = Some(now_ms);
        }

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped nonnegative TTFT seconds converted to whole milliseconds"
        )]
        if let Some(ttft_s) = event.ttft_s {
            let ttft_ms = (ttft_s.max(0.0) * 1000.0).round() as u64;
            self.record.ttft_ms = Some(ttft_ms);
            if self.streaming_started.is_none() {
                self.streaming_started = Some(now);
            }
            if let Some(wait_started) = self.first_token_wait_started {
                self.record.first_token_wait_elapsed_ms = Some(
                    u64::try_from(now.saturating_duration_since(wait_started).as_millis())
                        .unwrap_or(ttft_ms),
                );
            }
        } else if next_phase == RequestPhase::Streaming && self.streaming_started.is_none() {
            self.streaming_started = Some(now);
        }

        if let Some(prompt) = event.prompt_tokens {
            self.record.repo_tokens_read = Some(prompt);
        }
        if let Some(cached) = event.cached_tokens {
            self.record.cached_tokens = Some(cached);
        }
        if let Some(completion) = event.completion_tokens {
            self.record.completion_tokens = Some(completion);
        }
        self.record.recompute_ratios();
        self.refresh_timers(now, now_ms);
    }
}

/// Optional link to an in-process [`DaemonActivityTracker`] row for daemon-owned requests.
#[derive(Clone)]
pub struct DaemonActivityLink {
    pub tracker: Arc<DaemonActivityTracker>,
    pub query_id: u64,
}

impl fmt::Debug for DaemonActivityLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonActivityLink")
            .field("query_id", &self.query_id)
            .finish_non_exhaustive()
    }
}

/// Live telemetry guard owning one in-flight request's active file, periodic heartbeat task, and
/// terminal persistence into recent history.
pub struct RequestActivityHandle {
    request_id: String,
    store: Arc<ActivityStore>,
    state: Arc<Mutex<LiveRequestState>>,
    daemon_link: Option<DaemonActivityLink>,
    heartbeat: Option<JoinHandle<()>>,
}

impl fmt::Debug for RequestActivityHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestActivityHandle")
            .field("request_id", &self.request_id)
            .field("daemon_link", &self.daemon_link)
            .finish_non_exhaustive()
    }
}

impl RequestActivityHandle {
    /// Start tracking a new request with the default 2-second heartbeat cadence.
    #[must_use]
    pub fn start(
        store: Arc<ActivityStore>,
        init: RequestActivityStart,
        daemon_link: Option<DaemonActivityLink>,
    ) -> Self {
        Self::start_with_heartbeat(store, init, daemon_link, ACTIVITY_HEARTBEAT_INTERVAL)
    }

    /// Start tracking a new request with an explicit heartbeat cadence (useful in tests).
    #[must_use]
    pub fn start_with_heartbeat(
        store: Arc<ActivityStore>,
        init: RequestActivityStart,
        daemon_link: Option<DaemonActivityLink>,
        heartbeat_interval: Duration,
    ) -> Self {
        let request_id = Uuid::new_v4().to_string();
        let now = Instant::now();
        let now_ms = AuthSessionStore::now_unix_ms();
        let mut record = RequestActivityRecord::new_active(
            request_id.clone(),
            init.source,
            init.tool_name,
            init.session_id,
            init.target_summary,
            now_ms,
        );
        record.route = init.initial_route;
        record.daemon_query_id = daemon_link.as_ref().map(|link| link.query_id);
        store.write_active(&record);

        let state = Arc::new(Mutex::new(LiveRequestState {
            record,
            started_at: now,
            first_token_wait_started: None,
            streaming_started: None,
            stall_deadline_at: None,
            last_disk_flush: now,
            finished: false,
        }));

        let heartbeat = spawn_heartbeat(
            Arc::clone(&store),
            Arc::clone(&state),
            daemon_link.clone(),
            heartbeat_interval,
        );

        Self {
            request_id,
            store,
            state,
            daemon_link,
            heartbeat,
        }
    }

    /// Stable request identifier matching `<activity_home>/active/<request_id>.json`.
    #[must_use]
    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    /// Build a [`SubqProgressSink`] updating this handle's live record and optional daemon row.
    #[must_use]
    pub fn progress_sink(&self) -> SubqProgressSink {
        let store = Arc::clone(&self.store);
        let state = Arc::clone(&self.state);
        let daemon_link = self.daemon_link.clone();
        Arc::new(move |event: SubqProgressEvent| {
            let now = Instant::now();
            let now_ms = AuthSessionStore::now_unix_ms();
            let flush_snapshot = {
                let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                guard
                    .apply_progress(&event, now, now_ms)
                    .then(|| guard.record.clone())
            };
            if let Some(link) = &daemon_link {
                link.tracker.apply_progress(link.query_id, event);
            }
            if let Some(snapshot) = flush_snapshot {
                store.write_active(&snapshot);
            }
        })
    }

    /// Record successful completion and move the record into bounded recent history.
    pub fn finish_ok(mut self, summary: RequestCompletionSummary) {
        self.stop_heartbeat();
        let now = Instant::now();
        let now_ms = AuthSessionStore::now_unix_ms();
        let finished_record = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.finished {
                return;
            }
            guard.finished = true;
            guard.refresh_timers(now, now_ms);
            guard.record.phase = RequestPhase::Completed;
            guard.record.phase_detail = None;
            guard.record.finished_at_unix_ms = Some(now_ms);
            guard.record.stall_remaining_ms = None;
            if summary.route.is_some() {
                guard.record.route = summary.route;
            }
            if summary.repo_tokens_read.is_some() {
                guard.record.repo_tokens_read = summary.repo_tokens_read;
            }
            if summary.cached_tokens.is_some() {
                guard.record.cached_tokens = summary.cached_tokens;
            }
            if summary.completion_tokens.is_some() {
                guard.record.completion_tokens = summary.completion_tokens;
            }
            if summary.compressed_output_tokens.is_some() {
                guard.record.compressed_output_tokens = summary.compressed_output_tokens;
            }
            if summary.cost_usd.is_some() {
                guard.record.cost_usd = summary.cost_usd;
            }
            guard.record.recompute_ratios();
            guard.record.clone()
        };
        if let Some(link) = &self.daemon_link {
            link.tracker
                .finish_with_record(link.query_id, &finished_record);
        }
        self.store.finish_record(&finished_record);
    }

    /// Record a terminal timeout, cancellation, or error and move the record into recent history.
    pub fn finish_err(mut self, error: &eyre::Report, cancelled_hint: bool) {
        let phase = classify_error_phase(error, cancelled_hint);
        let reason = sanitize_error_reason(&error.to_string());
        self.finish_terminal(phase, Some(reason));
    }

    /// Record an explicit terminal phase and diagnostic message (e.g. panic or cancellation).
    pub fn finish_terminal(&mut self, phase: RequestPhase, reason: Option<String>) {
        self.stop_heartbeat();
        let now = Instant::now();
        let now_ms = AuthSessionStore::now_unix_ms();
        let finished_record = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.finished {
                return;
            }
            guard.finished = true;
            guard.refresh_timers(now, now_ms);
            guard.record.phase = phase;
            guard.record.phase_detail = None;
            guard.record.finished_at_unix_ms = Some(now_ms);
            guard.record.stall_remaining_ms = None;
            guard.record.error_reason = reason.map(|text| sanitize_error_reason(&text));
            guard.record.recompute_ratios();
            guard.record.clone()
        };
        if let Some(link) = &self.daemon_link {
            link.tracker
                .finish_with_record(link.query_id, &finished_record);
        }
        self.store.finish_record(&finished_record);
    }

    fn stop_heartbeat(&mut self) {
        if let Some(handle) = self.heartbeat.take() {
            handle.abort();
        }
    }
}

impl Drop for RequestActivityHandle {
    fn drop(&mut self) {
        self.stop_heartbeat();
        let needs_finish = {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            !guard.finished
        };
        if needs_finish {
            self.finish_terminal(
                RequestPhase::Cancelled,
                Some("request interrupted before completion".to_owned()),
            );
        }
    }
}

fn spawn_heartbeat(
    store: Arc<ActivityStore>,
    state: Arc<Mutex<LiveRequestState>>,
    daemon_link: Option<DaemonActivityLink>,
    interval: Duration,
) -> Option<JoinHandle<()>> {
    let handle = Handle::try_current().ok()?;
    Some(handle.spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate zero-delay tick so the first heartbeat waits one full interval.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let now = Instant::now();
            let now_ms = AuthSessionStore::now_unix_ms();
            let snapshot = {
                let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
                if guard.finished {
                    break;
                }
                guard.refresh_timers(now, now_ms);
                guard.last_disk_flush = now;
                guard.record.clone()
            };
            if let Some(link) = &daemon_link {
                link.tracker.touch_heartbeat(link.query_id, now_ms);
            }
            let writer_store = Arc::clone(&store);
            let _ = tokio::task::spawn_blocking(move || {
                writer_store.write_active(&snapshot);
            })
            .await;
        }
    }))
}

fn classify_error_phase(error: &eyre::Report, cancelled_hint: bool) -> RequestPhase {
    if cancelled_hint {
        return RequestPhase::Cancelled;
    }
    for cause in error.chain() {
        if cause.is::<CancellationError>() {
            return RequestPhase::Cancelled;
        }
        if let Some(subq) = cause.downcast_ref::<SubqError>() {
            return match subq {
                SubqError::Cancelled => RequestPhase::Cancelled,
                SubqError::Deadline { .. } => RequestPhase::TimedOut,
                SubqError::Transport(transport) if transport.is_timeout() => RequestPhase::TimedOut,
                _ => RequestPhase::Failed,
            };
        }
        if let Some(daemon) = cause.downcast_ref::<DaemonError>()
            && daemon.kind == DaemonErrorKind::Cancelled
        {
            return RequestPhase::Cancelled;
        }
    }
    let lowered = error.to_string().to_ascii_lowercase();
    if lowered.contains("cancel") {
        RequestPhase::Cancelled
    } else if lowered.contains("timed out")
        || lowered.contains("timeout")
        || lowered.contains("stalled for")
        || lowered.contains("without sending tokens within")
        || lowered.contains("did not return http headers within")
    {
        RequestPhase::TimedOut
    } else {
        RequestPhase::Failed
    }
}

fn sanitize_error_reason(raw: &str) -> String {
    let (clean, _) = redact_secrets(raw);
    let collapsed: String = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let bounded: String = chars.by_ref().take(360).collect();
    if chars.next().is_some() {
        format!("{bounded}…")
    } else {
        bounded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::ActivitySource;
    use crate::domain::SessionId;
    use crate::paths::ActivityHome;

    fn sample_progress(
        phase: &str,
        sse_activity: bool,
        chunks_delta: u64,
        bytes_delta: u64,
        ttft_s: Option<f64>,
    ) -> SubqProgressEvent {
        SubqProgressEvent {
            phase: phase.into(),
            route: Some("savant_ram".into()),
            phase_detail: Some(phase.into()),
            model: Some("subq-savant-1.5".into()),
            endpoint: Some("https://api.subq.ai/v1/chat/completions".into()),
            tag: Some("surgical_brief".into()),
            attempt: 1,
            received_headers: true,
            sse_activity,
            est_input_tokens: 150_000,
            chunks_delta,
            bytes_delta,
            reasoning_chars: if ttft_s.is_some() { 320 } else { 0 },
            content_chars: if ttft_s.is_some() { 480 } else { 0 },
            ttft_s,
            deadline_s: Some(180.0),
            deadline_at: Some(Instant::now() + Duration::from_secs(180)),
            prompt_tokens: None,
            cached_tokens: None,
            completion_tokens: None,
        }
    }

    #[tokio::test]
    async fn handle_transitions_phases_and_emits_heartbeats() -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Arc::new(ActivityStore::new(ActivityHome(
            temp.path().join("activity"),
        )));

        let handle = RequestActivityHandle::start_with_heartbeat(
            Arc::clone(&store),
            RequestActivityStart {
                source: ActivitySource::Mcp,
                tool_name: "surgical_brief".into(),
                session_id: Some(SessionId::new("demo")?),
                target_summary: "demo · inspect parser".into(),
                initial_route: Some("savant_ram".into()),
            },
            None,
            Duration::from_millis(25),
        );
        let req_id = handle.request_id().to_owned();
        let sink = handle.progress_sink();

        let initial = store.read_snapshot();
        assert_eq!(initial.active.len(), 1);
        assert_eq!(initial.active[0].record.request_id, req_id);
        assert_eq!(
            initial.active[0].record.phase,
            RequestPhase::PreparingSnapshot
        );

        sink(sample_progress("waiting-first-token", false, 0, 0, None));

        let before_hb = store.read_snapshot().active[0]
            .record
            .last_heartbeat_unix_ms;
        tokio::time::sleep(Duration::from_millis(75)).await;
        let after_hb = store.read_snapshot();
        assert_eq!(after_hb.active.len(), 1);
        assert_eq!(
            after_hb.active[0].record.phase,
            RequestPhase::WaitingForFirstToken
        );
        assert_eq!(
            after_hb.active[0].record.first_token_timeout_ms,
            Some(180_000)
        );
        assert!(after_hb.active[0].record.last_heartbeat_unix_ms >= before_hb);
        assert!(
            after_hb.active[0]
                .record
                .first_token_wait_elapsed_ms
                .is_some()
        );

        sink(sample_progress("streaming", true, 3, 2048, Some(1.4)));

        let streaming = store.read_snapshot();
        assert_eq!(streaming.active[0].record.phase, RequestPhase::Streaming);
        assert_eq!(streaming.active[0].record.chunks_received, 3);
        assert_eq!(streaming.active[0].record.bytes_received, 2048);
        assert_eq!(streaming.active[0].record.ttft_ms, Some(1400));
        assert!(
            streaming.active[0]
                .record
                .last_sse_activity_unix_ms
                .is_some()
        );

        handle.finish_ok(RequestCompletionSummary {
            route: Some("savant_ram".into()),
            repo_tokens_read: Some(150_000),
            cached_tokens: Some(135_000),
            completion_tokens: Some(500),
            compressed_output_tokens: Some(1_500),
            cost_usd: Some(0.005),
        });

        let done = store.read_snapshot();
        assert_eq!(done.active.len(), 0);
        assert_eq!(done.recent.len(), 1);
        assert_eq!(done.recent[0].phase, RequestPhase::Completed);
        assert_eq!(done.recent[0].repo_tokens_read, Some(150_000));
        assert!((done.recent[0].cached_pct.unwrap() - 90.0).abs() < 1e-6);
        assert!((done.recent[0].compression_ratio.unwrap() - 100.0).abs() < 1e-6);
        Ok(())
    }

    #[tokio::test]
    async fn handle_classifies_timeout_and_cancellation() -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        let store = Arc::new(ActivityStore::new(ActivityHome(
            temp.path().join("activity"),
        )));

        let timed_out = RequestActivityHandle::start(
            Arc::clone(&store),
            RequestActivityStart {
                source: ActivitySource::Cli,
                tool_name: "blast_radius".into(),
                session_id: None,
                target_summary: "demo".into(),
                initial_route: Some("savant_ram".into()),
            },
            None,
        );
        let err = eyre::Report::new(SubqError::Deadline {
            deadline_s: 180.0,
            elapsed_s: 180.1,
            received_headers: true,
            reasoning_chars: 0,
            content_chars: 0,
            ttft_s: None,
        });
        timed_out.finish_err(&err, false);

        let after_timeout = store.read_snapshot();
        assert_eq!(after_timeout.active.len(), 0);
        assert_eq!(after_timeout.recent.len(), 1);
        assert_eq!(after_timeout.recent[0].phase, RequestPhase::TimedOut);
        assert!(
            after_timeout.recent[0]
                .error_reason
                .as_deref()
                .unwrap_or_default()
                .contains("180.0s")
        );
        Ok(())
    }
}
