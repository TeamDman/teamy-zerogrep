use facet_value::Value;
use facet_value::value;
use std::fs;
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::process::Child;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::config::CredentialCacheMode;
use teamy_zerogrep::config::CredentialProviderKind;
use teamy_zerogrep::credentials::AuthStatusReport;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::credentials::LeasedApiKey;
use teamy_zerogrep::credentials::SubqApiKey;
use teamy_zerogrep::credentials::SubqCredentialProvider;
use teamy_zerogrep::daemon::DAEMON_PROTOCOL_VERSION;
use teamy_zerogrep::daemon::DaemonAuthPolicy;
use teamy_zerogrep::daemon::DaemonClient;
use teamy_zerogrep::daemon::DaemonClientFrame;
use teamy_zerogrep::daemon::DaemonDiscovery;
use teamy_zerogrep::daemon::DaemonErrorKind;
use teamy_zerogrep::daemon::DaemonOperation;
use teamy_zerogrep::daemon::DaemonReply;
use teamy_zerogrep::daemon::DaemonRequestEnvelope;
use teamy_zerogrep::daemon::DaemonServer;
use teamy_zerogrep::daemon::DaemonServerFrame;
use teamy_zerogrep::daemon::DaemonShowReport;
use teamy_zerogrep::daemon::DaemonStatusReport;
use teamy_zerogrep::daemon::DaemonStopReport;
use teamy_zerogrep::daemon::DaemonUiHost;
use teamy_zerogrep::daemon::read_frame;
use teamy_zerogrep::daemon::write_frame;
use teamy_zerogrep::daemon::write_magic;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::ReasoningEffort;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::domain::SessionTarget;
use teamy_zerogrep::mcp::McpServer;
use teamy_zerogrep::mcp::McpState;
use teamy_zerogrep::operations::SessionReport;
use teamy_zerogrep::operations::WarmReport;
use teamy_zerogrep::operations::WarmRequest;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
use teamy_zerogrep::paths::AppHome;
use teamy_zerogrep::paths::CacheHome;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::duplex;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tokio::time::sleep;
use tokio::time::timeout;
use uuid::Uuid;

const TEST_KEY: &str = "daemon-test-secret-key-do-not-echo";
const WAIT: Duration = Duration::from_secs(15);

fn run_cli(home: &Path, cache: &Path, key: Option<&str>, args: &[&str]) -> eyre::Result<Output> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"));
    cmd.env(APP_HOME_ENV_VAR, home)
        .env(APP_CACHE_ENV_VAR, cache)
        .args(args);
    match key {
        Some(value) => {
            cmd.env("SUBQ_API_KEY", value);
        }
        None => {
            cmd.env_remove("SUBQ_API_KEY");
        }
    }
    Ok(cmd.output()?)
}

fn run_cli_json<T: facet::Facet<'static>>(
    home: &Path,
    cache: &Path,
    key: Option<&str>,
    args: &[&str],
) -> eyre::Result<T> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push("--output-format");
    full.push("json");
    full.extend_from_slice(args);
    let output = run_cli(home, cache, key, &full)?;
    eyre::ensure!(
        output.status.success(),
        "CLI {full:?} failed ({:?}):\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(!stdout.contains(TEST_KEY), "secret leaked to stdout");
    Ok(facet_json::from_str(&stdout)?)
}

fn spawn_daemon_process(
    home: &Path,
    cache: &Path,
    key: Option<&str>,
    extra_args: &[&str],
) -> eyre::Result<Child> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"));
    cmd.env(APP_HOME_ENV_VAR, home)
        .env(APP_CACHE_ENV_VAR, cache)
        .args(["daemon", "serve", "--no-tray"])
        .args(extra_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match key {
        Some(value) => {
            cmd.env("SUBQ_API_KEY", value);
        }
        None => {
            cmd.env_remove("SUBQ_API_KEY");
        }
    }
    Ok(cmd.spawn()?)
}

