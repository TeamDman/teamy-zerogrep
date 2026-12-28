use super::SavantManyResult;
use super::SavantRequest;
use super::SavantResult;
use super::SavantUsage;
use super::SubqError;
use super::SubqProgressEvent;
use super::emit_subq_progress;
use super::has_subq_progress_observer;
use super::parse_json_content;
use super::savant_cost_usd;
use super::savant_uncached_equivalent_usd;
use super::strict_schema::field;
use super::strict_schema::number;
use super::strict_schema::string;
use facet_value::Value;
use futures_util::StreamExt;
use reqwest::Response;
use std::collections::BTreeMap;
use std::future::pending;
use std::time::Duration;
use std::time::Instant as WallInstant;
use tokio::time::Instant;
use tokio::time::sleep_until;

/// One wire response. Accumulate only the reasoning length, never the reasoning text.
#[derive(Debug)]
pub(super) struct SavantResponse {
    started: Instant,
    model: String,
    choices: BTreeMap<usize, SavantResult>,
    usage: SavantUsage,
    streamed: bool,
    ttft_s: Option<f64>,
    early_closed: bool,
    saw_done: bool,
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => sleep_until(at).await,
        None => pending().await,
    }
}

impl SavantResponse {
    pub(super) fn new(model: &str, streamed: bool) -> Self {
        Self {
            started: Instant::now(),
            model: model.into(),
            choices: BTreeMap::new(),
            usage: SavantUsage::default(),
            streamed,
            ttft_s: None,
            early_closed: false,
            saw_done: false,
        }
    }

