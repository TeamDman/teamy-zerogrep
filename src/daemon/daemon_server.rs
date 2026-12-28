use super::DAEMON_PROTOCOL_VERSION;
use super::DaemonClientFrame;
use super::DaemonDiscovery;
use super::DaemonError;
use super::DaemonErrorKind;
use super::DaemonLock;
use super::DaemonLogEvent;
use super::DaemonOperation;
use super::DaemonReply;
use super::DaemonServerFrame;
use super::DaemonState;
use super::DaemonStopReport;
use super::DaemonUiHost;
use super::constant_time_eq;
use super::read_frame;
use super::read_magic;
use super::write_frame;
use crate::activity::ActivitySource;
use crate::activity::DaemonActivityLink;
use crate::activity::RequestActivityHandle;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::activity::RequestPhase;
use crate::config::AppConfig;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use crate::subq::with_subq_progress_observer;
use eyre::WrapErr;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio::time::timeout;
use uuid::Uuid;

const HANDSHAKE_READ_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_DRAIN_GRACE: Duration = Duration::from_secs(5);

struct InFlightGuard {
    state: Arc<DaemonState>,
    drained: Arc<Notify>,
}

impl InFlightGuard {
    fn acquire(state: &Arc<DaemonState>, drained: &Arc<Notify>) -> Self {
        state.in_flight.fetch_add(1, Ordering::SeqCst);
        Self {
            state: Arc::clone(state),
            drained: Arc::clone(drained),
        }
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.state.in_flight.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.drained.notify_waiters();
        }
    }
}

/// Bound local TCP loopback daemon ready to accept authenticated `teamy-zerogrep` IPC calls.
#[derive(Debug)]
pub struct DaemonServer {
    listener: TcpListener,
    lock: DaemonLock,
    discovery: DaemonDiscovery,
    state: Arc<DaemonState>,
    auth_nonce: Arc<str>,
    shutdown: CancellationToken,
    drained: Arc<Notify>,
}

impl DaemonServer {
    /// Acquire the `AppHome` singleton lock, bind loopback TCP, optionally log in, and publish
    /// private discovery metadata in `AppHome/daemon.json`.
    ///
    /// # Errors
    /// Fails if another live daemon owns `AppHome`, startup login fails, loopback bind fails, or
    /// discovery publication fails.
    pub async fn bind(
        app_home: AppHome,
        cache_home: CacheHome,
        state_dir: Option<PathBuf>,
        config: &AppConfig,
        login_on_start: bool,
        cancellation: &CancellationScope,
    ) -> eyre::Result<Self> {
        cancellation.bail_if_cancelled()?;
        let Some(lock) = DaemonLock::try_acquire(&app_home)? else {
            eyre::bail!(
                "another teamy-zerogrep daemon is already running for {} (run `teamy-zerogrep daemon status` or `teamy-zerogrep daemon stop`)",
                app_home.display()
            );
        };

        let instance_id = Uuid::new_v4().to_string();
        let state = Arc::new(DaemonState::new(
            app_home.clone(),
            cache_home.clone(),
            state_dir.clone(),
            config,
            instance_id.clone(),
        )?);

        if login_on_start {
            state.login_now(cancellation).await?;
        }

        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .await
            .wrap_err("failed to bind local daemon TCP listener")?;
        let local_addr = listener
            .local_addr()
            .wrap_err("failed to inspect bound daemon address")?;
        state.set_endpoint(local_addr.to_string());

        let auth_nonce = DaemonDiscovery::generate_auth_nonce();
        let discovery = DaemonDiscovery::new(
            instance_id,
            local_addr,
            auth_nonce.clone(),
            state.started_at_unix_ms,
            cache_home.0,
            state_dir,
        )?;
        discovery.save(&app_home)?;

        tracing::info!(
            endpoint = %discovery.endpoint,
            pid = discovery.pid,
            instance_id = %discovery.instance_id,
            app_home = %app_home.display(),
            login_on_start,
            "teamy-zerogrep daemon listening on loopback"
        );

        Ok(Self {
            listener,
            lock,
            discovery,
            state,
            auth_nonce: Arc::from(auth_nonce),
            shutdown: CancellationToken::new(),
            drained: Arc::new(Notify::new()),
        })
    }