async fn wait_for_daemon_ready(home: &Path, cache: &Path) -> eyre::Result<DaemonStatusReport> {
    let deadline = Instant::now() + WAIT;
    loop {
        let status: DaemonStatusReport = run_cli_json(home, cache, None, &["daemon", "status"])?;
        if status.running && status.reachable {
            return Ok(status);
        }
        eyre::ensure!(
            Instant::now() < deadline,
            "daemon did not become ready in time: {status:?}"
        );
        sleep(Duration::from_millis(50)).await;
    }
}

async fn setup_mock_subq(home: &AppHome) -> eyre::Result<TcpListener> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
    let mut config = AppConfig::default();
    config.values.subq_base_url = format!("http://{}/v1", listener.local_addr()?);
    config.save(home)?;
    Ok(listener)
}

async fn read_http_request(socket: &mut TcpStream) -> eyre::Result<String> {
    let mut raw = Vec::new();
    let mut buf = [0_u8; 4096];
    let header_end = loop {
        let count = socket.read(&mut buf).await?;
        eyre::ensure!(count > 0, "unexpected EOF reading HTTP headers");
        raw.extend_from_slice(&buf[..count]);
        if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let content_len = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_len {
        let count = socket.read(&mut buf).await?;
        eyre::ensure!(count > 0, "unexpected EOF reading HTTP body");
        raw.extend_from_slice(&buf[..count]);
    }
    Ok(headers)
}

async fn reply_warm_ack(socket: &mut TcpStream) -> eyre::Result<()> {
    let body = facet_json::to_string(&value!({
        "choices": [{
            "index": 0,
            "finish_reason": "stop",
            "message": { "role": "assistant", "content": "{\"ok\":true}" }
        }],
        "usage": {
            "prompt_tokens": 200,
            "completion_tokens": 8,
            "prompt_tokens_details": { "cached_tokens": 150 }
        }
    }))?;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    socket.flush().await?;
    Ok(())
}

#[tokio::test]
async fn daemon_startup_status_duplicate_rejection_and_graceful_stop() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home_path = temp.path().join("home");
    let cache_path = temp.path().join("cache");
    let home = AppHome(home_path.clone());

    let before: DaemonStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["daemon", "status"])?;
    assert!(!before.running);
    assert!(!before.reachable);

    let mut daemon = spawn_daemon_process(&home_path, &cache_path, None, &[])?;
    let status = wait_for_daemon_ready(&home_path, &cache_path).await?;
    assert!(status.running);
    assert!(status.reachable);
    assert_eq!(status.pid, Some(daemon.id()));
    assert_eq!(status.protocol_version, Some(DAEMON_PROTOCOL_VERSION));
    assert_eq!(
        status.version.as_ref().map(|v| v.package_version.as_str()),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(status.in_flight_requests, 0);
    assert_eq!(status.auth.as_ref().map(|a| a.logged_in), Some(false));

    let discovery = DaemonDiscovery::load(&home)?.expect("daemon.json must exist");
    let status_raw = facet_json::to_string(&status)?;
    assert!(
        !status_raw.contains(&discovery.auth_nonce),
        "daemon status must never expose auth_nonce"
    );

    // Starting a second daemon in the same AppHome must fail without clobbering daemon.json.
    let duplicate = run_cli(&home_path, &cache_path, None, &["daemon", "serve"])?;
    assert!(!duplicate.status.success());
    let dup_stderr = String::from_utf8_lossy(&duplicate.stderr);
    assert!(
        dup_stderr.contains("already running"),
        "expected already-running diagnostic, got: {dup_stderr}"
    );
    assert_eq!(
        DaemonDiscovery::load(&home)?
            .expect("original discovery must remain")
            .instance_id,
        discovery.instance_id
    );

    let stop: DaemonStopReport = run_cli_json(&home_path, &cache_path, None, &["daemon", "stop"])?;
    assert!(stop.stopped);
    assert!(stop.was_running);
    assert_eq!(stop.pid, Some(daemon.id()));

    let exit = spawn_blocking(move || daemon.wait()).await??;
    assert!(exit.success(), "daemon should exit 0 after stop: {exit:?}");
    assert!(!DaemonDiscovery::path(&home).exists());

    let after: DaemonStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["daemon", "status"])?;
    assert!(!after.running);
    assert!(!after.reachable);
    Ok(())
}

