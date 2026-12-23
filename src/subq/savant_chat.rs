use super::SavantClient;
use super::SavantUsage;
use super::SubqError;
use super::constants::DEFAULT_MAX_TOKENS;
use super::constants::PROMPT_CACHE_KEY_MIN_CHARS;
use super::http;
use super::savant_retry::SavantRetry;
use super::strict_schema::field;
use super::strict_schema::number;
use super::strict_schema::string;
use crate::credentials::AuthSessionStore;
use crate::domain::ModelId;
use cloud_terrastodon_ctmp::ModelBackendChatFrame;
use cloud_terrastodon_ctmp::ModelBackendChatRequest;
use cloud_terrastodon_ctmp::ModelBackendMessage;
use cloud_terrastodon_ctmp::ModelBackendRole;
use cloud_terrastodon_ctmp::ModelBackendToolCall;
use cloud_terrastodon_ctmp::ModelBackendToolDefinition;
use cloud_terrastodon_ctmp::ModelBackendUsage;
use facet_value::VArray;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use futures_util::StreamExt;
use reqwest::Response;
use reqwest::header::CONTENT_TYPE;
use sha2::Digest;
use sha2::Sha256;
use std::collections::BTreeMap;
use std::io;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::time::sleep;

#[derive(Debug, Default)]
struct PendingToolCall {
    id: Option<String>,
    name: String,
    arguments_json: String,
}

#[derive(Debug, Default)]
struct ChatStreamAccumulator {
    content: String,
    thinking: String,
    tool_calls: BTreeMap<usize, PendingToolCall>,
    done_reason: Option<String>,
    usage: SavantUsage,
    emitted_delta: bool,
    saw_done: bool,
}

impl ChatStreamAccumulator {
    fn ingest_tool_calls(&mut self, tool_calls: &[Value]) -> Result<(), SubqError> {
        for (position, entry) in tool_calls.iter().enumerate() {
            let index = field(entry, "index").and_then(number).unwrap_or(position);
            let slot = self.tool_calls.entry(index).or_default();
            if let Some(id) = field(entry, "id")
                .and_then(string)
                .filter(|id| !id.is_empty())
            {
                slot.id = Some(id.to_owned());
            }
            let Some(function) = field(entry, "function") else {
                continue;
            };
            if let Some(name) = field(function, "name")
                .and_then(string)
                .filter(|name| !name.is_empty())
            {
                slot.name.push_str(name);
            }
            if let Some(arguments) = field(function, "arguments") {
                if let Some(text) = string(arguments) {
                    slot.arguments_json.push_str(text);
                } else if !arguments.is_null() {
                    let encoded = facet_json::to_string(arguments)
                        .map_err(|error| SubqError::Parse(error.to_string()))?;
                    slot.arguments_json.push_str(&encoded);
                }
            }
        }
        Ok(())
    }

    fn ingest_chunk(
        &mut self,
        chunk: &Value,
        streamed: bool,
    ) -> Result<Option<ModelBackendChatFrame>, SubqError> {
        if let Some(usage) = field(chunk, "usage").filter(|value| value.is_object()) {
            self.usage = SavantUsage::from_api(usage);
        }
        let Some(choices) = field(chunk, "choices").and_then(Value::as_array) else {
            if field(chunk, "usage").is_some() {
                return Ok(None);
            }
            return Err(SubqError::Parse("missing completion choices".into()));
        };
        let Some(choice) = choices.iter().next() else {
            return Ok(None);
        };
        if let Some(reason) = field(choice, "finish_reason").and_then(string) {
            self.done_reason = Some(reason.to_owned());
        }
        let part = field(choice, if streamed { "delta" } else { "message" })
            .or_else(|| field(choice, "message"));
        let Some(part) = part else {
            return Ok(None);
        };
        if let Some(tool_calls) = field(part, "tool_calls").and_then(Value::as_array) {
            self.ingest_tool_calls(tool_calls)?;
        }
        let content = field(part, "content").and_then(string).unwrap_or_default();
        let thinking = field(part, "reasoning")
            .and_then(string)
            .filter(|text| !text.is_empty())
            .or_else(|| field(part, "reasoning_content").and_then(string))
            .unwrap_or_default();
        if content.is_empty() && thinking.is_empty() {
            return Ok(None);
        }
        self.content.push_str(content);
        self.thinking.push_str(thinking);
        Ok(Some(ModelBackendChatFrame::Delta {
            content: content.to_owned(),
            thinking: (!thinking.is_empty()).then(|| thinking.to_owned()),
        }))
    }