    #[must_use]
    pub fn discovery(&self) -> &DaemonDiscovery {
        &self.discovery
    }

    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.discovery.endpoint
    }

    #[must_use]
    pub fn state(&self) -> &Arc<DaemonState> {
        &self.state
    }

    #[must_use]
    pub fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// Attach a desktop UI / system tray host before starting [`Self::serve`].
    pub fn set_ui_host(&self, host: Option<Arc<dyn DaemonUiHost>>) {
        self.state.set_ui_host(host);
    }

    /// Serve connections until either `cancellation` fires or an authenticated `daemon stop` call
    /// requests shutdown, then drain active requests and remove `AppHome/daemon.json`.
    ///
    /// # Errors
    /// Reports unrecoverable listener or cleanup failures.
    pub async fn serve(self, cancellation: &CancellationScope) -> eyre::Result<()> {
        let Self {
            listener,
            lock,
            discovery,
            state,
            auth_nonce,
            shutdown,
            drained,
        } = self;

        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                () = cancellation.cancelled() => {
                    shutdown.request_cancel("daemon process cancelled");
                    break;
                }
                () = shutdown.cancelled() => {
                    break;
                }
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _peer)) => {
                            let state = Arc::clone(&state);
                            let auth_nonce = Arc::clone(&auth_nonce);
                            let shutdown = shutdown.clone();
                            let drained = Arc::clone(&drained);
                            let app_home = state.app_home.clone();
                            let instance_id = discovery.instance_id.clone();
                            connections.spawn(async move {
                                handle_connection(
                                    stream,
                                    state,
                                    auth_nonce,
                                    shutdown,
                                    drained,
                                    app_home,
                                    instance_id,
                                )
                                .await;
                            });
                        }
                        Err(error) => {
                            tracing::warn!(%error, "daemon listener accept error");
                        }
                    }
                }
            }
            while connections.try_join_next().is_some() {}
        }

        // Unpublish discovery immediately while still owning `DaemonLock`.
        if let Err(error) =
            DaemonDiscovery::remove_if_instance(&state.app_home, &discovery.instance_id)
        {
            tracing::warn!(%error, "failed to remove daemon discovery file during shutdown");
        }

        let drain_result = timeout(SHUTDOWN_DRAIN_GRACE, async {
            while let Some(joined) = connections.join_next().await {
                if let Err(error) = joined {
                    tracing::warn!(%error, "daemon connection task failed during drain");
                }
            }
        })
        .await;
        if drain_result.is_err() {
            tracing::warn!(
                remaining = connections.len(),
                "daemon connection tasks still active after shutdown grace period"
            );
            connections.abort_all();
        }

        drop(lock);
        tracing::info!(
            instance_id = %discovery.instance_id,
            "teamy-zerogrep daemon stopped cleanly"
        );
        Ok(())
    }
}

async fn read_authenticated_request(
    reader: &mut OwnedReadHalf,
    writer: &mut OwnedWriteHalf,
    expected_nonce: &str,
) -> Option<super::DaemonRequestEnvelope> {
    let handshake = timeout(HANDSHAKE_READ_TIMEOUT, async {
        read_magic(reader).await?;
        read_frame::<_, DaemonClientFrame>(reader).await
    })
    .await;

    let envelope = match handshake {
        Ok(Ok(Some(DaemonClientFrame::Request(envelope)))) => *envelope,
        Ok(Ok(Some(DaemonClientFrame::Cancel { .. }))) => {
            let _ = write_frame(
                writer,
                &DaemonServerFrame::Err(DaemonError::new(
                    DaemonErrorKind::InvalidRequest,
                    "expected request frame before cancel",
                )),
            )
            .await;
            return None;
        }
        Ok(Ok(None)) => return None,
        Ok(Err(error)) => {
            tracing::debug!(%error, "rejected malformed local daemon connection");
            return None;
        }
        Err(_) => {
            tracing::debug!("closed idle local daemon connection before request header");
            return None;
        }
    };

    if envelope.protocol_version != DAEMON_PROTOCOL_VERSION {
        let _ = write_frame(
            writer,
            &DaemonServerFrame::Err(DaemonError::new(
                DaemonErrorKind::ProtocolMismatch,
                format!(
                    "daemon protocol mismatch: client={}, daemon={DAEMON_PROTOCOL_VERSION}; run `teamy-zerogrep daemon stop` and restart the daemon",
                    envelope.protocol_version
                ),
            )),
        )
        .await;
        return None;
    }

    if !constant_time_eq(envelope.auth_nonce.as_bytes(), expected_nonce.as_bytes()) {
        tracing::warn!("rejected local daemon request with invalid auth nonce");
        let _ = write_frame(
            writer,
            &DaemonServerFrame::Err(DaemonError::new(
                DaemonErrorKind::Unauthorized,
                "invalid daemon authentication nonce",
            )),
        )
        .await;
        return None;
    }

    Some(envelope)
}