#[tokio::test]
async fn round_trip_cli_forwarding_auth_persistence_and_direct_fallback() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home_path = temp.path().join("home");
    let cache_path = temp.path().join("cache");
    let repo_path = temp.path().join("repo");
    fs::create_dir_all(&repo_path)?;
    fs::write(repo_path.join("lib.rs"), "pub fn answer() -> u32 { 42 }\n")?;

    let home = AppHome(home_path.clone());
    let mock = setup_mock_subq(&home).await?;

    let mut daemon = spawn_daemon_process(&home_path, &cache_path, Some(TEST_KEY), &[])?;
    let _ = wait_for_daemon_ready(&home_path, &cache_path).await?;

    // Auth login in one CLI process persists in the daemon for subsequent CLI invocations.
    let initial_auth: AuthStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["auth", "status"])?;
    assert!(!initial_auth.logged_in);

    let logged_in: AuthStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["auth", "login"])?;
    assert!(logged_in.logged_in);

    let persisted_auth: AuthStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["auth", "status"])?;
    assert!(persisted_auth.logged_in);

    // Create session through the daemon.
    let repo_arg = repo_path.display().to_string();
    let created: SessionReport = run_cli_json(
        &home_path,
        &cache_path,
        None,
        &["session", "create", "--id", "proj", "--root", &repo_arg],
    )?;
    assert_eq!(
        created.status.as_ref().map(|s| s.session_id.as_str()),
        Some("proj")
    );

    // Warm through the daemon WITHOUT --login and WITHOUT SUBQ_API_KEY in the client env.
    let mock_task = tokio::spawn(async move {
        let (mut socket, _) = mock.accept().await?;
        let headers = read_http_request(&mut socket).await?;
        eyre::ensure!(
            headers.contains(&format!("authorization: Bearer {TEST_KEY}"))
                || headers.contains(&format!("Authorization: Bearer {TEST_KEY}")),
            "daemon must send its held credential to SubQ: {headers}"
        );
        reply_warm_ack(&mut socket).await?;
        eyre::Ok(())
    });

    let home_for_warm = home_path.clone();
    let cache_for_warm = cache_path.clone();
    let warm: WarmReport = spawn_blocking(move || {
        run_cli_json(
            &home_for_warm,
            &cache_for_warm,
            None,
            &["warm", "--session", "proj"],
        )
    })
    .await??;
    timeout(WAIT, mock_task).await???;
    assert!(warm.status.warmed);
    assert_eq!(warm.status.calls, 1);

    // Daemon status exposes the tracked warmed session.
    let status: DaemonStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["daemon", "status"])?;
    assert_eq!(status.warm_sessions.len(), 1);
    assert_eq!(status.warm_sessions[0].session_id.as_str(), "proj");
    assert!(status.warm_sessions[0].warmed);

    // Explicit logout must stick and must NOT silently fall back or re-authenticate.
    let logged_out: AuthStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["auth", "logout"])?;
    assert!(!logged_out.logged_in);

    let rejected = run_cli(
        &home_path,
        &cache_path,
        None,
        &["warm", "--session", "proj"],
    )?;
    assert!(!rejected.status.success());
    let rejected_stderr = String::from_utf8_lossy(&rejected.stderr);
    assert!(
        rejected_stderr.contains("Not logged in"),
        "expected NotLoggedIn after logout, got: {rejected_stderr}"
    );

    // --direct (and its --no-daemon alias) bypasses the running daemon cleanly.
    let direct_list: SessionReport = run_cli_json(
        &home_path,
        &cache_path,
        None,
        &["--direct", "session", "list"],
    )?;
    assert_eq!(direct_list.sessions.len(), 1);
    assert_eq!(direct_list.sessions[0].as_str(), "proj");

    // Stop daemon and verify transparent fallback to direct execution.
    let stop: DaemonStopReport = run_cli_json(&home_path, &cache_path, None, &["daemon", "stop"])?;
    assert!(stop.stopped);
    let exit = spawn_blocking(move || daemon.wait()).await??;
    assert!(exit.success());

    let fallback_list: SessionReport =
        run_cli_json(&home_path, &cache_path, None, &["session", "list"])?;
    assert_eq!(fallback_list.sessions.len(), 1);
    assert_eq!(fallback_list.sessions[0].as_str(), "proj");
    Ok(())
}