    fn into_done_frame(
        self,
        started: Instant,
        max_context_tokens: u64,
        loaded_context_tokens: Option<u64>,
    ) -> (ModelBackendChatFrame, usize) {
        let prompt_tokens = self.usage.prompt_tokens;
        let tool_calls = self
            .tool_calls
            .into_values()
            .map(|call| ModelBackendToolCall {
                id: call.id,
                name: call.name,
                arguments_json: if call.arguments_json.trim().is_empty() {
                    "{}".into()
                } else {
                    call.arguments_json
                },
            })
            .collect();
        let usage = ModelBackendUsage {
            prompt_tokens: (self.usage.prompt_tokens > 0)
                .then_some(self.usage.prompt_tokens as u64),
            generated_tokens: (self.usage.completion_tokens > 0)
                .then_some(self.usage.completion_tokens as u64),
            eval_nanos: u64::try_from(started.elapsed().as_nanos()).ok(),
            model_maximum_context: Some(max_context_tokens),
            loaded_context: loaded_context_tokens,
        };
        let frame = ModelBackendChatFrame::Done {
            message: Box::new(ModelBackendMessage {
                role: ModelBackendRole::Assistant,
                content: self.content,
                thinking: (!self.thinking.is_empty()).then_some(self.thinking),
                tool_calls,
                tool_call_id: None,
                tool_name: None,
                images_base64: Vec::new(),
            }),
            done_reason: self.done_reason,
            usage: Some(usage),
        };
        (frame, prompt_tokens)
    }
}

fn serialize_message(message: &ModelBackendMessage) -> Value {
    let mut obj = VObject::new();
    match message.role {
        ModelBackendRole::System => {
            obj.insert("role", "system");
            obj.insert("content", message.content.as_str());
        }
        ModelBackendRole::User => {
            obj.insert("role", "user");
            if message.images_base64.is_empty() {
                obj.insert("content", message.content.as_str());
            } else {
                let mut parts = VArray::new();
                if !message.content.is_empty() {
                    parts.push(value!({
                        "type": "text",
                        "text": (message.content.as_str())
                    }));
                }
                for image in &message.images_base64 {
                    let url = if image.starts_with("data:") {
                        image.clone()
                    } else {
                        format!("data:image/png;base64,{image}")
                    };
                    parts.push(value!({
                        "type": "image_url",
                        "image_url": { "url": (url) }
                    }));
                }
                obj.insert("content", parts);
            }
        }
        ModelBackendRole::Assistant => {
            obj.insert("role", "assistant");
            if message.tool_calls.is_empty() {
                obj.insert("content", message.content.as_str());
            } else {
                if message.content.is_empty() {
                    obj.insert("content", Value::NULL);
                } else {
                    obj.insert("content", message.content.as_str());
                }
                let mut calls = VArray::new();
                for (index, call) in message.tool_calls.iter().enumerate() {
                    let id = call.id.clone().unwrap_or_else(|| format!("call_{index}"));
                    let arguments = if call.arguments_json.trim().is_empty() {
                        "{}"
                    } else {
                        call.arguments_json.as_str()
                    };
                    calls.push(value!({
                        "id": (id),
                        "type": "function",
                        "function": {
                            "name": (call.name.as_str()),
                            "arguments": (arguments)
                        }
                    }));
                }
                obj.insert("tool_calls", calls);
            }
        }
        ModelBackendRole::Tool => {
            obj.insert("role", "tool");
            obj.insert("content", message.content.as_str());
            if let Some(tool_call_id) = &message.tool_call_id {
                obj.insert("tool_call_id", tool_call_id.as_str());
            }
            if let Some(tool_name) = &message.tool_name {
                obj.insert("name", tool_name.as_str());
            }
        }
    }
    obj.into()
}

