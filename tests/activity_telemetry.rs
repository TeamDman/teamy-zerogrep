use facet_value::Value;
use facet_value::value;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use teamy_zerogrep::activity::ActivitySnapshot;
use teamy_zerogrep::activity::ActivitySource;
use teamy_zerogrep::activity::ActivityStore;
use teamy_zerogrep::activity::ProcessLiveness;
use teamy_zerogrep::activity::RequestActivityRecord;
use teamy_zerogrep::activity::RequestPhase;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
use teamy_zerogrep::paths::ActivityHome;
use teamy_zerogrep::paths::AppHome;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tokio::time::sleep;
use tokio::time::timeout;

const KEY: &str = "activity-test-secret-key-do-not-echo";
const WAIT: Duration = Duration::from_secs(20);

fn run_activity_json(
    home: &Path,
    cache: &Path,
    extra_args: &[&str],
) -> eyre::Result<ActivitySnapshot> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"));
    cmd.env(APP_HOME_ENV_VAR, home)
        .env(APP_CACHE_ENV_VAR, cache)
        .env_remove("SUBQ_API_KEY")
        .args(["activity", "--json"])
        .args(extra_args);
    let output = cmd.output()?;
    eyre::ensure!(
        output.status.success(),
        "activity CLI failed ({:?}):\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8(output.stdout)?;
    assert!(!stdout.contains(KEY), "secret leaked to activity output");
    Ok(facet_json::from_str(&stdout)?)
}