#[tokio::test]
async fn stale_discovery_cleanup_on_status_stop_and_transparent_fallback() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home_path = temp.path().join("home");
    let cache_path = temp.path().join("cache");
    let home = AppHome(home_path.clone());

    // Allocate and drop a listener to obtain a closed loopback port.
    let closed_addr = {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        listener.local_addr()?
    };

    let write_stale = || -> eyre::Result<()> {
        let stale = DaemonDiscovery::new(
            Uuid::new_v4().to_string(),
            closed_addr,
            DaemonDiscovery::generate_auth_nonce(),
            1_700_000_000_000,
            cache_path.clone(),
            None,
        )?;
        stale.save(&home)
    };

    // 1) `daemon status` detects stale discovery, cleans it, and reports not running.
    write_stale()?;
    let status: DaemonStatusReport =
        run_cli_json(&home_path, &cache_path, None, &["daemon", "status"])?;
    assert!(!status.running);
    assert!(status.stale_discovery_cleaned);
    assert!(!DaemonDiscovery::path(&home).exists());

    // 2) `daemon stop` cleans stale discovery cleanly.
    write_stale()?;
    let stop: DaemonStopReport = run_cli_json(&home_path, &cache_path, None, &["daemon", "stop"])?;
    assert!(stop.stopped);
    assert!(!stop.was_running);
    assert!(stop.stale_discovery_cleaned);
    assert!(!DaemonDiscovery::path(&home).exists());

    // 3) Regular CLI command cleans stale discovery and falls back to direct execution.
    write_stale()?;
    let sessions: SessionReport =
        run_cli_json(&home_path, &cache_path, None, &["session", "list"])?;
    assert_eq!(sessions.sessions.len(), 0);
    assert!(!DaemonDiscovery::path(&home).exists());
    Ok(())
}

