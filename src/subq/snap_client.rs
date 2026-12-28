use super::RETRY_MAX_ATTEMPTS;
use super::RETRYABLE_STATUS;
use super::SNAP_MAX_CONCURRENCY;
use super::SNAP_MAX_QUESTIONS;
use super::SNAP_MODEL;
use super::SNAP_PATH;
use super::SnapLedgerEntry;
use super::SnapQuestion;
use super::SnapResponse;
use super::SubqError;
use super::SubqProgressEvent;
use super::backoff_delay;
use super::emit_subq_progress;
use super::has_subq_progress_observer;
use super::http;
use super::snap_cost_usd;
use super::strict_schema::field;
use super::strict_schema::string;
use crate::config::AppConfig;
use crate::credentials::AuthSessionStore;
use crate::domain::ModelId;
use crate::session::Ledger;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use reqwest::Client;
use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use tokio::time::sleep;

#[derive(Debug)]
pub struct SnapClient {
    http: Client,
    url: String,
    model: String,
    auth: Arc<AuthSessionStore>,
    concurrency: Semaphore,
    cooldown_until: Mutex<Option<Instant>>,
    retry_base: Duration,
}

impl SnapClient {
    /// # Errors
    /// Rejects invalid endpoints and plaintext HTTP outside loopback.
    pub fn new(
        http: Client,
        base_url: impl AsRef<str>,
        auth: Arc<AuthSessionStore>,
    ) -> Result<Self, SubqError> {
        let base_url = base_url.as_ref();
        AppConfig::validate_endpoint(base_url).map_err(|e| SubqError::Config(e.to_string()))?;
        Ok(Self {
            http,
            url: format!("{}{SNAP_PATH}", base_url.trim_end_matches('/')),
            model: SNAP_MODEL.into(),
            auth,
            concurrency: Semaphore::new(SNAP_MAX_CONCURRENCY),
            cooldown_until: Mutex::default(),
            retry_base: Duration::from_secs(1),
        })
    }

    /// # Errors
    /// Rejects empty model IDs and floating aliases.
    pub fn with_model(mut self, model: impl AsRef<str>) -> Result<Self, SubqError> {
        ModelId::new(model)
            .map_err(|error| {
                SubqError::Config(format!("{error}, pin a Snap model such as {SNAP_MODEL}"))
            })?
            .as_str()
            .clone_into(&mut self.model);
        Ok(self)
    }

    #[must_use]
    pub fn with_retry_base(mut self, base: Duration) -> Self {
        self.retry_base = base;
        self
    }

    async fn send(&self, payload: &Value, attempts: usize) -> Result<Value, SubqError> {
        let _permit = self
            .concurrency
            .acquire()
            .await
            .map_err(|_closed| SubqError::Cancelled)?;
        http::wait_for_cooldown(&self.cooldown_until).await;
        if has_subq_progress_observer() {
            emit_subq_progress(SubqProgressEvent {
                phase: "sending-request".to_owned(),
                route: Some("snap".to_owned()),
                phase_detail: Some("sending Snap batch".to_owned()),
                model: Some(self.model.clone()),
                endpoint: Some(self.url.clone()),
                tag: Some("snap".to_owned()),
                attempt: attempts,
                received_headers: false,
                sse_activity: false,
                est_input_tokens: 0,
                chunks_delta: 0,
                bytes_delta: 0,
                reasoning_chars: 0,
                content_chars: 0,
                ttft_s: None,
                deadline_s: None,
                deadline_at: None,
                prompt_tokens: None,
                cached_tokens: None,
                completion_tokens: None,
            });
        }
        let response = http::post(
            &self.http,
            &self.url,
            &self.auth,
            payload,
            attempts,
            &self.cooldown_until,
        )
        .await?;
        if has_subq_progress_observer() {
            emit_subq_progress(SubqProgressEvent {
                phase: "waiting-first-token".to_owned(),
                route: Some("snap".to_owned()),
                phase_detail: Some("receiving Snap batch".to_owned()),
                model: Some(self.model.clone()),
                endpoint: Some(self.url.clone()),
                tag: Some("snap".to_owned()),
                attempt: attempts,
                received_headers: true,
                sse_activity: false,
                est_input_tokens: 0,
                chunks_delta: 0,
                bytes_delta: 0,
                reasoning_chars: 0,
                content_chars: 0,
                ttft_s: None,
                deadline_s: None,
                deadline_at: None,
                prompt_tokens: None,
                cached_tokens: None,
                completion_tokens: None,
            });
        }
        let bytes = response.bytes().await?;
        if has_subq_progress_observer() {
            emit_subq_progress(SubqProgressEvent {
                phase: "streaming".to_owned(),
                route: Some("snap".to_owned()),
                phase_detail: Some("received Snap batch".to_owned()),
                model: Some(self.model.clone()),
                endpoint: Some(self.url.clone()),
                tag: Some("snap".to_owned()),
                attempt: attempts,
                received_headers: true,
                sse_activity: true,
                est_input_tokens: 0,
                chunks_delta: 1,
                bytes_delta: bytes.len() as u64,
                reasoning_chars: 0,
                content_chars: 0,
                ttft_s: None,
                deadline_s: None,
                deadline_at: None,
                prompt_tokens: None,
                cached_tokens: None,
                completion_tokens: None,
            });
        }
        facet_json::from_slice(&bytes)
            .map_err(|error| SubqError::Parse(format!("invalid Snap response JSON: {error}")))
    }

