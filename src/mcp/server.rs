use super::McpState;
use super::json_rpc;
use super::json_rpc::JsonRpcError;
use super::json_rpc::JsonRpcRequest;
use super::json_rpc::JsonRpcResponse;
use super::resources;
use super::tool_dispatch;
use super::tool_registry;
use crate::build_version_info::BuildVersionInfo;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use futures_util::FutureExt;
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use teamy_cancellation::CancellationError;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use tokio::io::AsyncBufRead;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWrite;
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio::time::sleep_until;
use tokio::time::timeout;

const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// One stdio connection. Only the connection loop owns the output stream.
#[derive(Debug)]
pub struct McpServer {
    state: Arc<McpState>,
    pending: HashMap<Value, CancellationToken>,
    completed: mpsc::Sender<JsonRpcResponse>,
}

impl McpServer {
    /// Read newline-delimited requests and allow two seconds for replies at EOF.
    ///
    /// # Errors
    /// Returns transport I/O and response serialization failures.
    pub async fn serve(
        state: Arc<McpState>,
        reader: impl AsyncBufRead + Unpin,
        writer: impl AsyncWrite + Send + Unpin + 'static,
        cancellation: &CancellationScope,
    ) -> eyre::Result<()> {
        Self::serve_with_eof_grace(state, reader, writer, cancellation, SHUTDOWN_GRACE).await
    }

    /// After EOF, drain replies for the supplied grace period before cancelling workers.
    ///
    /// # Errors
    /// Returns transport I/O and response serialization failures.
    pub async fn serve_with_eof_grace(
        state: Arc<McpState>,
        mut reader: impl AsyncBufRead + Unpin,
        mut writer: impl AsyncWrite + Send + Unpin + 'static,
        cancellation: &CancellationScope,
        eof_grace: Duration,
    ) -> eyre::Result<()> {
        let (completed, mut replies) = mpsc::channel(16);
        let mut server = Self {
            state,
            pending: HashMap::new(),
            completed,
        };
        let mut line = Vec::new();
        let mut reading = true;
        let mut eof_deadline = None;
        while reading || !server.pending.is_empty() {
            let mut shutdown = pin!(Self::shutdown_requested(cancellation, eof_deadline));
            let reply = tokio::select! {
                biased;
                () = &mut shutdown => break,
                Some(reply) = replies.recv() => {
                    let token = server.pending.remove(&reply.id);
                    // MCP cancellation is a notification. A cancelled call needs
                    // no reply, but its worker must finish before we forget it.
                    if token.is_some_and(|token| token.is_cancelled()) {
                        continue;
                    }
                    reply
                }
                count = reader.read_until(b'\n', &mut line), if reading => {
                    if count? == 0 {
                        reading = false;
                        if !server.pending.is_empty() {
                            eof_deadline = Some(Instant::now() + eof_grace);
                        }
                        continue;
                    }
                    if line.trim_ascii().is_empty() {
                        line.clear();
                        continue;
                    }
                    // read_until preserves a partial line across select! polls.
                    let request = JsonRpcRequest::parse(&line);
                    line.clear();
                    match request {
                        Ok(request) => {
                            let Some(reply) = server.accept(request, cancellation) else {
                                continue;
                            };
                            reply
                        }
                        Err(error) => error,
                    }
                }
            };
            // The same deadline also bounds a stalled stdout while draining.
            tokio::select! {
                biased;
                () = shutdown => break,
                result = reply.write_to(&mut writer) => result?,
            }
        }
        if !server.pending.is_empty() {
            server
                .cancel_and_drain(&mut replies, eof_grace.min(SHUTDOWN_GRACE))
                .await;
        }
        Ok(())
    }

    async fn shutdown_requested(cancellation: &CancellationScope, eof_deadline: Option<Instant>) {
        if let Some(deadline) = eof_deadline {
            tokio::select! {
                () = cancellation.cancelled() => {}
                () = sleep_until(deadline) => {}
            }
        } else {
            cancellation.cancelled().await;
        }
    }

    async fn cancel_and_drain(
        &mut self,
        replies: &mut mpsc::Receiver<JsonRpcResponse>,
        grace: Duration,
    ) {
        for token in self.pending.values() {
            token.request_cancel("MCP stdin closed");
        }
        // A reply acknowledges that the worker has released its session lock.
        let drain = async {
            while !self.pending.is_empty() {
                let Some(reply) = replies.recv().await else {
                    break;
                };
                self.pending.remove(&reply.id);
            }
        };
        if timeout(grace, drain).await.is_err() {
            tracing::warn!(
                pending = self.pending.len(),
                "MCP workers still exiting after cancellation"
            );
        }
    }