    pub(super) fn elapsed_s(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn ingest(&mut self, chunk: &Value, n: usize) -> Result<bool, SubqError> {
        if let Some(usage) = field(chunk, "usage").filter(|v| v.is_object()) {
            self.usage = SavantUsage::from_api(usage);
        }
        if let Some(model) = field(chunk, "model").and_then(string) {
            model.clone_into(&mut self.model);
        }
        let Some(choices) = field(chunk, "choices").and_then(Value::as_array) else {
            if field(chunk, "usage").is_some() {
                return Ok(false);
            }
            return Err(SubqError::Parse("missing completion choices".into()));
        };
        let mut made_progress = false;
        for (position, choice) in choices.iter().enumerate() {
            let index = field(choice, "index").and_then(number).unwrap_or(position);
            if index >= n {
                return Err(SubqError::Parse(format!("unexpected choice index {index}")));
            }
            let result = self.choices.entry(index).or_default();
            result.choice_index = index;
            if let Some(reason) = field(choice, "finish_reason").and_then(string) {
                result.finish_reason = Some(reason.into());
            }
            let Some(part) = field(choice, if self.streamed { "delta" } else { "message" }) else {
                continue;
            };
            let content = field(part, "content").and_then(string).unwrap_or_default();
            let reasoning = field(part, "reasoning")
                .and_then(string)
                .filter(|s| !s.is_empty())
                .or_else(|| field(part, "reasoning_content").and_then(string))
                .unwrap_or_default();
            if !content.is_empty() || !reasoning.is_empty() {
                made_progress = true;
                if self.streamed && self.ttft_s.is_none() {
                    self.ttft_s = Some(self.started.elapsed().as_secs_f64());
                }
            }
            result.content.push_str(content);
            result.reasoning_chars += reasoning.chars().count();
        }
        Ok(made_progress)
    }

    fn line(&mut self, line: &[u8], n: usize) -> Result<(bool, bool, bool), SubqError> {
        let Some(data) = line.strip_prefix(b"data:") else {
            return Ok((false, false, false));
        };
        let data = data.trim_ascii();
        if data == b"[DONE]" {
            return Ok((true, false, false));
        }
        if !data.is_empty() {
            let chunk = facet_json::from_slice(data)
                .map_err(|error| SubqError::Parse(format!("invalid SSE event: {error}")))?;
            let made_progress = self.ingest(&chunk, n)?;
            return Ok((false, made_progress, true));
        }
        Ok((false, false, false))
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Explicit progress fields avoid introducing a single-use parameter bag"
    )]
    fn emit_stream_progress(
        &self,
        phase: &str,
        phase_detail: Option<&str>,
        request: &SavantRequest,
        endpoint: &str,
        attempt: usize,
        est_input_tokens: usize,
        sse_activity: bool,
        chunks_delta: u64,
        bytes_delta: u64,
        deadline_duration: Option<Duration>,
        wall_deadline: Option<WallInstant>,
    ) {
        if !has_subq_progress_observer() {
            return;
        }
        let reasoning_chars = self.choices.values().map(|r| r.reasoning_chars).sum();
        let content_chars = self.choices.values().map(|r| r.content.len()).sum();
        emit_subq_progress(SubqProgressEvent {
            phase: phase.to_owned(),
            route: Some("savant_ram".to_owned()),
            phase_detail: phase_detail.map(str::to_owned),
            model: Some(self.model.clone()),
            endpoint: Some(endpoint.to_owned()),
            tag: request.tag.clone(),
            attempt,
            received_headers: true,
            sse_activity,
            est_input_tokens,
            chunks_delta,
            bytes_delta,
            reasoning_chars,
            content_chars,
            ttft_s: self.ttft_s,
            deadline_s: deadline_duration.map(|d| d.as_secs_f64()),
            deadline_at: wall_deadline,
            prompt_tokens: (self.usage.prompt_tokens > 0).then_some(self.usage.prompt_tokens),
            cached_tokens: (self.usage.cached_tokens > 0).then_some(self.usage.cached_tokens),
            completion_tokens: (self.usage.completion_tokens > 0)
                .then_some(self.usage.completion_tokens),
        });
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "Single SSE streaming loop coordinating stall watchdog, early close, and explicit progress metadata without introducing a parameter bag"
    )]
    pub(super) async fn read(
        &mut self,
        response: Response,
        request: &SavantRequest,
        endpoint: &str,
        attempt: usize,
        est_input_tokens: usize,
        deadline_duration: Option<Duration>,
        grace: Duration,
    ) -> Result<(), SubqError> {
        if !self.streamed {
            self.emit_stream_progress(
                "waiting-first-token",
                Some("awaiting HTTP completion body"),
                request,
                endpoint,
                attempt,
                est_input_tokens,
                false,
                0,
                0,
                deadline_duration,
                None,
            );
            let bytes = response.bytes().await?;
            let data = facet_json::from_slice(&bytes)
                .map_err(|error| SubqError::Parse(format!("invalid completion JSON: {error}")))?;
            self.ingest(&data, request.n)?;
            self.emit_stream_progress(
                "streaming",
                Some("received HTTP completion body"),
                request,
                endpoint,
                attempt,
                est_input_tokens,
                true,
                1,
                bytes.len() as u64,
                deadline_duration,
                None,
            );
            return Ok(());
        }
        let mut deadline = deadline_duration
            .map(|d| {
                Instant::now()
                    .checked_add(d)
                    .ok_or_else(|| SubqError::Config("deadline is out of range".into()))
            })
            .transpose()?;
        let mut wall_deadline = deadline_duration.and_then(|d| WallInstant::now().checked_add(d));
        self.emit_stream_progress(
            "waiting-first-token",
            Some("stream opened; waiting for first token"),
            request,
            endpoint,
            attempt,
            est_input_tokens,
            false,
            0,
            0,
            deadline_duration,
            wall_deadline,
        );
        let mut last_emitted = WallInstant::now();
        let mut pending_chunks: u64 = 0;
        let mut pending_bytes: u64 = 0;
        let mut stream = response.bytes_stream();
        let mut buffer = Vec::new();
        let mut close_at = None;
        let target = request.target_valid.filter(|&t| t < request.n);
        loop {
            let next = tokio::select! {
                biased;
                () = wait_until(close_at) => {
                    self.early_closed = true;
                    break;
                }
                () = wait_until(deadline) => {
                    if request.n > 1 && self.choices.values().any(SavantResult::stopped) {
                        self.early_closed = true;
                        break;
                    }
                    let reasoning_chars = self.choices.values().map(|r| r.reasoning_chars).sum();
                    let content_chars = self.choices.values().map(|r| r.content.len()).sum();
                    return Err(SubqError::Deadline {
                        deadline_s: deadline_duration.map_or(0.0, |d| d.as_secs_f64()),
                        elapsed_s: self.elapsed_s(),
                        received_headers: true,
                        reasoning_chars,
                        content_chars,
                        ttft_s: self.ttft_s,
                    });
                }
                next = stream.next() => next,
            };
            let Some(bytes) = next else {
                if !buffer.is_empty() && self.line(&buffer, request.n)?.0 {
                    self.saw_done = true;
                }
                break;
            };
            let raw = bytes?;
            let wire_activity = !raw.is_empty();
            pending_bytes = pending_bytes.saturating_add(raw.len() as u64);
            let had_ttft = self.ttft_s.is_some();
            let mut batch_progress = false;
            for part in raw.split_inclusive(|b| *b == b'\n') {
                buffer.extend_from_slice(part);
                if part.ends_with(b"\n") {
                    let (done, made_progress, saw_data_chunk) = self.line(&buffer, request.n)?;
                    if saw_data_chunk {
                        pending_chunks = pending_chunks.saturating_add(1);
                    }
                    batch_progress |= made_progress;
                    if done {
                        self.saw_done = true;
                        self.emit_stream_progress(
                            "stream-done",
                            Some("stream finished"),
                            request,
                            endpoint,
                            attempt,
                            est_input_tokens,
                            true,
                            pending_chunks,
                            pending_bytes,
                            deadline_duration,
                            None,
                        );
                        return Ok(());
                    }
                    buffer.clear();
                }
            }
            // Active token progress (including reasoning chunks) proves the stream is alive
            // and resets the stall watchdog, while stalled streams still time out after `deadline_s`.
            // When `n > 1` and at least one choice already stopped, keep the deadline fixed so
            // slow stragglers can still trigger early close.
            if batch_progress
                && let Some(duration) = deadline_duration
                && (request.n == 1 || !self.choices.values().any(SavantResult::stopped))
            {
                deadline = Instant::now().checked_add(duration);
                wall_deadline = WallInstant::now().checked_add(duration);
            }
            if batch_progress && (!had_ttft || last_emitted.elapsed() >= Duration::from_millis(150))
            {
                self.emit_stream_progress(
                    "streaming",
                    Some("receiving streamed tokens"),
                    request,
                    endpoint,
                    attempt,
                    est_input_tokens,
                    true,
                    pending_chunks,
                    pending_bytes,
                    deadline_duration,
                    wall_deadline,
                );
                pending_chunks = 0;
                pending_bytes = 0;
                last_emitted = WallInstant::now();
            } else if wire_activity && last_emitted.elapsed() >= Duration::from_millis(500) {
                let (phase, detail) = if self.ttft_s.is_some() {
                    ("streaming", "SSE activity during stream")
                } else {
                    (
                        "waiting-first-token",
                        "SSE keepalive while waiting for first token",
                    )
                };
                self.emit_stream_progress(
                    phase,
                    Some(detail),
                    request,
                    endpoint,
                    attempt,
                    est_input_tokens,
                    true,
                    pending_chunks,
                    pending_bytes,
                    deadline_duration,
                    wall_deadline,
                );
                pending_chunks = 0;
                pending_bytes = 0;
                last_emitted = WallInstant::now();
            }
            if close_at.is_none()
                && let Some(target) = target
                && self
                    .choices
                    .values()
                    .filter(|choice| choice.stopped())
                    .count()
                    >= target
            {
                close_at = Some(Instant::now().checked_add(grace).ok_or_else(|| {
                    SubqError::Config("early close grace is out of range".into())
                })?);
            }
        }
        if self.streamed && !self.early_closed && !self.saw_done {
            return Err(SubqError::StreamIncomplete);
        }
        Ok(())
    }

    pub(super) fn finish(
        mut self,
        request: &SavantRequest,
        estimate: usize,
        attempts: usize,
    ) -> SavantManyResult {
        let latency_s = self.started.elapsed().as_secs_f64();
        let mut errors = vec![];
        let mut chars = 0;
        if self.choices.is_empty() {
            self.choices.insert(0, SavantResult::default());
        }
        for (&index, result) in &mut self.choices {
            result.attempts = attempts;
            result.latency_s = latency_s;
            result.ttft_s = self.ttft_s;
            result.model.clone_from(&self.model);
            result.max_tokens_used = request.max_tokens;
            result.tag.clone_from(&request.tag);
            result.streamed = self.streamed;
            chars += result.content.chars().count() + result.reasoning_chars;
            if result.finish_reason.as_deref() == Some("length") {
                errors.push(format!("choice {index}: truncated"));
            } else if result.content.trim().is_empty() {
                errors.push(format!("choice {index}: empty output"));
            } else if request.response_format.is_some() {
                match parse_json_content(&result.content) {
                    Ok(parsed) => result.parsed = Some(parsed),
                    Err(error) => errors.push(format!("choice {index}: {error}")),
                }
            }
        }
        let mut usage = self.usage;
        if usage.prompt_tokens == 0 && (self.early_closed || request.n > 1) {
            usage.prompt_tokens = estimate;
            usage.completion_tokens = usage.completion_tokens.max(chars / 4);
        }
        SavantManyResult {
            results: self.choices.into_values().collect(),
            usage,
            cost_usd: savant_cost_usd(
                usage.prompt_tokens,
                usage.cached_tokens,
                usage.completion_tokens,
            ),
            uncached_equivalent_usd: savant_uncached_equivalent_usd(
                usage.prompt_tokens,
                usage.completion_tokens,
            ),
            latency_s,
            ttft_s: self.ttft_s,
            attempts,
            model: self.model,
            streamed: self.streamed,
            tag: request.tag.clone(),
            errors,
            early_closed: self.early_closed,
        }
    }
}