    async fn post(&self, payload: &Value) -> Result<(Value, usize), SubqError> {
        let mut attempts = 0;
        let mut rng = fastrand::Rng::new();
        loop {
            attempts += 1;
            let error = match self.send(payload, attempts).await {
                Ok(data) => return Ok((data, attempts)),
                Err(error) => error,
            };
            let retryable = match &error {
                SubqError::Http { status, .. } => {
                    *status >= 500 || RETRYABLE_STATUS.contains(status)
                }
                SubqError::Transport(error) => !error.is_builder(),
                _ => false,
            };
            if error.is_non_retryable() || !retryable || attempts >= RETRY_MAX_ATTEMPTS {
                return Err(error);
            }
            let delay = backoff_delay(attempts - 1, self.retry_base.as_secs_f64(), 30.0, &mut rng)
                .max(error.retry_after_s());
            tracing::debug!(attempts, delay, "retrying Snap batch");
            sleep(Duration::from_secs_f64(delay)).await;
        }
    }

    /// Ask Snap about one state. Large question sets are split into independent batches.
    ///
    /// # Errors
    /// Reports invalid questions, missing credentials, cancellation, HTTP or ledger
    /// failures, malformed answers and missing answer keys.
    pub async fn decide(
        &self,
        state: &Value,
        questions: &BTreeMap<String, SnapQuestion>,
        tag: Option<&str>,
        ledger: Option<&Ledger>,
        cancellation: &CancellationScope,
    ) -> Result<SnapResponse, SubqError> {
        cancellation.bail_if_cancelled()?;
        let mut result = SnapResponse::default();
        if questions.is_empty() {
            return Ok(result);
        }
        self.auth
            .require_api_key(AuthSessionStore::now_unix_ms())
            .await?;
        // Validate the whole request before sending a potentially billable first batch.
        let mut all = Vec::with_capacity(questions.len());
        for (key, question) in questions {
            if key.is_empty() || key.chars().count() > 100 {
                return Err(SubqError::Config(
                    "Snap question keys must contain 1 to 100 characters".into(),
                ));
            }
            question.validate()?;
            all.push((key.as_str(), question));
        }
        let start = Instant::now();
        for batch in all.chunks(SNAP_MAX_QUESTIONS) {
            cancellation.bail_if_cancelled()?;
            let chunk = batch
                .iter()
                .map(|&(k, q)| (k, q.payload()))
                .collect::<VObject>();
            let payload = value!({
                "model": (&self.model),
                "store": false,
                "state": (state.clone()),
                "questions": (chunk)
            });
            let sent = Instant::now();
            let (data, attempts) = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(SubqError::Cancelled),
                response = self.post(&payload) => response?,
            };
            let (input_tokens, output_tokens) = SnapResponse::usage(&data)?;
            if let Some(ledger) = ledger {
                ledger
                    .record_async(SnapLedgerEntry {
                        event: "snap".into(),
                        model: field(&data, "model")
                            .and_then(string)
                            .unwrap_or(&self.model)
                            .to_owned(),
                        tag: tag.map(str::to_owned),
                        questions: batch.len(),
                        input_tokens,
                        output_tokens,
                        latency_s: sent.elapsed().as_secs_f64(),
                        cost_usd: snap_cost_usd(input_tokens, output_tokens),
                        attempts,
                    })
                    .await
                    .map_err(io::Error::other)?;
            }
            result.add_batch(data, batch, input_tokens, output_tokens)?;
        }
        result.cost_usd = snap_cost_usd(result.input_tokens, result.output_tokens);
        result.latency_s = start.elapsed().as_secs_f64();
        Ok(result)
    }
}

/// Preserve a small state as-is or truncate its JSON text on a character boundary.
///
/// # Errors
/// Reports a state that cannot be encoded as JSON.
pub fn compact_state(state: &Value, max_chars: usize) -> Result<Value, SubqError> {
    let mut text = facet_json::to_string(state).map_err(|e| SubqError::Config(e.to_string()))?;
    if let Some((end, _)) = text.char_indices().nth(max_chars) {
        text.truncate(end);
        text.push_str("\n...[truncated]");
        return Ok(text.into());
    }
    Ok(state.clone())
}