    fn accept(
        &mut self,
        request: JsonRpcRequest,
        cancellation: &CancellationScope,
    ) -> Option<JsonRpcResponse> {
        let Some(id) = request.id else {
            // notifications/initialized and unrecognized notifications are silent.
            if request.method == "notifications/cancelled"
                && let Some(params) = request.params.as_object()
                && let Some(id) = params.get("requestId").filter(|id| json_rpc::valid_id(id))
                && let Some(token) = self.pending.get(id)
            {
                token.request_cancel("MCP request cancelled by client");
            }
            return None;
        };
        if self.pending.contains_key(&id) {
            return Some(JsonRpcResponse::error(id, JsonRpcError::INVALID_REQUEST));
        }
        let Some(params) = request.params.as_object() else {
            return Some(JsonRpcResponse::error(id, JsonRpcError::INVALID_PARAMS));
        };
        let result = match request.method.as_str() {
            "initialize" => Self::initialize(params),
            "ping" => Ok(value!({})),
            "tools/list" => Ok(tool_registry::list()),
            "resources/list" => Ok(resources::list()),
            "tools/call" | "resources/read" => {
                let state = Arc::clone(&self.state);
                // Cooperate with cancellation while a blocking session mutation
                // owns its lock. Dropping its future would release the lock early.
                let (token, operation) =
                    cancellation.with_async_child_scope(move |scope| async move {
                        Ok::<_, CancellationError>(
                            Self::dispatch(&state, &request.method, &request.params, &scope).await,
                        )
                    });
                self.pending.insert(id.clone(), token);
                let completed = self.completed.clone();
                tokio::spawn(async move {
                    let result = match AssertUnwindSafe(operation).catch_unwind().await {
                        Ok(Ok(result)) => result,
                        Ok(Err(error)) => {
                            tracing::debug!(%error, "MCP worker exited via cancellation scope");
                            Err(JsonRpcError::INTERNAL)
                        }
                        Err(panic_payload) => {
                            let message = panic_payload
                                .downcast_ref::<&str>()
                                .copied()
                                .or_else(|| {
                                    panic_payload.downcast_ref::<String>().map(String::as_str)
                                })
                                .unwrap_or("non-string panic payload");
                            tracing::error!(panic = message, "MCP worker panicked");
                            Err(JsonRpcError::INTERNAL)
                        }
                    };
                    // An I/O failure may have closed the connection already.
                    let _ = completed.send(JsonRpcResponse { id, result }).await;
                });
                return None;
            }
            _ => Err(JsonRpcError::METHOD_NOT_FOUND),
        };
        Some(JsonRpcResponse { id, result })
    }

    fn initialize(params: &VObject) -> Result<Value, JsonRpcError> {
        const INSTRUCTIONS: &str = concat!(
            "teamy-zerogrep manages stateful single- and multi-repo Repo-RAM sessions for SubQ Savant 1.5 and Snap 1.3. ",
            "Call zerogrep_login before using SubQ-backed analysis tools (session tools and local symbol/ast-grep matches work offline). ",
            "Every analysis call requires an explicit session_id or explicit absolute roots (never implicit CWD). ",
            "Use zerogrep_surgical_brief before grepping, zerogrep_verify_change before finishing edits, and zerogrep_session_add_root to grow warmed multi-repo sessions without busting the prefix cache."
        );
        let version = match json_rpc::string(params, "protocolVersion") {
            Some(version @ ("2024-11-05" | "2025-06-18" | "2025-11-25")) => version,
            None if params.contains_key("protocolVersion") => {
                return Err(JsonRpcError::INVALID_PARAMS);
            }
            _ => "2025-11-25",
        };
        Ok(value!({
            "protocolVersion": (version),
            "capabilities": {"tools": {}, "resources": {}},
            "serverInfo": {
                "name": (env!("CARGO_PKG_NAME")),
                "version": (BuildVersionInfo::mcp_server_version())
            },
            "instructions": (INSTRUCTIONS)
        }))
    }

    async fn dispatch(
        state: &McpState,
        method: &str,
        params: &Value,
        cancellation: &CancellationScope,
    ) -> Result<Value, JsonRpcError> {
        let params = params.as_object().ok_or(JsonRpcError::INVALID_PARAMS)?;
        if method == "resources/read" {
            let uri = json_rpc::string(params, "uri").ok_or(JsonRpcError::INVALID_PARAMS)?;
            if !matches!(
                uri,
                "zerogrep://sessions" | "zerogrep://auth" | "zerogrep://version"
            ) {
                return Err(JsonRpcError::RESOURCE_NOT_FOUND);
            }
            return resources::read(state, uri, cancellation)
                .await
                .map_err(|error| {
                    tracing::warn!(%error, uri, "MCP resources/read failed");
                    JsonRpcError::INTERNAL
                });
        }
        let name = json_rpc::string(params, "name").ok_or(JsonRpcError::INVALID_PARAMS)?;
        let tool = tool_registry::lookup(name).map_err(|_error| JsonRpcError::INVALID_PARAMS)?;
        let empty = value!({});
        let arguments = params
            .get("arguments")
            .filter(|value| !value.is_null())
            .unwrap_or(&empty);
        if !arguments.is_object() {
            return Err(JsonRpcError::INVALID_PARAMS);
        }
        Ok(tool_dispatch::call(state, tool, arguments, cancellation).await)
    }
}