#[tokio::test]
async fn daemon_rejects_bad_nonce_wrong_protocol_and_garbage_without_crashing() -> eyre::Result<()>
{
    let temp = tempfile::tempdir()?;
    let home = AppHome(temp.path().join("home"));
    let cache = CacheHome(temp.path().join("cache"));
    let token = CancellationToken::new();
    let server = token
        .with_async_scope(|scope| {
            let home = home.clone();
            let cache = cache.clone();
            async move {
                DaemonServer::bind(home, cache, None, &AppConfig::default(), false, &scope).await
            }
        })
        .await?;
    let addr: SocketAddr = server.endpoint().parse()?;
    let discovery = server.discovery().clone();

    let server_token = token.clone();
    let server_task = tokio::spawn(async move {
        server_token
            .with_async_scope(|scope| async move { server.serve(&scope).await })
            .await
    });

    // 1) Raw HTTP probe fails immediately on protocol magic.
    let mut raw = TcpStream::connect(addr).await?;
    raw.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await?;
    let mut response = [0_u8; 16];
    let count = timeout(WAIT, raw.read(&mut response)).await??;
    assert_eq!(count, 0);
    drop(raw);

    // 2) Wrong protocol version returns ProtocolMismatch.
    let mut wrong_proto = TcpStream::connect(addr).await?;
    write_magic(&mut wrong_proto).await?;
    write_frame(
        &mut wrong_proto,
        &DaemonClientFrame::Request(Box::new(DaemonRequestEnvelope {
            protocol_version: DAEMON_PROTOCOL_VERSION + 99,
            auth_nonce: discovery.auth_nonce.clone(),
            auth_policy: DaemonAuthPolicy::ExistingOnly,
            operation: DaemonOperation::Status,
        })),
    )
    .await?;
    let reply: Option<DaemonServerFrame> = read_frame(&mut wrong_proto).await?;
    assert!(matches!(
        reply,
        Some(DaemonServerFrame::Err(err)) if err.kind == DaemonErrorKind::ProtocolMismatch
    ));
    drop(wrong_proto);

    // 3) Invalid auth nonce returns Unauthorized.
    let mut bad_nonce = TcpStream::connect(addr).await?;
    write_magic(&mut bad_nonce).await?;
    write_frame(
        &mut bad_nonce,
        &DaemonClientFrame::Request(Box::new(DaemonRequestEnvelope {
            protocol_version: DAEMON_PROTOCOL_VERSION,
            auth_nonce: "0".repeat(64),
            auth_policy: DaemonAuthPolicy::ExistingOnly,
            operation: DaemonOperation::Status,
        })),
    )
    .await?;
    let reply: Option<DaemonServerFrame> = read_frame(&mut bad_nonce).await?;
    assert!(matches!(
        reply,
        Some(DaemonServerFrame::Err(err)) if err.kind == DaemonErrorKind::Unauthorized
    ));
    drop(bad_nonce);

    // 4) Legitimate status and stop still succeed cleanly.
    let status = token
        .with_async_scope(async |scope| DaemonClient::status(&home, &scope).await)
        .await?;
    assert!(status.running && status.reachable);

    let stop = token
        .with_async_scope(async |scope| DaemonClient::stop(&home, &scope).await)
        .await?;
    assert!(stop.stopped && stop.was_running);
    timeout(WAIT, server_task).await???;
    Ok(())
}

