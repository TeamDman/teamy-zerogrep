use cloud_terrastodon_ctmp::CtmpCallRequest;
use cloud_terrastodon_ctmp::CtmpStreamEvent;
use cloud_terrastodon_ctmp::MODEL_BACKEND_CHAT_FRAME_TYPE_ID;
use cloud_terrastodon_ctmp::MODEL_BACKEND_LIST_TYPE_ID;
use cloud_terrastodon_ctmp::Manifest;
use cloud_terrastodon_ctmp::ModDescriptor;
use cloud_terrastodon_ctmp::ModelBackendChatFrame;
use cloud_terrastodon_ctmp::ModelBackendChatRequest;
use cloud_terrastodon_ctmp::ModelBackendListResponse;
use cloud_terrastodon_ctmp::ModelBackendMessage;
use cloud_terrastodon_ctmp::ModelBackendRole;
use cloud_terrastodon_ctmp::ModelBackendToolDefinition;
use cloud_terrastodon_ctmp::PROTOCOL;
use cloud_terrastodon_ctmp::validate_ctmp_payload;
use cloud_terrastodon_ctmp_vox::CtmpClient;
use cloud_terrastodon_ctmp_vox::StreamLink;
use cloud_terrastodon_ctmp_vox::channel;
use cloud_terrastodon_ctmp_vox::initiator_on;
use eyre::Result;
use eyre::ensure;
use eyre::eyre;
use facet_value::Value;
use std::fs;
use std::process::Stdio;
use std::time::Duration;
use teamy_zerogrep::cli::cache::show::CacheShowReport;
use teamy_zerogrep::cli::doctor::DoctorArgs;
use teamy_zerogrep::cli::home::show::HomeShowReport;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::config::ConfigShowReport;
use teamy_zerogrep::credentials::AuthStatusReport;
use teamy_zerogrep::domain::SessionId;
use teamy_zerogrep::domain::TokenBudget;
use teamy_zerogrep::operations::DoctorReport;
use teamy_zerogrep::operations::SessionReport;
use teamy_zerogrep::paths::AppHome;
use teamy_zerogrep::subq::SAVANT_MODEL;
use teamy_zerogrep::subq::SNAP_MAX_CONTEXT_TOKENS;
use teamy_zerogrep::subq::SNAP_MODEL;
use tempfile::tempdir;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;

async fn invoke_stream(
    client: &CtmpClient,
    command_path: &[&str],
    arguments_json: String,
    streaming: bool,
) -> Result<Vec<String>> {
    let (events, mut replies) = channel();
    let (_keep_controls_open, controls) = channel();
    let request = CtmpCallRequest {
        command_path: command_path.iter().map(|part| (*part).into()).collect(),
        arguments_json,
        pipeline_input_json: None,
        streaming,
    };
    let consume = async {
        let mut payloads = Vec::new();
        loop {
            let frame = replies
                .recv()
                .await?
                .ok_or_else(|| eyre!("no terminal message"))?;
            let mut event = None;
            frame.map(|value| event = Some(value));
            match event {
                Some(CtmpStreamEvent::Item(Ok(encoded))) => payloads.push(encoded),
                Some(CtmpStreamEvent::Completed { .. }) => return Ok(payloads),
                other => return Err(eyre!("unexpected CTMP event: {other:?}")),
            }
        }
    };
    let (invoked, received) = tokio::join!(client.invoke(request, events, controls), consume);
    assert!(invoked?);
    received
}

async fn invoke_single_item(
    client: &CtmpClient,
    command_path: &[&str],
    arguments_json: String,
) -> Result<String> {
    let mut items = invoke_stream(client, command_path, arguments_json, false).await?;
    ensure!(items.len() == 1, "expected 1 item, got {}", items.len());
    Ok(items.remove(0))
}

