use super::BigCallGate;
use super::SavantClientConfig;
use super::SavantLedgerEntry;
use super::SavantManyResult;
use super::SavantRequest;
use super::SavantResult;
use super::SavantUsage;
use super::SubqError;
use super::SubqProgressEvent;
use super::TpmPacer;
use super::ack_format;
use super::constants::CALIBRATION_LARGE_TOKENS;
use super::constants::CALIBRATION_SMALL_TOKENS;
use super::constants::MAX_TRUNCATION_RETRY_TOKENS;
use super::constants::MIN_MAX_TOKENS;
use super::constants::SAVANT_MAX_CONCURRENCY;
use super::constants::savant_cost_usd;
use super::constants::savant_uncached_equivalent_usd;
use super::emit_subq_progress;
use super::has_subq_progress_observer;
use super::http;
use super::savant_response::SavantResponse;
use super::savant_retry::SavantRetry;
use crate::credentials::AuthSessionStore;
use crate::domain::ReasoningEffort;
use crate::packer::Calibration;
use crate::packer::TokenCounter;
use crate::packer::fit_marginal_slope;
use crate::packer::raw_token_count;
use crate::paths::CacheHome;
use crate::session::Ledger;
use crate::session::Message;
use facet_value::Value;
use reqwest::Client;
use std::io;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant as WallInstant;
use teamy_cancellation::CancellationScope;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio::time::sleep;
use tokio::time::timeout_at;

#[derive(Debug)]
pub struct SavantClient {
    pub(super) http: Client,
    pub(super) config: SavantClientConfig,
    pub(super) auth: Arc<AuthSessionStore>,
    pub(super) pacer: Arc<TpmPacer>,
    pub(super) gate: Arc<BigCallGate>,
    pub(super) counter: RwLock<TokenCounter>,
    pub(super) concurrency: Semaphore,
    pub(super) cooldown_until: Mutex<Option<Instant>>,
    pub(super) streaming_rejected: AtomicBool,
}

impl SavantClient {
    /// # Errors
    /// Rejects invalid endpoints, floating model aliases and invalid timing policies.
    pub fn new(
        http: Client,
        mut config: SavantClientConfig,
        auth: Arc<AuthSessionStore>,
        pacer: Arc<TpmPacer>,
        gate: Arc<BigCallGate>,
        counter: TokenCounter,
    ) -> Result<Self, SubqError> {
        config.validate()?;
        Ok(Self {
            http,
            config,
            auth,
            pacer,
            gate,
            counter: RwLock::new(counter),
            concurrency: Semaphore::new(SAVANT_MAX_CONCURRENCY),
            cooldown_until: Mutex::default(),
            streaming_rejected: AtomicBool::new(false),
        })
    }

    #[must_use]
    pub fn estimate_input_tokens(&self, messages: &[Message]) -> usize {
        let counter = self.counter.read().unwrap_or_else(PoisonError::into_inner);
        messages.iter().map(|m| counter.count(&m.content) + 8).sum()
    }