fn serialize_tools(tools: &[ModelBackendToolDefinition]) -> Result<Value, SubqError> {
    let mut list = VArray::new();
    for tool in tools {
        let parameters = if tool.parameters_json.trim().is_empty() {
            value!({"type": "object", "properties": {}})
        } else {
            facet_json::from_str::<Value>(&tool.parameters_json).map_err(|error| {
                SubqError::Config(format!(
                    "invalid parameters_json for tool {}: {error}",
                    tool.name
                ))
            })?
        };
        list.push(value!({
            "type": "function",
            "function": {
                "name": (tool.name.as_str()),
                "description": (tool.description.as_str()),
                "parameters": (parameters)
            }
        }));
    }
    Ok(list.into())
}

fn derive_chat_prompt_cache_key(request: &ModelBackendChatRequest) -> Option<String> {
    let (_, prefix) = request.messages.split_last()?;
    if prefix.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    let mut chars = 0;
    for tool in &request.tools {
        chars += tool.name.chars().count()
            + tool.description.chars().count()
            + tool.parameters_json.chars().count();
        hash.update(tool.name.as_bytes());
        hash.update([0x1f]);
        hash.update(tool.description.as_bytes());
        hash.update([0x1f]);
        hash.update(tool.parameters_json.as_bytes());
        hash.update([0x1e]);
    }
    for message in prefix {
        let role = match message.role {
            ModelBackendRole::System => "system",
            ModelBackendRole::User => "user",
            ModelBackendRole::Assistant => "assistant",
            ModelBackendRole::Tool => "tool",
        };
        chars += message.content.chars().count();
        hash.update(role.as_bytes());
        hash.update([0x1f]);
        hash.update(message.content.as_bytes());
        hash.update([0x1e]);
    }
    (chars >= PROMPT_CACHE_KEY_MIN_CHARS)
        .then(|| format!("zg:{:.24}", format!("{:x}", hash.finalize())))
}

pub(crate) fn build_chat_payload(
    request: &ModelBackendChatRequest,
    stream: bool,
) -> Result<Value, SubqError> {
    let model =
        ModelId::new(&request.model).map_err(|error| SubqError::Config(error.to_string()))?;
    let mut messages = VArray::new();
    for message in &request.messages {
        messages.push(serialize_message(message));
    }
    let mut payload = VObject::new();
    payload.insert("model", model.as_str());
    payload.insert("messages", messages);
    payload.insert("max_tokens", DEFAULT_MAX_TOKENS as u64);
    if !request.tools.is_empty() {
        payload.insert("tools", serialize_tools(&request.tools)?);
    }
    if stream {
        payload.insert("stream", true);
        payload.insert("stream_options", value!({"include_usage": true}));
    }
    if let Some(key) = derive_chat_prompt_cache_key(request) {
        payload.insert("prompt_cache_key", key);
    }
    Ok(payload.into())
}

async fn emit_frame<F, Fut>(on_frame: &mut F, frame: ModelBackendChatFrame) -> Result<(), SubqError>
where
    F: FnMut(ModelBackendChatFrame) -> Fut,
    Fut: Future<Output = eyre::Result<()>>,
{
    on_frame(frame)
        .await
        .map_err(|error| SubqError::Io(io::Error::other(error.to_string())))
}