#[tokio::test]
async fn binary_exports_and_serves_v3_models_and_read_commands() -> Result<()> {
    let exe = env!("CARGO_BIN_EXE_teamy-zerogrep");
    timeout(Duration::from_secs(20), async {
        let exported = Command::new(exe)
            .arg("--ctmp-export")
            .kill_on_drop(true)
            .output()
            .await?;
        ensure!(
            exported.status.success(),
            "manifest export failed: {}",
            String::from_utf8_lossy(&exported.stderr)
        );
        let manifest = Manifest::decode(&exported.stdout)?;
        assert_eq!(manifest.protocol, PROTOCOL);
        let descriptor = &manifest.mods[0];
        let routes = descriptor
            .model_backend_routes()
            .expect("model backend routes should be advertised");
        assert_eq!(
            routes.list_command_path,
            ["teamy-zerogrep", "llm", "models"]
        );
        assert_eq!(routes.chat_command_path, ["teamy-zerogrep", "llm", "chat"]);

        let temp = tempdir()?;
        let home = temp.path().join("home");
        let cache = temp.path().join("cache");
        let repo = temp.path().join("repo");
        fs::create_dir_all(repo.join("src"))?;
        fs::write(
            repo.join("src").join("lib.rs"),
            "pub fn answer() -> u32 { 42 }\n",
        )?;

        let mut child = Command::new(exe)
            .arg("--ctmp-serve")
            .env("TEAMY_ZEROGREP_HOME_DIR", &home)
            .env("TEAMY_ZEROGREP_CACHE_DIR", &cache)
            .env_remove("SUBQ_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let link = StreamLink::new(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let client = initiator_on(link)
            .establish::<CtmpClient>()
            .await
            .map_err(|error| eyre!("Vox: {error:?}"))?;
        assert_eq!(client.describe().await?, manifest.encode()?);

        let models_json =
            invoke_single_item(&client, &["teamy-zerogrep", "llm", "models"], "{}".into()).await?;
        validate_ctmp_payload(descriptor, MODEL_BACKEND_LIST_TYPE_ID, &models_json)?;
        let list: ModelBackendListResponse = facet_json::from_str(&models_json)?;
        assert_eq!(list.models.len(), 2);
        assert_eq!(list.models[0].id, SAVANT_MODEL);
        assert!(list.models[0].supports_tools);
        assert_eq!(
            list.models[0].context_window_tokens,
            Some(u64::from(TokenBudget::MAX))
        );
        assert_eq!(list.models[1].id, SNAP_MODEL);
        assert_eq!(
            list.models[1].context_window_tokens,
            Some(SNAP_MAX_CONTEXT_TOKENS as u64)
        );

        let auth_json =
            invoke_single_item(&client, &["teamy-zerogrep", "auth", "status"], "{}".into()).await?;
        let auth_status: AuthStatusReport = facet_json::from_str(&auth_json)?;
        assert!(!auth_status.logged_in);

        let home_json =
            invoke_single_item(&client, &["teamy-zerogrep", "home", "show"], "{}".into()).await?;
        let home_report: HomeShowReport = facet_json::from_str(&home_json)?;
        assert_eq!(home_report.path, home.display().to_string());

        let cache_json =
            invoke_single_item(&client, &["teamy-zerogrep", "cache", "show"], "{}".into()).await?;
        let cache_report: CacheShowReport = facet_json::from_str(&cache_json)?;
        assert_eq!(cache_report.path, cache.display().to_string());

        let config_json =
            invoke_single_item(&client, &["teamy-zerogrep", "config", "show"], "{}".into()).await?;
        let config_report: ConfigShowReport = facet_json::from_str(&config_json)?;
        assert_eq!(config_report.source, "default");

        let sessions_json =
            invoke_single_item(&client, &["teamy-zerogrep", "session", "list"], "{}".into())
                .await?;
        let sessions_report: SessionReport = facet_json::from_str(&sessions_json)?;
        assert_eq!(sessions_report.sessions, Vec::<SessionId>::new());

        let doctor_args = facet_json::to_string(&DoctorArgs {
            root: vec![repo.display().to_string()],
            dep_root: Vec::new(),
            session: None,
        })?;
        let doctor_json =
            invoke_single_item(&client, &["teamy-zerogrep", "doctor"], doctor_args).await?;
        let doctor_report: DoctorReport = facet_json::from_str(&doctor_json)?;
        assert!(doctor_report.config_valid);
        assert_eq!(doctor_report.languages.get("Rust"), Some(&1));
        assert!(doctor_report.estimated_tokens > 0);

        drop(client);
        child.kill().await?;
        Ok::<(), eyre::Report>(())
    })
    .await?
}

struct CapturedHttpRequest {
    head: String,
    body: String,
}

async fn read_http_request(stream: &mut TcpStream) -> Result<CapturedHttpRequest> {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).await?;
        ensure!(n > 0, "unexpected EOF reading HTTP headers");
        raw.extend_from_slice(&chunk[..n]);
        if let Some(pos) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8(raw[..header_end].to_vec())?;
    let content_length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() < header_end + content_length {
        let n = stream.read(&mut chunk).await?;
        ensure!(n > 0, "unexpected EOF reading HTTP body");
        raw.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8(raw[header_end..header_end + content_length].to_vec())?;
    Ok(CapturedHttpRequest { head, body })
}

async fn spawn_mock_subq_sse_server() -> Result<(
    String,
    oneshot::Receiver<CapturedHttpRequest>,
    JoinHandle<Result<()>>,
)> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (captured_tx, captured_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await?;
        let captured = read_http_request(&mut stream).await?;
        let _ = captured_tx.send(captured);
        let sse = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning\":\"checking repo\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Checking \"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"now.\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_7\",\"type\":\"function\",\"function\":{\"name\":\"cloud_terrastodon_shell\",\"arguments\":\"{\\\"command\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"help\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":321,\"completion_tokens\":42}}\n\n",
            "data: [DONE]\n\n",
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
            sse.len()
        );
        stream.write_all(response.as_bytes()).await?;
        stream.shutdown().await?;
        Ok::<(), eyre::Report>(())
    });
    Ok((format!("http://{addr}/v1"), captured_rx, server))
}