#[tokio::test]
async fn client_cancellation_cancels_remote_subq_call_and_keeps_daemon_healthy() -> eyre::Result<()>
{
    let temp = tempfile::tempdir()?;
    let home = AppHome(temp.path().join("home"));
    let cache = CacheHome(temp.path().join("cache"));
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "pub fn slow() {}\n")?;

    let mock = setup_mock_subq(&home).await?;
    let config = AppConfig::load(&home)?;

    let server_token = CancellationToken::new();
    let server = server_token
        .with_async_scope(|scope| {
            let home = home.clone();
            let cache = cache.clone();
            let config = config.clone();
            async move { DaemonServer::bind(home, cache, None, &config, false, &scope).await }
        })
        .await?;

    let server_task = tokio::spawn({
        let server_token = server_token.clone();
        async move {
            server_token
                .with_async_scope(|scope| async move { server.serve(&scope).await })
                .await
        }
    });

    // Inject an env login via client? Avoid mutating process env; instead test via DaemonState?
    // Wait: we have a local loopback server, and we can cancel during a live HTTP request if
    // SUBQ_API_KEY is present or by spawning a child daemon with SUBQ_API_KEY!
    // Drop the in-process daemon first and spawn a child daemon with isolated SUBQ_API_KEY so no
    // process-global env var is mutated in the test runner.
    let _ = server_token
        .with_async_scope(async |scope| DaemonClient::stop(&home, &scope).await)
        .await?;
    timeout(WAIT, server_task).await???;

    let mut daemon = spawn_daemon_process(&home.0, &cache.0, Some(TEST_KEY), &["--login"])?;
    let _ = wait_for_daemon_ready(&home.0, &cache.0).await?;

    let root = NamedRoot::parse_cli_spec(&repo.display().to_string(), RootRole::Peer)?;
    let warm_request = WarmRequest {
        target: SessionTarget::AdHoc(RootSet::new(vec![root])?),
        state_dir: None,
        effort: ReasoningEffort::Low,
    };

    let client = DaemonClient::try_connect(&home, &cache)
        .await?
        .expect("daemon should be reachable");
    let req_token = CancellationToken::new();
    let req_handle = tokio::spawn({
        let req_token = req_token.clone();
        async move {
            req_token
                .with_async_scope(|scope| async move {
                    client
                        .call(
                            DaemonOperation::Warm(warm_request),
                            DaemonAuthPolicy::ExistingOnly,
                            &scope,
                        )
                        .await
                })
                .await
        }
    });

    // Wait until the daemon opens the upstream SubQ HTTP request, then cancel the client request.
    let (mut upstream, _) = timeout(WAIT, mock.accept()).await??;
    let _headers = read_http_request(&mut upstream).await?;
    req_token.request_cancel("test cancels in-flight daemon request");

    let _ = timeout(WAIT, req_handle).await??.unwrap_err();

    // Verify the daemon promptly cancelled and dropped the upstream SubQ socket.
    let closed = timeout(WAIT, upstream.read(&mut [0_u8])).await?;
    match closed {
        Ok(0) => {}
        Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
        other => panic!("expected daemon to drop cancelled SubQ request, got {other:?}"),
    }

    // Daemon must remain healthy with zero stuck in-flight requests.
    let status = CancellationToken::new()
        .with_async_scope(async |scope| DaemonClient::status(&home, &scope).await)
        .await?;
    assert!(status.running && status.reachable);
    assert_eq!(status.in_flight_requests, 0);

    let stop = CancellationToken::new()
        .with_async_scope(async |scope| DaemonClient::stop(&home, &scope).await)
        .await?;
    assert!(stop.stopped);
    let exit = spawn_blocking(move || daemon.wait()).await??;
    assert!(exit.success());
    Ok(())
}

#[tokio::test]
async fn mcp_server_transparently_shares_running_daemon_auth_and_sessions() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = AppHome(temp.path().join("home"));
    let cache = CacheHome(temp.path().join("cache"));
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "pub fn shared() {}\n")?;

    let mock = setup_mock_subq(&home).await?;
    let config = AppConfig::load(&home)?;

    // Start a daemon logged in via its own isolated environment key.
    let mut daemon = spawn_daemon_process(&home.0, &cache.0, Some(TEST_KEY), &["--login"])?;
    let _ = wait_for_daemon_ready(&home.0, &cache.0).await?;

    // Start an MCP server in the same AppHome/CacheHome WITHOUT calling zerogrep_login.
    let state = Arc::new(McpState::new(home.clone(), cache.clone(), None, &config)?);
    let create_req = facet_json::to_string(&value!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "zerogrep_auth_status",
            "arguments": {}
        }
    }))?;
    let warm_req = facet_json::to_string(&value!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "zerogrep_warm",
            "arguments": {
                "roots": [(repo.display().to_string())]
            }
        }
    }))?;
    let input = format!("{create_req}\n{warm_req}\n");

    let mock_task = tokio::spawn(async move {
        let (mut socket, _) = mock.accept().await?;
        let _headers = read_http_request(&mut socket).await?;
        reply_warm_ack(&mut socket).await?;
        eyre::Ok(())
    });

    let (mut client_read, server_write) = duplex(64 * 1024);
    CancellationToken::new()
        .with_async_scope(|scope| async move {
            McpServer::serve(state, input.as_bytes(), server_write, &scope).await
        })
        .await?;
    timeout(WAIT, mock_task).await???;

    let mut raw = String::new();
    client_read.read_to_string(&mut raw).await?;
    let responses: Vec<Value> = raw
        .lines()
        .map(facet_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(responses.len(), 2);

    let auth_text = responses[0].as_object().unwrap()["result"]
        .as_object()
        .unwrap()["content"]
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()["text"]
        .as_string()
        .unwrap()
        .as_str();
    let auth_report: AuthStatusReport = facet_json::from_str(auth_text)?;
    assert!(
        auth_report.logged_in,
        "MCP server must see daemon's shared login"
    );

    let warm_result = responses[1].as_object().unwrap()["result"]
        .as_object()
        .unwrap();
    assert_eq!(warm_result["isError"], value!(false));
    let warm_text = warm_result["content"].as_array().unwrap()[0]
        .as_object()
        .unwrap()["text"]
        .as_string()
        .unwrap()
        .as_str();
    assert!(warm_text.contains("Warmed"), "{warm_text}");

    // Daemon status reflects the session warmed through MCP.
    let status = CancellationToken::new()
        .with_async_scope(async |scope| DaemonClient::status(&home, &scope).await)
        .await?;
    assert_eq!(status.warm_sessions.len(), 1);
    assert!(status.warm_sessions[0].warmed);

    let stop = CancellationToken::new()
        .with_async_scope(async |scope| DaemonClient::stop(&home, &scope).await)
        .await?;
    assert!(stop.stopped);
    let exit = spawn_blocking(move || daemon.wait()).await??;
    assert!(exit.success());
    Ok(())
}