async fn handle_connection(
    stream: TcpStream,
    state: Arc<DaemonState>,
    expected_nonce: Arc<str>,
    shutdown: CancellationToken,
    drained: Arc<Notify>,
    app_home: AppHome,
    instance_id: String,
) {
    let (mut reader, mut writer) = stream.into_split();
    let Some(envelope) =
        read_authenticated_request(&mut reader, &mut writer, &expected_nonce).await
    else {
        return;
    };

    if matches!(envelope.operation, DaemonOperation::Stop) {
        handle_stop_request(
            &mut writer,
            &state,
            &shutdown,
            &drained,
            &app_home,
            &instance_id,
        )
        .await;
        return;
    }

    if shutdown.is_cancelled() {
        let _ = write_frame(
            &mut writer,
            &DaemonServerFrame::Err(DaemonError::new(
                DaemonErrorKind::ShuttingDown,
                "daemon is shutting down",
            )),
        )
        .await;
        return;
    }

    run_authenticated_request(reader, writer, state, shutdown, drained, envelope).await;
}

async fn run_authenticated_request(
    mut reader: OwnedReadHalf,
    mut writer: OwnedWriteHalf,
    state: Arc<DaemonState>,
    shutdown: CancellationToken,
    drained: Arc<Notify>,
    envelope: super::DaemonRequestEnvelope,
) {
    let in_flight_guard = (!matches!(
        envelope.operation,
        DaemonOperation::Status | DaemonOperation::Snapshot | DaemonOperation::ShowWindow { .. }
    ))
    .then(|| InFlightGuard::acquire(&state, &drained));
    let request_token = CancellationToken::new();
    let activity_handle = envelope.operation.tracks_activity().then(|| {
        let query_id = state.activity.begin(
            envelope.operation.label(),
            envelope.operation.session_id_hint(),
            envelope.operation.target_summary(),
            request_token.clone(),
        );
        let handle = RequestActivityHandle::start(
            Arc::clone(&state.activity_store),
            RequestActivityStart::for_daemon_operation(ActivitySource::Daemon, &envelope.operation),
            Some(DaemonActivityLink {
                tracker: Arc::clone(&state.activity),
                query_id,
            }),
        );
        state
            .activity
            .set_request_id(query_id, handle.request_id().to_owned());
        handle
    });
    let cancel_bridge = {
        let shutdown = shutdown.clone();
        let request_token = request_token.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = shutdown.cancelled() => {
                    request_token.request_cancel("daemon shutting down");
                }
                frame = read_frame::<_, DaemonClientFrame>(&mut reader) => {
                    match frame {
                        Ok(Some(DaemonClientFrame::Cancel { reason })) => {
                            request_token.request_cancel(reason);
                        }
                        Ok(None) => {
                            request_token.request_cancel("daemon client disconnected");
                        }
                        Ok(Some(DaemonClientFrame::Request(_))) => {
                            request_token.request_cancel("unexpected duplicate request frame");
                        }
                        Err(error) => {
                            tracing::debug!(%error, "daemon client read error; cancelling request");
                            request_token.request_cancel("daemon client connection lost");
                        }
                    }
                }
            }
        })
    };

    let (log_tx, mut log_rx) = mpsc::channel::<DaemonLogEvent>(64);
    let operation = envelope.operation;
    let auth_policy = envelope.auth_policy;
    let exec_state = Arc::clone(&state);
    let exec_token = request_token.clone();
    let progress_sink = activity_handle
        .as_ref()
        .map(RequestActivityHandle::progress_sink);
    let operation_handle = tokio::spawn(async move {
        let run = async move {
            exec_token
                .with_async_scope(|scope| async move {
                    exec_state
                        .execute(operation, auth_policy, &log_tx, &scope)
                        .await
                })
                .await
        };
        if let Some(sink) = progress_sink {
            with_subq_progress_observer(sink, run).await
        } else {
            run.await
        }
    });

    while let Some(log_event) = log_rx.recv().await {
        if let Err(error) = write_frame(&mut writer, &DaemonServerFrame::Log(log_event)).await {
            tracing::debug!(%error, "daemon client closed while receiving diagnostic log");
            request_token.request_cancel("daemon client write closed");
            break;
        }
    }

    let response_frame =
        finish_authenticated_request(operation_handle.await, &request_token, activity_handle);

    cancel_bridge.abort();
    // Release the in-flight slot before sending the terminal frame so a client that immediately
    // calls `daemon status` observes the completed count without racing server task cleanup.
    drop(in_flight_guard);
    if let Err(error) = write_frame(&mut writer, &response_frame).await {
        tracing::debug!(%error, "failed to deliver daemon response frame to client");
    }
}