fn assert_streamed_chat_frames(descriptor: &ModDescriptor, raw_frames: &[String]) -> Result<()> {
    assert!(
        raw_frames.len() >= 4,
        "expected streamed deltas + done: {raw_frames:?}"
    );
    let mut frames = Vec::with_capacity(raw_frames.len());
    for encoded in raw_frames {
        validate_ctmp_payload(descriptor, MODEL_BACKEND_CHAT_FRAME_TYPE_ID, encoded)?;
        frames.push(facet_json::from_str::<ModelBackendChatFrame>(encoded)?);
    }
    assert!(matches!(
        &frames[0],
        ModelBackendChatFrame::Delta { content, thinking }
            if content.is_empty() && thinking.as_deref() == Some("checking repo")
    ));
    assert!(matches!(
        &frames[1],
        ModelBackendChatFrame::Delta { content, thinking }
            if content == "Checking " && thinking.is_none()
    ));
    assert!(matches!(
        &frames[2],
        ModelBackendChatFrame::Delta { content, thinking }
            if content == "now." && thinking.is_none()
    ));
    let Some(ModelBackendChatFrame::Done {
        message,
        done_reason,
        usage,
    }) = frames.last()
    else {
        panic!("expected terminal Done frame, got {frames:?}");
    };
    assert_eq!(message.role, ModelBackendRole::Assistant);
    assert_eq!(message.content, "Checking now.");
    assert_eq!(message.thinking.as_deref(), Some("checking repo"));
    assert_eq!(done_reason.as_deref(), Some("tool_calls"));
    assert_eq!(message.tool_calls.len(), 1);
    assert_eq!(message.tool_calls[0].id.as_deref(), Some("call_7"));
    assert_eq!(message.tool_calls[0].name, "cloud_terrastodon_shell");
    assert_eq!(
        message.tool_calls[0].arguments_json,
        r#"{"command":"help"}"#
    );
    let usage = usage.as_ref().expect("usage should be present");
    assert_eq!(usage.prompt_tokens, Some(321));
    assert_eq!(usage.generated_tokens, Some(42));
    assert_eq!(
        usage.model_maximum_context,
        Some(u64::from(TokenBudget::MAX))
    );
    assert_eq!(usage.loaded_context, Some(u64::from(TokenBudget::MAX)));
    Ok(())
}