async fn read_sse_response<F, Fut>(
    response: Response,
    acc: &mut ChatStreamAccumulator,
    on_frame: &mut F,
) -> Result<(), SubqError>
where
    F: FnMut(ModelBackendChatFrame) -> Fut,
    Fut: Future<Output = eyre::Result<()>>,
{
    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        for part in chunk?.split_inclusive(|byte| *byte == b'\n') {
            buffer.extend_from_slice(part);
            if part.ends_with(b"\n") {
                if handle_sse_line(&buffer, acc, on_frame).await? {
                    acc.saw_done = true;
                    return Ok(());
                }
                buffer.clear();
            }
        }
    }
    if !buffer.is_empty() && handle_sse_line(&buffer, acc, on_frame).await? {
        acc.saw_done = true;
    }
    if !acc.saw_done && acc.done_reason.is_none() {
        return Err(SubqError::StreamIncomplete);
    }
    Ok(())
}

async fn handle_sse_line<F, Fut>(
    line: &[u8],
    acc: &mut ChatStreamAccumulator,
    on_frame: &mut F,
) -> Result<bool, SubqError>
where
    F: FnMut(ModelBackendChatFrame) -> Fut,
    Fut: Future<Output = eyre::Result<()>>,
{
    let Some(data) = line.strip_prefix(b"data:") else {
        return Ok(false);
    };
    let data = data.trim_ascii();
    if data == b"[DONE]" {
        return Ok(true);
    }
    if data.is_empty() {
        return Ok(false);
    }
    let chunk: Value = facet_json::from_slice(data)
        .map_err(|error| SubqError::Parse(format!("invalid SSE event: {error}")))?;
    if let Some(frame) = acc.ingest_chunk(&chunk, true)? {
        acc.emitted_delta = true;
        emit_frame(on_frame, frame).await?;
    }
    Ok(false)
}

async fn read_json_response<F, Fut>(
    response: Response,
    acc: &mut ChatStreamAccumulator,
    on_frame: &mut F,
) -> Result<(), SubqError>
where
    F: FnMut(ModelBackendChatFrame) -> Fut,
    Fut: Future<Output = eyre::Result<()>>,
{
    let bytes = response.bytes().await?;
    let data: Value = facet_json::from_slice(&bytes)
        .map_err(|error| SubqError::Parse(format!("invalid completion JSON: {error}")))?;
    if let Some(frame) = acc.ingest_chunk(&data, false)? {
        acc.emitted_delta = true;
        emit_frame(on_frame, frame).await?;
    }
    Ok(())
}

impl SavantClient {
    fn estimate_chat_input_tokens(&self, request: &ModelBackendChatRequest) -> usize {
        let counter = self.counter.read().unwrap_or_else(PoisonError::into_inner);
        let message_tokens: usize = request
            .messages
            .iter()
            .map(|message| {
                let call_tokens: usize = message
                    .tool_calls
                    .iter()
                    .map(|call| counter.count(&call.name) + counter.count(&call.arguments_json) + 8)
                    .sum();
                counter.count(&message.content) + call_tokens + 8
            })
            .sum();
        let tool_tokens: usize = request
            .tools
            .iter()
            .map(|tool| {
                counter.count(&tool.name)
                    + counter.count(&tool.description)
                    + counter.count(&tool.parameters_json)
                    + 12
            })
            .sum();
        (message_tokens + tool_tokens).max(1)
    }