async fn read_http_request(stream: &mut TcpStream) -> eyre::Result<(String, String)> {
    let mut raw = Vec::new();
    let mut buf = [0_u8; 4096];
    let header_end = loop {
        let count = stream.read(&mut buf).await?;
        eyre::ensure!(count > 0, "unexpected EOF reading HTTP headers");
        raw.extend_from_slice(&buf[..count]);
        if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_len {
        let count = stream.read(&mut buf).await?;
        eyre::ensure!(count > 0, "unexpected EOF reading HTTP body");
        raw.extend_from_slice(&buf[..count]);
    }
    let body = String::from_utf8(raw[header_end..header_end + content_len].to_vec())?;
    Ok((head, body))
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "End-to-end test verifying live MCP WaitingForFirstToken telemetry, SSE activity, zero MCP payload spam, and final recent record"
)]
async fn mcp_direct_brief_emits_out_of_band_live_telemetry_without_mcp_spam() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("home");
    let cache = temp.path().join("cache");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "pub fn answer() -> u32 {\n    42\n}\n")?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = AppConfig::default();
    config.values.subq_base_url = format!("http://{}/v1", listener.local_addr()?);
    config.values.first_token_timeout_secs = Some(240);
    config.save(&AppHome(home.clone()))?;

    let release_tokens = std::sync::Arc::new(Notify::new());
    let headers_sent = std::sync::Arc::new(Notify::new());
    let server_release = std::sync::Arc::clone(&release_tokens);
    let server_headers = std::sync::Arc::clone(&headers_sent);

    let mock_task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await?;
        let _head = read_http_request(&mut socket).await?;
        // Open SSE stream and send a keepalive comment while holding off the first token.
        let head = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            ": keepalive\r\n\r\n"
        );
        socket.write_all(head.as_bytes()).await?;
        socket.flush().await?;
        server_headers.notify_one();

        server_release.notified().await;

        let brief_json = facet_json::to_string(&value!({
            "abstain": false,
            "abstain_reason": "",
            "summary": "answer returns 42.",
            "risk_level": "low",
            "findings": [{
                "kind": "edit",
                "claim": "answer returns 42",
                "detail": "Defined in lib.rs.",
                "citations": [{
                    "file": "lib.rs",
                    "symbol": "answer",
                    "start_line": 1,
                    "end_line": 3,
                    "quote": "pub fn answer() -> u32 {\n    42\n}"
                }],
                "commits": []
            }],
            "plan_steps": ["Inspect lib.rs"],
            "recommended_tests": []
        }))?;
        let reasoning_event = facet_json::to_string(&value!({
            "choices": [{"index": 0, "delta": {"reasoning": "checking lib.rs"}}]
        }))?;
        let content_event = facet_json::to_string(&value!({
            "choices": [{"index": 0, "delta": {"content": (brief_json)}, "finish_reason": "stop"}],
            "usage": {
                "prompt_tokens": 5000,
                "completion_tokens": 120,
                "prompt_tokens_details": {"cached_tokens": 4500}
            }
        }))?;
        let body = format!("data: {reasoning_event}\n\ndata: {content_event}\n\ndata: [DONE]\n\n");
        socket.write_all(body.as_bytes()).await?;
        socket.flush().await?;
        socket.shutdown().await?;

        // Handle the follow-up Snap adjudication call for the grounded finding.
        let (mut snap_socket, _) = listener.accept().await?;
        let (_snap_head, snap_body) = read_http_request(&mut snap_socket).await?;
        let snap_req: Value = facet_json::from_str(&snap_body)?;
        let mut answers = facet_value::VObject::new();
        if let Some(questions) = snap_req
            .as_object()
            .and_then(|obj| obj.get("questions"))
            .and_then(Value::as_object)
        {
            for (key, _) in questions {
                answers.insert(key.as_str(), value!({"noul": 0.95}));
            }
        }
        let snap_reply = facet_json::to_string(&value!({
            "answers": (Value::from(answers)),
            "usage": {"input_tokens": 50, "output_tokens": 0}
        }))?;
        let snap_http = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{snap_reply}",
            snap_reply.len()
        );
        snap_socket.write_all(snap_http.as_bytes()).await?;
        snap_socket.flush().await?;
        snap_socket.shutdown().await?;
        eyre::Ok(())
    });

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env(APP_HOME_ENV_VAR, &home)
        .env(APP_CACHE_ENV_VAR, &cache)
        .env("SUBQ_API_KEY", KEY)
        .args(["--direct", "mcp", "serve"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    // 1. Login via MCP.
    let login = facet_json::to_string(&value!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "zerogrep_login", "arguments": {}}
    }))?;
    stdin.write_all(format!("{login}\n").as_bytes()).await?;
    stdin.flush().await?;
    let mut line = String::new();
    timeout(WAIT, stdout.read_line(&mut line)).await??;

    // 2. Start surgical_brief via MCP; the mock holds the SSE stream before first token.
    let brief_call = facet_json::to_string(&value!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "zerogrep_surgical_brief",
            "arguments": {
                "roots": [(repo.display().to_string())],
                "task": "where is answer defined"
            }
        }
    }))?;
    stdin
        .write_all(format!("{brief_call}\n").as_bytes())
        .await?;
    stdin.flush().await?;

    timeout(WAIT, headers_sent.notified()).await?;

    // 3. Poll `teamy-zerogrep activity --json` until WaitingForFirstToken is visible on disk.
    let deadline = Instant::now() + WAIT;
    let live_snapshot = loop {
        let h = home.clone();
        let c = cache.clone();
        let snap = spawn_blocking(move || run_activity_json(&h, &c, &[])).await??;
        if let Some(entry) = snap.active.first()
            && entry.record.phase == RequestPhase::WaitingForFirstToken
        {
            break snap;
        }
        eyre::ensure!(
            Instant::now() < deadline,
            "did not observe WaitingForFirstToken in activity snapshot: {snap:?}"
        );
        sleep(Duration::from_millis(50)).await;
    };

    assert_eq!(live_snapshot.active.len(), 1);
    let active = &live_snapshot.active[0];
    assert_eq!(active.record.source, ActivitySource::Mcp);
    assert_eq!(active.record.tool_name, "surgical_brief");
    assert_eq!(active.record.phase, RequestPhase::WaitingForFirstToken);
    assert_eq!(active.record.first_token_timeout_ms, Some(240_000));
    assert_eq!(active.liveness, ProcessLiveness::Alive);
    assert_eq!(active.record.route.as_deref(), Some("savant_ram"));

    // 4. Release tokens and check the MCP response has ZERO status spam.
    release_tokens.notify_one();
    line.clear();
    timeout(WAIT, stdout.read_line(&mut line)).await??;
    let response: Value = facet_json::from_str(&line)?;
    let mcp_text = response.as_object().unwrap()["result"].as_object().unwrap()["content"]
        .as_array()
        .unwrap()[0]
        .as_object()
        .unwrap()["text"]
        .as_string()
        .unwrap()
        .as_str();
    assert!(mcp_text.contains("answer returns 42"), "{mcp_text}");
    assert!(!mcp_text.contains("WaitingForFirstToken"), "{mcp_text}");
    assert!(!mcp_text.contains("heartbeat"), "{mcp_text}");

    timeout(WAIT, mock_task).await???;
    drop(stdin);
    let _ = child.wait().await;

    // 5. Verify completed record persisted in bounded recent history with cache/compression/cost.
    let h = home.clone();
    let c = cache.clone();
    let done_snap = spawn_blocking(move || run_activity_json(&h, &c, &[])).await??;
    assert_eq!(done_snap.active.len(), 0);
    assert_eq!(done_snap.recent.len(), 1);
    let recent = &done_snap.recent[0];
    assert_eq!(recent.phase, RequestPhase::Completed);
    assert_eq!(recent.tool_name, "surgical_brief");
    assert_eq!(recent.source, ActivitySource::Mcp);
    assert_eq!(recent.repo_tokens_read, Some(5000));
    assert_eq!(recent.cached_tokens, Some(4500));
    assert!((recent.cached_pct.unwrap() - 90.0).abs() < 1e-6);
    assert!(recent.compressed_output_tokens.unwrap_or(0) > 0);
    assert!(recent.compression_ratio.unwrap_or(0.0) > 1.0);
    assert!(recent.cost_usd.unwrap_or(0.0) > 0.0);
    Ok(())
}