    /// # Errors
    /// Rejects unsupported parameters and non-strict JSON schemas before sending.
    pub fn build_payload(&self, request: &SavantRequest) -> Result<Value, SubqError> {
        let stream =
            (request.stream || request.deadline_s.is_some() || request.target_valid.is_some())
                && !self.streaming_rejected.load(Ordering::Relaxed);
        request.payload(&self.config.model, stream)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Explicit progress fields avoid creating a single-use parameter bag"
    )]
    fn emit_send_phase(
        &self,
        phase: &str,
        phase_detail: &str,
        url: &str,
        tag: Option<&str>,
        attempts: usize,
        estimate: usize,
        deadline_duration: Option<Duration>,
        deadline_at: Option<WallInstant>,
    ) {
        if !has_subq_progress_observer() {
            return;
        }
        emit_subq_progress(SubqProgressEvent {
            phase: phase.to_owned(),
            route: Some("savant_ram".to_owned()),
            phase_detail: Some(phase_detail.to_owned()),
            model: Some(self.config.model.clone()),
            endpoint: Some(url.to_owned()),
            tag: tag.map(str::to_owned),
            attempt: attempts,
            received_headers: false,
            sse_activity: false,
            est_input_tokens: estimate,
            chunks_delta: 0,
            bytes_delta: 0,
            reasoning_chars: 0,
            content_chars: 0,
            ttft_s: None,
            deadline_s: deadline_duration.map(|d| d.as_secs_f64()),
            deadline_at,
            prompt_tokens: None,
            cached_tokens: None,
            completion_tokens: None,
        });
    }

    fn emit_send_completed(
        finished: &SavantManyResult,
        url: String,
        tag: Option<String>,
        attempts: usize,
        estimate: usize,
        deadline_duration: Option<Duration>,
    ) {
        if !has_subq_progress_observer() {
            return;
        }
        emit_subq_progress(SubqProgressEvent {
            phase: "completed-http".to_owned(),
            route: Some("savant_ram".to_owned()),
            phase_detail: Some("HTTP completion finished".to_owned()),
            model: Some(finished.model.clone()),
            endpoint: Some(url),
            tag,
            attempt: attempts,
            received_headers: true,
            sse_activity: false,
            est_input_tokens: estimate,
            chunks_delta: 0,
            bytes_delta: 0,
            reasoning_chars: finished.results.iter().map(|r| r.reasoning_chars).sum(),
            content_chars: finished.results.iter().map(|r| r.content.len()).sum(),
            ttft_s: finished.ttft_s,
            deadline_s: deadline_duration.map(|d| d.as_secs_f64()),
            deadline_at: None,
            prompt_tokens: Some(finished.usage.prompt_tokens),
            cached_tokens: Some(finished.usage.cached_tokens),
            completion_tokens: Some(finished.usage.completion_tokens),
        });
    }

    async fn send(
        &self,
        request: &SavantRequest,
        payload: &Value,
        attempts: usize,
        estimate: usize,
        c: &CancellationScope,
    ) -> Result<SavantManyResult, SubqError> {
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        self.emit_send_phase(
            "preparing-snapshot",
            "waiting for big-call gate",
            &url,
            request.tag.as_deref(),
            attempts,
            estimate,
            None,
            None,
        );
        let _guard = self.gate.acquire(estimate, c).await?;
        self.emit_send_phase(
            "preparing-snapshot",
            "waiting for concurrency slot",
            &url,
            request.tag.as_deref(),
            attempts,
            estimate,
            None,
            None,
        );
        let _slot = self
            .concurrency
            .acquire()
            .await
            .map_err(|_error| SubqError::Cancelled)?;
        http::wait_for_cooldown(&self.cooldown_until).await;
        let stream = payload
            .as_object()
            .is_some_and(|o| o.get("stream").is_some());
        let mut data = SavantResponse::new(&self.config.model, stream);
        let deadline_duration = request
            .deadline_s
            .filter(|_| stream)
            .map(Duration::from_secs_f64);
        let header_deadline = deadline_duration
            .map(|d| {
                Instant::now()
                    .checked_add(d)
                    .ok_or_else(|| SubqError::Config("deadline is out of range".into()))
            })
            .transpose()?;
        self.emit_send_phase(
            "sending-request",
            "connecting & uploading request",
            &url,
            request.tag.as_deref(),
            attempts,
            estimate,
            deadline_duration,
            deadline_duration.and_then(|d| WallInstant::now().checked_add(d)),
        );
        let post = http::post(
            &self.http,
            &url,
            &self.auth,
            payload,
            attempts,
            &self.cooldown_until,
        );
        let response = match header_deadline {
            Some(at) => timeout_at(at, post)
                .await
                .map_err(|_error| SubqError::Deadline {
                    deadline_s: deadline_duration.map_or(0.0, |d| d.as_secs_f64()),
                    elapsed_s: data.elapsed_s(),
                    received_headers: false,
                    reasoning_chars: 0,
                    content_chars: 0,
                    ttft_s: None,
                })??,
            None => post.await?,
        };
        data.read(
            response,
            request,
            &url,
            attempts,
            estimate,
            deadline_duration,
            Duration::from_secs_f64(self.config.early_close_grace_s),
        )
        .await?;
        let finished = data.finish(request, estimate, attempts);
        Self::emit_send_completed(
            &finished,
            url,
            request.tag.clone(),
            attempts,
            estimate,
            deadline_duration,
        );
        Ok(finished)
    }

    async fn post(
        &self,
        request: &SavantRequest,
        mut payload: Value,
        estimate: usize,
        c: &CancellationScope,
    ) -> Result<SavantManyResult, SubqError> {
        let mut retry = SavantRetry::default();
        let mut total_attempts = 0;
        loop {
            total_attempts += 1;
            let error = match self
                .send(request, &payload, total_attempts, estimate, c)
                .await
            {
                Ok(result) => return Ok(result),
                Err(error) => error,
            };
            if let SubqError::Http {
                status: 400 | 422,
                body,
                ..
            } = &error
                && body.to_ascii_lowercase().contains("stream")
                && let Some(obj) = payload.as_object_mut()
                && obj.remove("stream").is_some()
            {
                obj.remove("stream_options");
                self.streaming_rejected.store(true, Ordering::Relaxed);
                continue;
            }
            let Some(delay) = retry.delay(&error, &self.config) else {
                return Err(error);
            };
            tracing::debug!(attempts = total_attempts, ?delay, %error, "retrying Savant request");
            sleep(delay).await;
        }
    }

    async fn batch(
        &self,
        request: &SavantRequest,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<SavantManyResult, SubqError> {
        c.bail_if_cancelled()?;
        self.auth
            .require_api_key(AuthSessionStore::now_unix_ms())
            .await?;
        let payload = self.build_payload(request)?;
        let estimate = request
            .est_input_tokens
            .unwrap_or_else(|| self.estimate_input_tokens(&request.messages));
        let (reservation, waited) = self.pacer.acquire(estimate, c).await?;
        let result = tokio::select! {
            biased;
            () = c.cancelled() => Err(SubqError::Cancelled),
            result = self.post(request, payload, estimate, c) => result,
        };
        // A failed or interrupted request may already have consumed input tokens.
        let actual = result.as_ref().map_or(0, |r| r.usage.prompt_tokens);
        self.pacer
            .settle(reservation, if actual == 0 { estimate } else { actual });
        let result = result?;
        if let Some(ledger) = ledger {
            ledger
                .record_async(SavantLedgerEntry::new(request, &result, waited))
                .await
                .map_err(io::Error::other)?;
        }
        Ok(result)
    }

    /// Draw native choices in one HTTP call with shared prompt usage.
    ///
    /// # Errors
    /// Returns authentication, pacing, transport, parsing or ledger failures.
    pub async fn complete_many(
        &self,
        mut request: SavantRequest,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<SavantManyResult, SubqError> {
        request.max_tokens = request.max_tokens.max(MIN_MAX_TOKENS);
        self.batch(&request, ledger, c).await
    }

    /// Recover empty, length-limited and malformed structured outputs with bounded re-rolls.
    ///
    /// # Errors
    /// Returns request failures, or truncation/parse errors once recovery is exhausted.
    pub async fn complete(
        &self,
        mut request: SavantRequest,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<SavantResult, SubqError> {
        if request.n != 1 {
            return Err(SubqError::Config("use complete_many for n > 1".into()));
        }
        request.max_tokens = request.max_tokens.max(MIN_MAX_TOKENS);
        let started = Instant::now();
        let mut empty = false;
        let mut truncations = 0;
        let mut malformed = false;
        let mut usage = SavantUsage::default();
        let mut attempts = 0;
        loop {
            let mut outcome = self.batch(&request, ledger, c).await;
            if let Err(SubqError::Http { attempts: sent, .. }) = &mut outcome {
                *sent += attempts;
            }
            let mut batch = outcome?;
            usage += batch.usage;
            attempts += batch.attempts;
            let mut result = batch.results.pop().ok_or(SubqError::Truncated)?;
            if result.finish_reason.as_deref() == Some("length") {
                if truncations >= 2 || request.max_tokens >= MAX_TRUNCATION_RETRY_TOKENS {
                    return Err(SubqError::Truncated);
                }
                truncations += 1;
                request.max_tokens = (request.max_tokens * 3 / 2).min(MAX_TRUNCATION_RETRY_TOKENS);
            } else if result.content.trim().is_empty() {
                if empty {
                    return Err(SubqError::Truncated);
                }
                empty = true;
                request.reasoning_effort = ReasoningEffort::Low;
            } else if request.response_format.is_some() && result.parsed.is_none() {
                if malformed {
                    return Err(SubqError::Parse("expected structured JSON output".into()));
                }
                malformed = true;
            } else {
                result.attempts = attempts;
                result.usage = usage;
                result.cost_usd = savant_cost_usd(
                    usage.prompt_tokens,
                    usage.cached_tokens,
                    usage.completion_tokens,
                );
                result.uncached_equivalent_usd =
                    savant_uncached_equivalent_usd(usage.prompt_tokens, usage.completion_tokens);
                if empty || truncations > 0 || malformed {
                    result.latency_s = started.elapsed().as_secs_f64();
                }
                return Ok(result);
            }
        }
    }

    /// Race a streamed call against a delayed backup. Drop the losing socket before returning.
    ///
    /// # Errors
    /// Propagates permanent failures immediately, otherwise returns the last failure if both fail.
    pub async fn hedged_complete(
        &self,
        mut request: SavantRequest,
        hedge_after_s: f64,
        ledger: Option<&Ledger>,
        c: &CancellationScope,
    ) -> Result<SavantResult, SubqError> {
        let delay = Duration::try_from_secs_f64(hedge_after_s).map_err(|error| {
            SubqError::Config(format!("invalid hedge delay {hedge_after_s}: {error}"))
        })?;
        request.stream = true;
        request.deadline_s.get_or_insert(110.);
        let started = Instant::now();
        let primary_request = request.clone();
        let (primary_token, primary) = c.cancellable_child_scope(|scope| async move {
            self.complete(primary_request, ledger, &scope).await
        });
        tokio::pin!(primary);
        let primary_failed = tokio::select! {
            biased;
            outcome = &mut primary => {
                match outcome {
                    Err(error) if !error.is_non_retryable() => true,
                    other => return other,
                }
            }
            () = sleep(delay) => false,
        };
        c.bail_if_cancelled()?;
        // A primary that hits its deadline before the hedge timer fires must
        // still leave enough time for the backup to start answering.
        request.deadline_s = request
            .deadline_s
            .map(|s| (s - started.elapsed().as_secs_f64()).max(15.0));
        let (backup_token, backup) = c.cancellable_child_scope(|scope| async move {
            self.complete(request, ledger, &scope).await
        });
        if primary_failed {
            return backup.await;
        }
        tokio::pin!(backup);
        tokio::select! {
            result = &mut primary => {
                if result.as_ref().is_err_and(|e| !e.is_non_retryable()) {
                    return backup.await;
                }
                backup_token.request_cancel("primary completed");
                result
            }
            result = &mut backup => {
                if result.as_ref().is_err_and(|e| !e.is_non_retryable()) {
                    return primary.await;
                }
                primary_token.request_cancel("backup completed");
                result
            }
        }
    }

    /// # Errors
    /// Reports request, slope fitting and optional persistence failures.
    pub async fn calibrate(
        &self,
        sample: &str,
        persist: Option<&CacheHome>,
        c: &CancellationScope,
    ) -> Result<Calibration, SubqError> {
        c.bail_if_cancelled()?;
        self.auth
            .require_api_key(AuthSessionStore::now_unix_ms())
            .await?;
        let mut points = [(0, 0); 2];
        for (point, target) in points
            .iter_mut()
            .zip([CALIBRATION_SMALL_TOKENS, CALIBRATION_LARGE_TOKENS])
        {
            let content = format!(
                "Reply with {{\"ok\": true}}.\n\n{}",
                sample_prefix(sample, target)
            );
            let raw = raw_token_count(&content);
            let request = SavantRequest {
                messages: vec![Message {
                    role: "user".into(),
                    content,
                }],
                response_format: Some(ack_format("calibration_ack")?),
                reasoning_effort: ReasoningEffort::Low,
                max_tokens: MIN_MAX_TOKENS,
                tag: Some("calibration".into()),
                ..Default::default()
            };
            let result = self.complete(request, None, c).await?;
            if result.usage.prompt_tokens == 0 {
                return Err(SubqError::Parse("missing calibration prompt usage".into()));
            }
            *point = (raw, result.usage.prompt_tokens);
        }
        let [(small, api_small), (large, api_large)] = points;
        let multiplier = fit_marginal_slope(small, api_small, large, api_large)
            .map_err(|e| SubqError::Parse(e.to_string()))?;
        let calibration = Calibration {
            multiplier,
            source: "live-two-point".into(),
        };
        c.bail_if_cancelled()?;
        if let Some(home) = persist {
            calibration.save(home).map_err(io::Error::other)?;
        }
        self.counter
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .calibration = calibration.clone();
        Ok(calibration)
    }
}

fn sample_prefix(sample: &str, target: usize) -> String {
    let sample = if sample.is_empty() {
        "fn placeholder() {}"
    } else {
        sample
    };
    // The raw counter uses bytes. Round every probe down to a UTF-8 character boundary.
    let mut text = sample[..sample.floor_char_boundary((target * 4).min(sample.len()))].to_owned();
    while raw_token_count(&text) < target {
        let end = text.len();
        text.push('\n');
        text.extend_from_within(..end);
    }
    let (mut lo, mut hi) = (0, text.len());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if raw_token_count(&text[..text.floor_char_boundary(mid)]) < target {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    text.truncate(text.ceil_char_boundary(lo));
    text
}

#[test]
fn samples_end_on_a_character_boundary() {
    for sample in ["x", "Ω", "🧭海", ""] {
        for target in [CALIBRATION_SMALL_TOKENS, CALIBRATION_LARGE_TOKENS] {
            let text = sample_prefix(sample, target);
            assert!(raw_token_count(&text) >= target);
            assert!(raw_token_count(&text[..text.floor_char_boundary(text.len() - 1)]) < target);
        }
    }
}