    async fn send_chat_once<F, Fut>(
        &self,
        payload: &Value,
        attempts: usize,
        estimate: usize,
        c: &CancellationScope,
        acc: &mut ChatStreamAccumulator,
        on_frame: &mut F,
    ) -> Result<(), SubqError>
    where
        F: FnMut(ModelBackendChatFrame) -> Fut,
        Fut: Future<Output = eyre::Result<()>>,
    {
        let _guard = self.gate.acquire(estimate, c).await?;
        let _slot = self
            .concurrency
            .acquire()
            .await
            .map_err(|_error| SubqError::Cancelled)?;
        http::wait_for_cooldown(&self.cooldown_until).await;
        let url = format!(
            "{}/chat/completions",
            self.config.base_url.trim_end_matches('/')
        );
        let requested_stream = payload
            .as_object()
            .is_some_and(|obj| obj.get("stream").is_some());
        let response = http::post(
            &self.http,
            &url,
            &self.auth,
            payload,
            attempts,
            &self.cooldown_until,
        )
        .await?;
        let is_sse = requested_stream
            && response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_none_or(|ct| !ct.to_ascii_lowercase().contains("application/json"));
        if is_sse {
            read_sse_response(response, acc, on_frame).await
        } else {
            read_json_response(response, acc, on_frame).await
        }
    }