impl Drop for McpServer {
    fn drop(&mut self) {
        // Also interrupt workers if a broken transport prevents an orderly drain.
        for token in self.pending.values() {
            token.request_cancel("MCP transport closed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::paths::AppHome;
    use crate::paths::CacheHome;
    use tempfile::TempDir;
    use tokio::io::AsyncReadExt;
    use tokio::io::duplex;

    fn state(temp: &TempDir) -> eyre::Result<Arc<McpState>> {
        Ok(Arc::new(McpState::new(
            AppHome(temp.path().join("app")),
            CacheHome(temp.path().join("cache")),
            None,
            &AppConfig::default(),
        )?))
    }

    #[test]
    fn initialize_negotiates_only_revisions_without_batch_support() {
        for (proposed, negotiated) in [
            ("2024-11-05", "2024-11-05"),
            ("2025-03-26", "2025-11-25"),
            ("2025-06-18", "2025-06-18"),
            ("2025-11-25", "2025-11-25"),
        ] {
            let params = value!({"protocolVersion":(proposed)});
            let result = McpServer::initialize(params.as_object().unwrap()).unwrap();
            assert_eq!(
                result.as_object().unwrap()["protocolVersion"],
                value!((negotiated))
            );
        }
    }

    #[tokio::test]
    async fn blank_lines_are_silent_and_null_params_mean_no_parameters() -> eyre::Result<()> {
        let temp = TempDir::new()?;
        let state = state(&temp)?;
        let input =
            b"\n \t\r\n{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":null}\n  \n";
        let (mut client, writer) = duplex(4096);
        CancellationToken::new()
            .with_async_scope(|scope| async move {
                McpServer::serve(state, input.as_slice(), writer, &scope).await
            })
            .await?;
        let mut frames = String::new();
        client.read_to_string(&mut frames).await?;
        assert_eq!(frames.lines().count(), 1);
        let response: Value = facet_json::from_str(&frames)?;
        assert_eq!(response, value!({"jsonrpc":"2.0","id":1,"result":{}}));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn eof_gives_queued_work_a_bounded_grace_then_waits_for_cancellation() -> eyre::Result<()>
    {
        use crate::domain::SessionId;
        use tokio::io::sink;

        let temp = TempDir::new()?;
        let state = state(&temp)?;
        let input = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zerogrep_session_status","arguments":{"session_id":"busy"}}}
"#;
        CancellationToken::new()
            .with_async_scope(|scope| async move {
                let _held = state.lock_session(&SessionId::new("busy")?, &scope).await?;
                let grace = Duration::from_millis(50);
                let started = Instant::now();
                let serve = McpServer::serve_with_eof_grace(
                    Arc::clone(&state),
                    input.as_slice(),
                    sink(),
                    &scope,
                    grace,
                );
                timeout(Duration::from_secs(1), serve).await??;
                assert!(started.elapsed() >= grace);
                assert_eq!(Arc::strong_count(&state), 1, "worker still running");
                eyre::Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn cancellation_matches_only_the_exact_id_and_eof_drains_siblings() -> eyre::Result<()> {
        let temp = TempDir::new()?;
        let state = state(&temp)?;
        let input = br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"zerogrep_auth_status"}}
{"jsonrpc":"2.0","id":"7","method":"tools/call","params":{"name":"zerogrep_auth_status"}}
{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}
"#;
        let (mut client, writer) = duplex(4096);
        CancellationToken::new()
            .with_async_scope(|scope| async move {
                McpServer::serve(state, input.as_slice(), writer, &scope).await
            })
            .await?;
        let mut frames = String::new();
        client.read_to_string(&mut frames).await?;
        assert!(frames.ends_with('\n'));
        assert_eq!(frames.lines().count(), 1);
        let response: Value = facet_json::from_str(&frames)?;
        let fields = response.as_object().unwrap();
        assert_eq!(fields["id"], value!("7"));
        assert!(fields.contains_key("result"));
        Ok(())
    }

    #[tokio::test]
    async fn parent_cancellation_wakes_an_idle_connection() -> eyre::Result<()> {
        use tokio::io::BufReader;
        use tokio::io::sink;

        let temp = TempDir::new()?;
        let state = state(&temp)?;
        let (_client, reader) = duplex(128);
        let token = CancellationToken::new();
        token
            .with_async_scope(|scope| async move {
                let server = McpServer::serve(state, BufReader::new(reader), sink(), &scope);
                let cancel = async {
                    scope.request_cancel("test shutdown");
                };
                let (result, ()) = tokio::join!(biased; server, cancel);
                result
            })
            .await
    }
}