#[tokio::test]
async fn resident_auth_session_persists_across_login_chat_stream_and_logout() -> Result<()> {
    let exe = env!("CARGO_BIN_EXE_teamy-zerogrep");
    timeout(Duration::from_secs(20), async {
        let (base_url, captured_rx, server) = spawn_mock_subq_sse_server().await?;
        let temp = tempdir()?;
        let home_dir = temp.path().join("home");
        let cache_dir = temp.path().join("cache");
        let mut config = AppConfig::default();
        config.values.subq_base_url = base_url;
        config.save(&AppHome(home_dir.clone()))?;

        let mut child = Command::new(exe)
            .arg("--ctmp-serve")
            .env("TEAMY_ZEROGREP_HOME_DIR", &home_dir)
            .env("TEAMY_ZEROGREP_CACHE_DIR", &cache_dir)
            .env("SUBQ_API_KEY", "synthetic-ctmp-key")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let link = StreamLink::new(child.stdout.take().unwrap(), child.stdin.take().unwrap());
        let client = initiator_on(link)
            .establish::<CtmpClient>()
            .await
            .map_err(|error| eyre!("Vox: {error:?}"))?;
        let manifest = Manifest::decode(client.describe().await?.as_bytes())?;
        let descriptor = &manifest.mods[0];

        let before: AuthStatusReport = facet_json::from_str(
            &invoke_single_item(&client, &["teamy-zerogrep", "auth", "status"], "{}".into())
                .await?,
        )?;
        assert!(!before.logged_in);

        let login: AuthStatusReport = facet_json::from_str(
            &invoke_single_item(&client, &["teamy-zerogrep", "auth", "login"], "{}".into())
                .await?,
        )?;
        assert!(login.logged_in);

        let after_login: AuthStatusReport = facet_json::from_str(
            &invoke_single_item(&client, &["teamy-zerogrep", "auth", "status"], "{}".into())
                .await?,
        )?;
        assert!(after_login.logged_in);

        let chat_req = ModelBackendChatRequest {
            model: SAVANT_MODEL.into(),
            messages: vec![ModelBackendMessage {
                role: ModelBackendRole::User,
                content: "Inspect help".into(),
                thinking: None,
                tool_calls: Vec::new(),
                tool_call_id: None,
                tool_name: None,
                images_base64: Vec::new(),
            }],
            tools: vec![ModelBackendToolDefinition {
                name: "cloud_terrastodon_shell".into(),
                description: "Run one CT shell pipeline".into(),
                parameters_json:
                    r#"{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}"#
                        .into(),
            }],
            context_tokens: Some(u64::from(TokenBudget::MAX)),
        };
        let raw_frames = invoke_stream(
            &client,
            &["teamy-zerogrep", "llm", "chat"],
            facet_json::to_string(&chat_req)?,
            true,
        )
        .await?;
        assert_streamed_chat_frames(descriptor, &raw_frames)?;

        let captured = captured_rx.await?;
        assert!(captured.head.starts_with("POST /v1/chat/completions "));
        assert!(
            captured
                .head
                .to_ascii_lowercase()
                .contains("authorization: bearer synthetic-ctmp-key")
        );
        let body: Value = facet_json::from_str(&captured.body)?;
        let tools = body
            .as_object()
            .and_then(|obj| obj.get("tools"))
            .and_then(Value::as_array)
            .expect("tools sent to SubQ");
        assert_eq!(tools.len(), 1);

        let logout: AuthStatusReport = facet_json::from_str(
            &invoke_single_item(&client, &["teamy-zerogrep", "auth", "logout"], "{}".into())
                .await?,
        )?;
        assert!(!logout.logged_in);

        let after_logout: AuthStatusReport = facet_json::from_str(
            &invoke_single_item(&client, &["teamy-zerogrep", "auth", "status"], "{}".into())
                .await?,
        )?;
        assert!(!after_logout.logged_in);

        drop(client);
        child.kill().await?;
        server.await??;
        Ok::<(), eyre::Report>(())
    })
    .await?
}