#[tokio::test]
async fn configurable_first_token_timeout_records_timed_out_in_recent_history() -> eyre::Result<()>
{
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("home");
    let cache = temp.path().join("cache");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "pub fn slow() {}\n")?;

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let mut config = AppConfig::default();
    config.values.subq_base_url = format!("http://{}/v1", listener.local_addr()?);
    config.values.first_token_timeout_secs = Some(1);
    config.save(&AppHome(home.clone()))?;

    let mock_task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await?;
        let _head = read_http_request(&mut socket).await?;
        let head = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: text/event-stream\r\n",
            "Connection: close\r\n\r\n",
            ": keepalive\r\n\r\n"
        );
        socket.write_all(head.as_bytes()).await?;
        socket.flush().await?;
        // Keep the stream silent until the client hits its 1s first-token timeout.
        let mut buf = [0_u8; 16];
        let _ = timeout(Duration::from_secs(10), socket.read(&mut buf)).await;
        eyre::Ok(())
    });

    let h = home.clone();
    let c = cache.clone();
    let r = repo.clone();
    let output = spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
            .env(APP_HOME_ENV_VAR, &h)
            .env(APP_CACHE_ENV_VAR, &c)
            .env("SUBQ_API_KEY", KEY)
            .args([
                "--direct",
                "brief",
                "--root",
                &r.display().to_string(),
                "inspect slow",
            ])
            .output()
    })
    .await??;

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("without sending tokens within 1.0s"),
        "expected configured 1.0s first-token timeout error, got: {stderr}"
    );
    timeout(WAIT, mock_task).await???;

    let snap = run_activity_json(&home, &cache, &[])?;
    assert_eq!(snap.active.len(), 0);
    assert_eq!(snap.recent.len(), 1);
    assert_eq!(snap.recent[0].phase, RequestPhase::TimedOut);
    assert_eq!(snap.recent[0].source, ActivitySource::Cli);
    assert_eq!(snap.recent[0].tool_name, "surgical_brief");
    assert_eq!(snap.recent[0].first_token_timeout_ms, Some(1_000));
    Ok(())
}

#[test]
fn activity_cli_reports_stale_pid_prunes_and_watches_cleanly() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("home");
    let cache = temp.path().join("cache");
    let store = ActivityStore::new(ActivityHome(home.join("activity")));

    // Spawn and wait on a short-lived child so its PID is guaranteed to have exited.
    #[cfg(windows)]
    let mut exited_child = Command::new("cmd.exe").args(["/C", "exit", "0"]).spawn()?;
    #[cfg(not(windows))]
    let mut exited_child = Command::new("true").spawn()?;
    let dead_pid = exited_child.id();
    assert!(exited_child.wait()?.success());

    let mut stale = RequestActivityRecord::new_active(
        "crashed-req".into(),
        ActivitySource::Mcp,
        "warm",
        None,
        "dead-session",
        10_000,
    );
    stale.pid = dead_pid;
    stale.elapsed_ms = 8_500;
    stale.last_heartbeat_unix_ms = 18_500;
    store.write_active(&stale);

    let text_out = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env(APP_HOME_ENV_VAR, &home)
        .env(APP_CACHE_ENV_VAR, &cache)
        .args(["--output-format", "text", "activity"])
        .output()?;
    assert!(text_out.status.success(), "{text_out:?}");
    let text = String::from_utf8(text_out.stdout)?;
    assert!(text.contains("Stale (PID exited)"), "{text}");
    assert!(text.contains("[STALE] warm"), "{text}");

    let pruned = run_activity_json(&home, &cache, &["--prune-stale"])?;
    assert_eq!(pruned.active.len(), 0);

    // Watch mode with --json emits NDJSON snapshots and exits cleanly on --stop-after-duration.
    let watch_out = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env(APP_HOME_ENV_VAR, &home)
        .env(APP_CACHE_ENV_VAR, &cache)
        .args([
            "--stop-after-duration",
            "350ms",
            "activity",
            "--watch",
            "--interval-ms",
            "200",
            "--json",
        ])
        .output()?;
    assert!(watch_out.status.success(), "{watch_out:?}");
    let watch_stdout = String::from_utf8(watch_out.stdout)?;
    let lines: Vec<&str> = watch_stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .collect();
    assert!(
        !lines.is_empty(),
        "expected at least one watch NDJSON frame"
    );
    let first: ActivitySnapshot = facet_json::from_str(lines[0])?;
    assert_eq!(first.active.len(), 0);
    Ok(())
}
