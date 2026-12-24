use super::DAEMON_PROTOCOL_VERSION;
use super::DaemonAuthPolicy;
use super::DaemonClientFrame;
use super::DaemonDiscovery;
use super::DaemonError;
use super::DaemonErrorKind;
use super::DaemonLock;
use super::DaemonObservabilitySnapshot;
use super::DaemonOperation;
use super::DaemonReply;
use super::DaemonRequestEnvelope;
use super::DaemonServerFrame;
use super::DaemonShowReport;
use super::DaemonStatusReport;
use super::DaemonStopReport;
use super::read_frame;
use super::write_frame;
use super::write_magic;
use crate::paths::AppHome;
use crate::paths::CacheHome;
use eyre::WrapErr;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use tokio::net::TcpStream;
use tokio::time::timeout;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const CANCEL_ACK_TIMEOUT: Duration = Duration::from_secs(5);

/// Client connected to a live local `teamy-zerogrep` daemon over loopback TCP.
#[derive(Debug)]
pub struct DaemonClient {
    discovery: DaemonDiscovery,
    stream: TcpStream,
}

fn normalized_path(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn cache_homes_match(client_cache: &CacheHome, daemon_cache: &Path) -> bool {
    normalized_path(&client_cache.0) == normalized_path(daemon_cache)
}

/// Resolve an optional client `--state-dir` against the client's working directory before IPC.
///
/// A local daemon must never interpret a client-relative path against the daemon's own CWD.
///
/// # Errors
/// Propagates `std::env::current_dir()` failures when a relative path is supplied.
pub fn resolve_client_state_dir(state_dir: Option<PathBuf>) -> eyre::Result<Option<PathBuf>> {
    match state_dir {
        None => Ok(None),
        Some(path) if path.is_absolute() => Ok(Some(path)),
        Some(path) => Ok(Some(
            std::env::current_dir()
                .wrap_err("cannot resolve current working directory for --state-dir")?
                .join(path),
        )),
    }
}

impl DaemonClient {
    /// Discover and connect to a running daemon for `app_home` and `cache_home`.
    ///
    /// Returns `Ok(None)` when no daemon is running (cleaning stale discovery if the OS lock is
    /// free) or when the client explicitly targets a different `CacheHome` than the daemon.
    ///
    /// # Errors
    /// Returns an error when a live daemon is present but incompatible or unreachable.
    pub async fn try_connect(
        app_home: &AppHome,
        cache_home: &CacheHome,
    ) -> eyre::Result<Option<Self>> {
        let discovery = match DaemonDiscovery::load(app_home) {
            Ok(Some(discovery)) => discovery,
            Ok(None) => return Ok(None),
            Err(error) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    tracing::warn!(
                        %error,
                        "removed unreadable stale daemon discovery; falling back to direct execution"
                    );
                    return Ok(None);
                }
                return Err(error);
            }
        };

        if !cache_homes_match(cache_home, &discovery.cache_dir) {
            tracing::debug!(
                client_cache = %cache_home.display(),
                daemon_cache = %discovery.cache_dir.display(),
                "daemon uses a different CacheHome; running directly"
            );
            return Ok(None);
        }

        let addr = discovery.validate()?;
        if discovery.protocol_version != DAEMON_PROTOCOL_VERSION {
            if DaemonLock::cleanup_stale_discovery(app_home)? {
                tracing::debug!(
                    "removed stale daemon discovery with old protocol version; falling back to direct execution"
                );
                return Ok(None);
            }
            eyre::bail!(
                "running teamy-zerogrep daemon protocol version {} does not match CLI protocol version {DAEMON_PROTOCOL_VERSION}; run `teamy-zerogrep daemon stop` and restart the daemon",
                discovery.protocol_version
            );
        }

        match timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => Ok(Some(Self { discovery, stream })),
            Ok(Err(error)) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    tracing::debug!(
                        %error,
                        endpoint = %discovery.endpoint,
                        "cleaned stale daemon discovery after failed connect; falling back to direct execution"
                    );
                    return Ok(None);
                }
                Err(error).wrap_err_with(|| {
                    format!(
                        "daemon lock is active for {} but connecting to {} failed",
                        app_home.display(),
                        discovery.endpoint
                    )
                })
            }
            Err(_) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    tracing::debug!(
                        endpoint = %discovery.endpoint,
                        "cleaned stale daemon discovery after connect timeout; falling back to direct execution"
                    );
                    return Ok(None);
                }
                eyre::bail!(
                    "timed out connecting to active teamy-zerogrep daemon at {}",
                    discovery.endpoint
                );
            }
        }
    }

    async fn connect_for_control(
        app_home: &AppHome,
    ) -> eyre::Result<(Option<Self>, bool, Option<String>)> {
        let discovery = match DaemonDiscovery::load(app_home) {
            Ok(Some(discovery)) => discovery,
            Ok(None) => return Ok((None, false, None)),
            Err(error) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    return Ok((
                        None,
                        true,
                        Some(format!("Removed corrupt stale discovery file ({error}).")),
                    ));
                }
                return Err(error);
            }
        };

        let addr = discovery.validate()?;
        match timeout(CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(Ok(stream)) => Ok((Some(Self { discovery, stream }), false, None)),
            Ok(Err(error)) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    Ok((
                        None,
                        true,
                        Some(format!(
                            "Cleaned stale daemon discovery for {} (PID {} no longer listening: {error}).",
                            discovery.endpoint, discovery.pid
                        )),
                    ))
                } else {
                    Ok((
                        None,
                        false,
                        Some(format!(
                            "Daemon lock is held (PID {}), but {} could not be reached: {error}",
                            discovery.pid, discovery.endpoint
                        )),
                    ))
                }
            }
            Err(_) => {
                if DaemonLock::cleanup_stale_discovery(app_home)? {
                    Ok((
                        None,
                        true,
                        Some(format!(
                            "Cleaned stale daemon discovery for {} (connect timed out).",
                            discovery.endpoint
                        )),
                    ))
                } else {
                    Ok((
                        None,
                        false,
                        Some(format!(
                            "Daemon lock is held (PID {}), but connecting to {} timed out.",
                            discovery.pid, discovery.endpoint
                        )),
                    ))
                }
            }
        }
    }

    /// Inspect the local daemon in `app_home` without ever starting one.
    ///
    /// # Errors
    /// Reports unexpected filesystem or protocol errors.
    pub async fn status(
        app_home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonStatusReport> {
        let (client, stale_cleaned, note) = Self::connect_for_control(app_home).await?;
        let Some(client) = client else {
            return Ok(DaemonStatusReport {
                running: false,
                reachable: false,
                stale_discovery_cleaned: stale_cleaned,
                endpoint: None,
                pid: None,
                instance_id: None,
                protocol_version: None,
                started_at_unix_ms: None,
                uptime_ms: None,
                in_flight_requests: 0,
                app_home: app_home.0.clone(),
                cache_dir: None,
                state_dir: None,
                version: None,
                auth: None,
                warm_sessions: Vec::new(),
                note: note.unwrap_or_else(|| {
                    "No teamy-zerogrep daemon is running. Start one with `teamy-zerogrep daemon serve`."
                        .into()
                }),
            });
        };

        let discovery = client.discovery.clone();
        match client
            .call(
                DaemonOperation::Status,
                DaemonAuthPolicy::ExistingOnly,
                cancellation,
            )
            .await
        {
            Ok(DaemonReply::Status(report)) => Ok(*report),
            Ok(_) => Err(eyre::eyre!("unexpected daemon reply to status request")),
            Err(error) => Ok(DaemonStatusReport {
                running: true,
                reachable: false,
                stale_discovery_cleaned: false,
                endpoint: Some(discovery.endpoint),
                pid: Some(discovery.pid),
                instance_id: Some(discovery.instance_id),
                protocol_version: Some(discovery.protocol_version),
                started_at_unix_ms: Some(discovery.started_at_unix_ms),
                uptime_ms: None,
                in_flight_requests: 0,
                app_home: app_home.0.clone(),
                cache_dir: Some(discovery.cache_dir),
                state_dir: discovery.state_dir,
                version: Some(discovery.version),
                auth: None,
                warm_sessions: Vec::new(),
                note: format!("Daemon endpoint connected, but status RPC failed: {error}"),
            }),
        }
    }

    /// Gracefully stop the running local daemon for `app_home` or clean stale discovery metadata.
    ///
    /// # Errors
    /// Reports transport or RPC failures if a live daemon refuses or fails to stop.
    pub async fn stop(
        app_home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonStopReport> {
        let (client, stale_cleaned, note) = Self::connect_for_control(app_home).await?;
        let Some(client) = client else {
            return Ok(DaemonStopReport {
                stopped: !note
                    .as_deref()
                    .is_some_and(|text| text.starts_with("Daemon lock is held")),
                was_running: false,
                stale_discovery_cleaned: stale_cleaned,
                pid: None,
                instance_id: None,
                endpoint: None,
                drained_requests: 0,
                note: note.unwrap_or_else(|| "No teamy-zerogrep daemon is running.".into()),
            });
        };

        match client
            .call(
                DaemonOperation::Stop,
                DaemonAuthPolicy::ExistingOnly,
                cancellation,
            )
            .await?
        {
            DaemonReply::Stop(report) => Ok(report),
            _ => Err(eyre::eyre!("unexpected daemon reply to stop request")),
        }
    }

    /// Ask a running local daemon to open (or restore and focus) its native shell window.
    ///
    /// Returns `Ok(None)` when no daemon is running (after cleaning any stale discovery file).
    ///
    /// # Errors
    /// Fails if a live daemon lock is held but unreachable or if the daemon rejects the request.
    pub async fn try_show(
        app_home: &AppHome,
        route: Option<String>,
        cancellation: &CancellationScope,
    ) -> eyre::Result<Option<DaemonShowReport>> {
        let (client, _stale_cleaned, note) = Self::connect_for_control(app_home).await?;
        let Some(client) = client else {
            if let Some(note) = note
                && note.starts_with("Daemon lock is held")
            {
                eyre::bail!("{note}");
            }
            return Ok(None);
        };

        match client
            .call(
                DaemonOperation::ShowWindow { route },
                DaemonAuthPolicy::ExistingOnly,
                cancellation,
            )
            .await?
        {
            DaemonReply::Show(report) => Ok(Some(report)),
            _ => Err(eyre::eyre!("unexpected daemon reply to show request")),
        }
    }

    /// Ask the running local daemon to open (or restore and focus) its native shell window.
    ///
    /// # Errors
    /// Fails if no daemon is running or if the daemon rejects or fails to show the window.
    pub async fn show(
        app_home: &AppHome,
        route: Option<String>,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonShowReport> {
        Self::try_show(app_home, route, cancellation)
            .await?
            .ok_or_else(|| {
                eyre::eyre!(
                    "No teamy-zerogrep daemon is running. Start one with `teamy-zerogrep daemon serve`."
                )
            })
    }

    /// Fetch a live observability snapshot (active queries, recent queries, sessions, workspaces)
    /// from the running local daemon.
    ///
    /// # Errors
    /// Fails if no daemon is running or if the snapshot RPC fails.
    pub async fn snapshot(
        app_home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonObservabilitySnapshot> {
        let (client, _stale_cleaned, note) = Self::connect_for_control(app_home).await?;
        let Some(client) = client else {
            eyre::bail!(
                "{}",
                note.unwrap_or_else(|| {
                    "No teamy-zerogrep daemon is running. Start one with `teamy-zerogrep daemon serve`."
                        .to_owned()
                })
            );
        };

        match client
            .call(
                DaemonOperation::Snapshot,
                DaemonAuthPolicy::ExistingOnly,
                cancellation,
            )
            .await?
        {
            DaemonReply::Snapshot(snapshot) => Ok(*snapshot),
            _ => Err(eyre::eyre!("unexpected daemon reply to snapshot request")),
        }
    }

    /// Send one authenticated request, forwarding client cancellation and replaying daemon logs.
    ///
    /// # Errors
    /// Propagates transport errors, protocol errors, cancellation, or structured daemon errors.
    pub async fn call(
        self,
        operation: DaemonOperation,
        auth_policy: DaemonAuthPolicy,
        cancellation: &CancellationScope,
    ) -> eyre::Result<DaemonReply> {
        cancellation.bail_if_cancelled()?;
        let (mut reader, mut writer) = self.stream.into_split();
        write_magic(&mut writer).await?;
        write_frame(
            &mut writer,
            &DaemonClientFrame::Request(Box::new(DaemonRequestEnvelope {
                protocol_version: DAEMON_PROTOCOL_VERSION,
                auth_nonce: self.discovery.auth_nonce,
                auth_policy,
                operation,
            })),
        )
        .await?;

        let mut cancelled_sent = false;
        loop {
            let next_frame = if cancelled_sent {
                if let Ok(frame) = timeout(
                    CANCEL_ACK_TIMEOUT,
                    read_frame::<_, DaemonServerFrame>(&mut reader),
                )
                .await
                {
                    frame?
                } else {
                    cancellation.bail_if_cancelled()?;
                    eyre::bail!("timed out waiting for daemon cancellation acknowledgement");
                }
            } else {
                tokio::select! {
                    biased;
                    () = cancellation.cancelled() => {
                        cancelled_sent = true;
                        let reason = "client cancelled daemon request".to_owned();
                        if let Err(error) = write_frame(
                            &mut writer,
                            &DaemonClientFrame::Cancel { reason },
                        )
                        .await
                        {
                            tracing::debug!(%error, "failed to send cancel frame to daemon");
                            cancellation.bail_if_cancelled()?;
                        }
                        continue;
                    }
                    frame = read_frame::<_, DaemonServerFrame>(&mut reader) => frame?,
                }
            };

            match next_frame {
                Some(DaemonServerFrame::Log(event)) => event.emit_local(),
                Some(DaemonServerFrame::Ok(reply)) => return Ok(*reply),
                Some(DaemonServerFrame::Err(error)) => {
                    if error.kind == DaemonErrorKind::Cancelled && cancellation.is_cancelled() {
                        cancellation.bail_if_cancelled()?;
                    }
                    return Err(eyre::Report::new(error));
                }
                None => {
                    if cancelled_sent {
                        cancellation.bail_if_cancelled()?;
                    }
                    return Err(eyre::Report::new(DaemonError::new(
                        DaemonErrorKind::OperationFailed,
                        "daemon closed connection before sending a response",
                    )));
                }
            }
        }
    }
}