    /// Execute one OpenAI-compatible SubQ chat completion turn and emit CTMP frames.
    ///
    /// Streams `ModelBackendChatFrame::Delta` events as SSE chunks arrive (falling back to a
    /// single delta + done pair when the endpoint rejects streaming), and emits a final
    /// `ModelBackendChatFrame::Done` frame carrying the complete assistant message, tool calls,
    /// finish reason, and token usage.
    ///
    /// # Errors
    /// Returns authentication, validation, pacing, transport, parsing, cancellation, or
    /// frame-delivery failures.
    pub async fn chat_stream<F, Fut>(
        &self,
        request: &ModelBackendChatRequest,
        max_context_tokens: u64,
        loaded_context_tokens: Option<u64>,
        c: &CancellationScope,
        mut on_frame: F,
    ) -> Result<(), SubqError>
    where
        F: FnMut(ModelBackendChatFrame) -> Fut,
        Fut: Future<Output = eyre::Result<()>>,
    {
        c.bail_if_cancelled()?;
        self.auth
            .require_api_key(AuthSessionStore::now_unix_ms())
            .await?;
        let stream = !self.streaming_rejected.load(Ordering::Relaxed);
        let mut payload = build_chat_payload(request, stream)?;
        let estimate = self.estimate_chat_input_tokens(request);
        let (reservation, _waited) = self.pacer.acquire(estimate, c).await?;
        let started = Instant::now();

        let outcome = tokio::select! {
            biased;
            () = c.cancelled() => Err(SubqError::Cancelled),
            result = async {
                let mut retry = SavantRetry::default();
                let mut total_attempts = 0;
                loop {
                    total_attempts += 1;
                    let mut acc = ChatStreamAccumulator::default();
                    let error = match self
                        .send_chat_once(
                            &payload,
                            total_attempts,
                            estimate,
                            c,
                            &mut acc,
                            &mut on_frame,
                        )
                        .await
                    {
                        Ok(()) => {
                            let (done, prompt_tokens) = acc.into_done_frame(
                                started,
                                max_context_tokens,
                                loaded_context_tokens,
                            );
                            emit_frame(&mut on_frame, done).await?;
                            return Ok(prompt_tokens);
                        }
                        Err(error) => error,
                    };
                    if acc.emitted_delta {
                        return Err(error);
                    }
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
                    tracing::debug!(
                        attempts = total_attempts,
                        ?delay,
                        %error,
                        "retrying Savant chat request"
                    );
                    sleep(delay).await;
                }
            } => result,
        };

        let actual = outcome.as_ref().copied().unwrap_or(0);
        self.pacer
            .settle(reservation, if actual == 0 { estimate } else { actual });
        let _prompt_tokens = outcome?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_encodes_messages_and_openai_tools() -> eyre::Result<()> {
        let request = ModelBackendChatRequest {
            model: "subq-savant-1.4".into(),
            messages: vec![
                ModelBackendMessage {
                    role: ModelBackendRole::System,
                    content: "You are concise.".into(),
                    thinking: None,
                    tool_calls: vec![],
                    tool_call_id: None,
                    tool_name: None,
                    images_base64: vec![],
                },
                ModelBackendMessage {
                    role: ModelBackendRole::Assistant,
                    content: String::new(),
                    thinking: None,
                    tool_calls: vec![ModelBackendToolCall {
                        id: Some("call_1".into()),
                        name: "cloud_terrastodon_shell".into(),
                        arguments_json: r#"{"command":"help"}"#.into(),
                    }],
                    tool_call_id: None,
                    tool_name: None,
                    images_base64: vec![],
                },
                ModelBackendMessage {
                    role: ModelBackendRole::Tool,
                    content: "ok".into(),
                    thinking: None,
                    tool_calls: vec![],
                    tool_call_id: Some("call_1".into()),
                    tool_name: Some("cloud_terrastodon_shell".into()),
                    images_base64: vec![],
                },
            ],
            tools: vec![ModelBackendToolDefinition {
                name: "cloud_terrastodon_shell".into(),
                description: "Run one CT shell pipeline".into(),
                parameters_json: r#"{"type":"object","properties":{"command":{"type":"string"}}}"#
                    .into(),
            }],
            context_tokens: Some(4_000_000),
        };
        let payload = build_chat_payload(&request, true)?;
        assert_eq!(
            field(&payload, "model").and_then(string),
            Some("subq-savant-1.4")
        );
        assert_eq!(
            field(&payload, "stream").and_then(Value::as_bool),
            Some(true)
        );
        let tools = field(&payload, "tools")
            .and_then(Value::as_array)
            .expect("tools array");
        assert_eq!(tools.len(), 1);
        assert_eq!(field(&tools[0], "type").and_then(string), Some("function"));
        let messages = field(&payload, "messages")
            .and_then(Value::as_array)
            .expect("messages array");
        assert_eq!(messages.len(), 3);
        assert!(field(&messages[1], "content").is_some_and(Value::is_null));
        assert_eq!(
            field(&messages[2], "tool_call_id").and_then(string),
            Some("call_1")
        );
        Ok(())
    }

    #[test]
    fn accumulator_merges_chunked_sse_tool_calls_and_reasoning() -> eyre::Result<()> {
        let mut acc = ChatStreamAccumulator::default();
        let chunks = [
            r#"{"choices":[{"index":0,"delta":{"reasoning":"plan..."}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"content":"Running tool."}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_9","type":"function","function":{"name":"shell","arguments":"{\"cmd\":"}}]}}]}"#,
            r#"{"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"status\"}"}}]},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":420,"completion_tokens":37}}"#,
        ];
        let mut deltas = Vec::new();
        for raw in chunks {
            let chunk: Value = facet_json::from_str(raw)?;
            if let Some(frame) = acc.ingest_chunk(&chunk, true)? {
                deltas.push(frame);
            }
        }
        assert_eq!(deltas.len(), 2);
        let (done, prompt_tokens) = acc.into_done_frame(Instant::now(), 4_000_000, Some(3_200_000));
        assert_eq!(prompt_tokens, 420);
        let ModelBackendChatFrame::Done {
            message,
            done_reason,
            usage,
        } = done
        else {
            panic!("expected done frame");
        };
        assert_eq!(message.content, "Running tool.");
        assert_eq!(message.thinking.as_deref(), Some("plan..."));
        assert_eq!(done_reason.as_deref(), Some("tool_calls"));
        assert_eq!(message.tool_calls.len(), 1);
        assert_eq!(message.tool_calls[0].id.as_deref(), Some("call_9"));
        assert_eq!(message.tool_calls[0].name, "shell");
        assert_eq!(message.tool_calls[0].arguments_json, r#"{"cmd":"status"}"#);
        let usage = usage.expect("usage");
        assert_eq!(usage.prompt_tokens, Some(420));
        assert_eq!(usage.generated_tokens, Some(37));
        assert_eq!(usage.model_maximum_context, Some(4_000_000));
        assert_eq!(usage.loaded_context, Some(3_200_000));
        Ok(())
    }
}