fn finish_authenticated_request(
    outcome: Result<eyre::Result<DaemonReply>, tokio::task::JoinError>,
    request_token: &CancellationToken,
    activity_handle: Option<RequestActivityHandle>,
) -> DaemonServerFrame {
    match outcome {
        Ok(Ok(reply)) => {
            if let Some(handle) = activity_handle {
                handle.finish_ok(RequestCompletionSummary::from_daemon_reply(&reply));
            }
            DaemonServerFrame::Ok(Box::new(reply))
        }
        Ok(Err(error)) => {
            let daemon_error = DaemonError::from_report(&error);
            if let Some(handle) = activity_handle {
                let cancelled =
                    daemon_error.kind == DaemonErrorKind::Cancelled || request_token.is_cancelled();
                handle.finish_err(&error, cancelled);
            }
            DaemonServerFrame::Err(daemon_error)
        }
        Err(join_error) => {
            tracing::error!(%join_error, "daemon request worker task panicked");
            let message = format!("daemon request worker failed: {join_error}");
            if let Some(mut handle) = activity_handle {
                handle.finish_terminal(RequestPhase::Failed, Some(message.clone()));
            }
            DaemonServerFrame::Err(DaemonError::new(DaemonErrorKind::OperationFailed, message))
        }
    }
}

async fn handle_stop_request(
    writer: &mut OwnedWriteHalf,
    state: &Arc<DaemonState>,
    shutdown: &CancellationToken,
    drained: &Arc<Notify>,
    app_home: &AppHome,
    instance_id: &str,
) {
    let initial_in_flight = state.in_flight.load(Ordering::SeqCst);
    let _ = write_frame(
        writer,
        &DaemonServerFrame::Log(DaemonLogEvent::new(
            "info",
            "teamy_zerogrep::daemon",
            format!("stopping daemon ({initial_in_flight} in-flight request(s))"),
        )),
    )
    .await;

    // Remove discovery before signalling stop so no new clients discover this instance.
    if let Err(error) = DaemonDiscovery::remove_if_instance(app_home, instance_id) {
        tracing::warn!(%error, "failed to remove discovery file during stop RPC");
    }
    shutdown.request_cancel("daemon stop requested by client");

    let deadline = Instant::now() + SHUTDOWN_DRAIN_GRACE;
    while state.in_flight.load(Ordering::SeqCst) > 0 {
        let notified = drained.notified();
        if state.in_flight.load(Ordering::SeqCst) == 0 {
            break;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if timeout(remaining, notified).await.is_err() {
            break;
        }
    }

    let endpoint = state.endpoint();
    let remaining = state.in_flight.load(Ordering::SeqCst);
    let report = DaemonStopReport {
        stopped: true,
        was_running: true,
        stale_discovery_cleaned: false,
        pid: Some(std::process::id()),
        instance_id: Some(instance_id.to_owned()),
        endpoint,
        drained_requests: initial_in_flight.saturating_sub(remaining),
        note: if remaining == 0 {
            "Daemon stopped cleanly.".into()
        } else {
            format!("Daemon stopping; {remaining} in-flight request(s) still exiting.")
        },
    };
    let _ = write_frame(
        writer,
        &DaemonServerFrame::Ok(Box::new(DaemonReply::Stop(report))),
    )
    .await;
}