#[derive(Debug, Default)]
struct MockUiHost {
    routes: Mutex<Vec<Option<String>>>,
}

impl DaemonUiHost for MockUiHost {
    fn show_window(&self, route: Option<String>) -> eyre::Result<DaemonShowReport> {
        let mut routes = self.routes.lock().unwrap();
        let first = routes.is_empty();
        routes.push(route.clone());
        Ok(DaemonShowReport {
            shown: true,
            launched_window: first,
            route,
            pid: Some(std::process::id()),
            endpoint: None,
            note: "mock window shown".to_owned(),
        })
    }

    fn window_visible(&self) -> bool {
        !self.routes.lock().unwrap().is_empty()
    }

    fn tray_active(&self) -> bool {
        true
    }
}

#[derive(Debug)]
struct TestKeyProvider(&'static str);

impl SubqCredentialProvider for TestKeyProvider {
    fn acquire<'a>(
        &'a self,
        _cancellation: &'a CancellationScope,
    ) -> Pin<Box<dyn Future<Output = Result<LeasedApiKey, CredentialError>> + Send + 'a>> {
        Box::pin(async move {
            Ok(LeasedApiKey {
                key: SubqApiKey::new(self.0)?,
                provider: CredentialProviderKind::Env,
                destination: None,
                expires_at_unix_ms: Some(u64::MAX),
                monotonic_deadline: None,
                lease_id: None,
            })
        })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "End-to-end daemon IPC test covering show, warm, observability snapshot, and graceful stop"
)]
async fn daemon_observability_snapshot_and_show_ipc_work_headlessly() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = AppHome(temp.path().join("home"));
    let cache = CacheHome(temp.path().join("cache"));
    let repo = temp.path().join("obs-repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("main.rs"), "fn main() {}\n")?;

    let mock = setup_mock_subq(&home).await?;
    let mut config = AppConfig::load(&home)?;
    config.values.credential.provider = CredentialProviderKind::Env;

    let server = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            let cache = cache.clone();
            let config = config.clone();
            async move { DaemonServer::bind(home, cache, None, &config, false, &scope).await }
        })
        .await?;
    let ui_host = Arc::new(MockUiHost::default());
    server.set_ui_host(Some(Arc::clone(&ui_host) as Arc<dyn DaemonUiHost>));
    // Seed an authenticated lease in the in-process daemon without touching process env.
    CancellationToken::new()
        .with_async_scope(|scope| {
            let auth = Arc::clone(server.state().auth());
            async move {
                auth.login(
                    &TestKeyProvider(TEST_KEY),
                    CredentialCacheMode::ProcessSession,
                    &scope,
                )
                .await
                .map_err(eyre::Report::from)
            }
        })
        .await?;

    let serve_token = CancellationToken::new();
    let serve_handle = {
        let serve_token = serve_token.clone();
        tokio::spawn(async move {
            serve_token
                .with_async_scope(|scope| async move { server.serve(&scope).await })
                .await
        })
    };

    // Trigger `daemon show --route activity` over authenticated loopback IPC.
    let show = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            async move { DaemonClient::show(&home, Some("activity".to_owned()), &scope).await }
        })
        .await?;
    assert!(show.shown);
    assert!(show.launched_window);
    assert_eq!(show.route.as_deref(), Some("activity"));

    // Run a warm query through the daemon so observability records recent query, session & root.
    let mock_task = tokio::spawn(async move {
        let (mut socket, _) = mock.accept().await?;
        let _headers = read_http_request(&mut socket).await?;
        reply_warm_ack(&mut socket).await?;
        eyre::Ok(())
    });
    let roots = RootSet::new(vec![NamedRoot::parse_cli_spec(
        &format!("obs={}", repo.display()),
        RootRole::Peer,
    )?])?;
    let warm_req = WarmRequest {
        target: SessionTarget::AdHoc(roots),
        state_dir: None,
        effort: ReasoningEffort::Low,
    };
    let reply = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            let cache = cache.clone();
            async move {
                let client = DaemonClient::try_connect(&home, &cache)
                    .await?
                    .expect("daemon must be discoverable");
                client
                    .call(
                        DaemonOperation::Warm(warm_req),
                        DaemonAuthPolicy::ExistingOnly,
                        &scope,
                    )
                    .await
            }
        })
        .await?;
    assert!(matches!(reply, DaemonReply::Warm(WarmReport { .. })));
    timeout(WAIT, mock_task).await???;

    let snapshot = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            async move { DaemonClient::snapshot(&home, &scope).await }
        })
        .await?;
    assert!(snapshot.logged_in);
    assert!(snapshot.window_visible);
    assert!(snapshot.tray_active);
    assert_eq!(snapshot.active_queries.len(), 0);
    assert_eq!(snapshot.sessions.len(), 1);
    assert!(snapshot.sessions[0].warmed);
    assert!(snapshot.sessions[0].base_tokens > 0);
    assert_eq!(snapshot.workspaces.len(), 1);
    assert_eq!(snapshot.recent_queries.len(), 1);
    assert_eq!(snapshot.recent_queries[0].operation, "warm");
    assert!(snapshot.recent_queries[0].succeeded);
    assert_eq!(snapshot.recent_queries[0].prompt_tokens, Some(200));
    assert_eq!(snapshot.recent_queries[0].cached_tokens, Some(150));

    // Bare no-argument invocation focuses the already-running daemon and exits cleanly.
    let home_for_bare = home.0.clone();
    let cache_for_bare = cache.0.clone();
    let bare = timeout(
        WAIT,
        spawn_blocking(move || run_cli(&home_for_bare, &cache_for_bare, None, &[])),
    )
    .await???;
    assert!(
        bare.status.success(),
        "bare invocation failed: {}",
        String::from_utf8_lossy(&bare.stderr)
    );
    let try_show_running = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            async move { DaemonClient::try_show(&home, None, &scope).await }
        })
        .await?;
    let try_show_running = try_show_running.expect("running daemon should answer try_show");
    assert!(try_show_running.shown);
    assert!(!try_show_running.launched_window);

    let stop = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            async move { DaemonClient::stop(&home, &scope).await }
        })
        .await?;
    assert!(stop.stopped);
    timeout(WAIT, serve_handle).await???;

    let try_show_stopped = CancellationToken::new()
        .with_async_scope(|scope| {
            let home = home.clone();
            async move { DaemonClient::try_show(&home, None, &scope).await }
        })
        .await?;
    assert!(try_show_stopped.is_none());
    Ok(())
}
