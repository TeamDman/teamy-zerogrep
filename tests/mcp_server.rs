#[path = "mcp_server/pipe.rs"]
mod pipe;
#[path = "mcp_server/subq_call.rs"]
mod subq_call;

use facet_value::Value;
use facet_value::value;
use pipe::Pipe;
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use subq_call::loopback;
use teamy_zerogrep::build_version_info::BuildVersionInfo;
use teamy_zerogrep::credentials::AuthStatusReport;
use teamy_zerogrep::domain::SnapshotSha256;
use teamy_zerogrep::domain::TokenBudget;
use teamy_zerogrep::operations::SessionReport;
use teamy_zerogrep::session::SessionStatus;
use tokio::io::AsyncReadExt;
use tokio::time::timeout;

const KEY: &str = "mcp-loopback-key-do-not-echo";
const WAIT: Duration = Duration::from_secs(20);

fn field<'a>(value: &'a Value, name: &str) -> &'a Value {
    value
        .as_object()
        .and_then(|obj| obj.get(name))
        .unwrap_or_else(|| panic!("missing {name} in {value:?}"))
}

fn string<'a>(value: &'a Value, name: &str) -> &'a str {
    field(value, name).as_string().unwrap().as_str()
}

fn root(dir: &Path, name: &str, file: &str, source: &str) -> eyre::Result<String> {
    let path = dir.join(name);
    let file = path.join(file);
    fs::create_dir_all(file.parent().unwrap())?;
    fs::write(file, source)?;
    Ok(format!("{name}={}", path.display()))
}

fn check_tools(list: &Value) {
    let mut expected = BTreeSet::from([
        "zerogrep_version",
        "zerogrep_login",
        "zerogrep_auth_status",
        "zerogrep_logout",
        "zerogrep_session_create",
        "zerogrep_session_list",
        "zerogrep_session_status",
        "zerogrep_session_add_root",
        "zerogrep_session_remove_root",
        "zerogrep_session_compact",
        "zerogrep_session_delete",
        "zerogrep_warm",
        "zerogrep_smart_query",
        "zerogrep_surgical_brief",
        "zerogrep_verify_change",
        "zerogrep_blast_radius",
        "zerogrep_check_invariants",
        "zerogrep_git_archaeology",
        "zerogrep_locate",
        "zerogrep_sweep",
    ]);
    for tool in field(list, "tools").as_array().unwrap() {
        let name = string(tool, "name");
        assert!(expected.remove(name), "duplicate or unexpected tool {name}");
        assert_ne!(string(tool, "description"), "");
        let schema = field(tool, "inputSchema");
        assert_eq!(string(schema, "type"), "object");
        let schema_obj = schema.as_object().unwrap();
        assert!(!schema_obj.contains_key("oneOf"));
        assert!(!schema_obj.contains_key("not"));
        let properties = field(schema, "properties").as_object().unwrap();
        if name == "zerogrep_session_create" {
            let budget = &properties["max_tokens"];
            assert_eq!(string(budget, "type"), "integer");
            assert_eq!(field(budget, "minimum"), &value!(1));
            assert_eq!(field(budget, "maximum"), &value!(TokenBudget::MAX));
        }
        if name == "zerogrep_session_remove_root" {
            let description = string(tool, "description");
            assert!(description.contains("prior content remains in the frozen prefix"));
            assert!(description.contains("repack=true"));
        }
        if let Some(required) = schema.as_object().unwrap().get("required") {
            for key in required.as_array().unwrap() {
                assert!(properties.contains_key(key.as_string().unwrap().as_str()));
            }
        }
        for property in properties.values() {
            let kind = string(property, "type");
            assert!(matches!(kind, "string" | "array" | "integer" | "boolean"));
            if kind == "array" {
                assert_eq!(string(field(property, "items"), "type"), "string");
            }
        }
    }
    assert!(expected.is_empty(), "missing tools {expected:?}");
}

#[tokio::test]
async fn handshake_discovery_and_protocol_errors_keep_stdout_framed() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let mock = loopback(temp.path()).await?;
    let mut mcp = Pipe::start(temp.path(), &mock).await?;
    let id = value!(9_007_199_254_740_993_u64);
    mcp.send(value!({"jsonrpc":"2.0","method":"ping","id":(id.clone())}))
        .await?;
    assert_eq!(mcp.result(id).await?, value!({}));
    check_tools(&mcp.rpc("tools/list", value!({})).await?);
    let result = mcp.rpc("resources/list", value!({})).await?;
    let mut uris = BTreeSet::from([
        "zerogrep://sessions",
        "zerogrep://auth",
        "zerogrep://version",
    ]);
    for entry in field(&result, "resources").as_array().unwrap() {
        assert_eq!(string(entry, "mimeType"), "application/json");
        assert!(uris.remove(string(entry, "uri")));
    }
    assert!(uris.is_empty());
    let version_resource = mcp.resource("zerogrep://version").await?;
    let version_info: BuildVersionInfo = facet_json::from_str(&version_resource)?;
    assert_eq!(version_info.package_version, env!("CARGO_PKG_VERSION"));
    assert_ne!(version_info.git_revision, "");
    let version_tool = mcp.call("zerogrep_version", value!({})).await?;
    assert_eq!(
        facet_json::from_str::<BuildVersionInfo>(&version_tool)?,
        version_info
    );
    let auth = mcp.resource("zerogrep://auth").await?;
    assert!(!facet_json::from_str::<AuthStatusReport>(&auth)?.logged_in);
    let sessions = mcp.resource("zerogrep://sessions").await?;
    assert!(facet_json::from_str::<Vec<SessionStatus>>(&sessions)?.is_empty());
    let id = mcp.request("not/implemented", value!({})).await?;
    mcp.error(id, -32601).await?;
    mcp.malformed().await?;
    mcp.error(value!(null), -32700).await?;
    mcp.send(value!({"jsonrpc":"2.0","method":42,"id":"bad"}))
        .await?;
    mcp.error(value!("bad"), -32600).await?;
    let id = mcp.request("tools/call", value!({})).await?;
    mcp.error(id, -32602).await?;
    let id = mcp.begin("zerogrep_unknown", value!({})).await?;
    mcp.error(id, -32602).await?;
    assert_eq!(mcp.rpc("ping", value!({})).await?, value!({}));
    mcp.close().await
}

#[tokio::test]
async fn null_tool_arguments_are_empty_and_bad_budgets_name_the_mcp_parameter() -> eyre::Result<()>
{
    let temp = tempfile::tempdir()?;
    let mock = loopback(temp.path()).await?;
    let mut mcp = Pipe::start(temp.path(), &mock).await?;
    for tool in ["zerogrep_login", "zerogrep_auth_status"] {
        let report = mcp.call(tool, value!(null)).await?;
        assert!(facet_json::from_str::<AuthStatusReport>(&report)?.logged_in);
    }
    let docs = root(temp.path(), "docs", "README.md", "# Docs\n")?;
    for tokens in [0, TokenBudget::MAX + 1] {
        let args = value!({"session_id":"project","roots":[(docs.clone())],"max_tokens":(tokens)});
        let message = mcp.failed("zerogrep_session_create", args).await?;
        assert!(message.contains("max_tokens"), "{message}");
        assert!(!message.contains("max_context_tokens"), "{message}");
    }
    mcp.close().await
}

async fn assert_locked(mcp: &mut Pipe<'_>, target: &Value) -> eyre::Result<()> {
    let message = mcp.failed("zerogrep_warm", target.clone()).await?;
    assert!(message.contains("zerogrep_login"), "{message}");
    Ok(())
}

#[tokio::test]
async fn auth_and_http_keep_the_startup_configuration_until_restart() -> eyre::Result<()> {
    use teamy_zerogrep::config::AppConfig;
    use teamy_zerogrep::config::CredentialCacheMode;
    use teamy_zerogrep::config::CredentialProviderKind;
    use teamy_zerogrep::paths::AppHome;

    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    let mut mcp = Pipe::start(dir, &mock).await?;
    let home = AppHome(dir.join("home"));
    let mut changed = AppConfig::load(&home)?;
    changed.values.subq_base_url = format!("http://{}/v2", mock.local_addr()?);
    // Missing account and reference guarantee a reload cannot prompt the real broker.
    changed.values.credential.provider = CredentialProviderKind::TeamyBroker;
    changed.values.credential.cache_mode = CredentialCacheMode::BrokerLease;
    changed.save(&home)?;

    for text in [
        mcp.call("zerogrep_auth_status", value!({})).await?,
        mcp.resource("zerogrep://auth").await?,
    ] {
        assert_eq!(
            facet_json::from_str::<AuthStatusReport>(&text)?,
            AuthStatusReport::default()
        );
    }
    mcp.login().await?;
    let docs = root(dir, "docs", "README.md", "# Docs\n")?;
    let warm = mcp
        .begin("zerogrep_warm", value!({"roots":[(docs)]}))
        .await?;
    // The mock requires the original /v1 path and the synthetic environment key.
    mcp.http().await?.acknowledge().await?;
    mcp.finish(warm).await?;
    let logout = mcp.call("zerogrep_logout", value!({})).await?;
    assert_eq!(
        facet_json::from_str::<AuthStatusReport>(&logout)?,
        AuthStatusReport::default()
    );
    mcp.close().await?;

    let mut restarted = Pipe::start(dir, &mock).await?;
    let status = restarted.call("zerogrep_auth_status", value!({})).await?;
    let status: AuthStatusReport = facet_json::from_str(&status)?;
    assert_eq!(status.provider, CredentialProviderKind::TeamyBroker);
    assert_eq!(status.cache_mode, CredentialCacheMode::BrokerLease);
    restarted.close().await
}

#[tokio::test]
async fn environment_key_needs_explicit_login_but_local_work_is_offline() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    let docs = root(dir, "docs", "readme.md", "# Docs\n")?;
    let cli = root(dir, "cli", "core.rs", "fn lookup() {}\n")?;
    let mut mcp = Pipe::start(dir, &mock).await?;
    let auth = mcp.call("zerogrep_auth_status", value!({})).await?;
    assert!(!facet_json::from_str::<AuthStatusReport>(&auth)?.logged_in);
    let target = value!({"session_id":"local"});
    let create = value!({"session_id":"local","roots":[(docs.clone())]});
    let created = mcp
        .status("zerogrep_session_create", create.clone())
        .await?;
    assert!(dir.join("state/local/session.json").is_file());
    let listed = mcp.call("zerogrep_session_list", value!({})).await?;
    let report: SessionReport = facet_json::from_str(&listed)?;
    assert_eq!(report.sessions, [created.session_id]);
    let add = value!({"session_id":"local","root":(cli.clone())});
    mcp.status("zerogrep_session_add_root", add).await?;
    let status = mcp
        .status("zerogrep_session_status", target.clone())
        .await?;
    assert_eq!(status.roots.as_slice().len(), 2);
    let sessions = mcp.resource("zerogrep://sessions").await?;
    let sessions: Vec<SessionStatus> = facet_json::from_str(&sessions)?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].session_id, status.session_id);
    assert_eq!(sessions[0].prefix_sha256, status.prefix_sha256);

    assert_locked(&mut mcp, &target).await?;
    let task = value!({"session_id":"local","task":"add documentation"});
    for (tool, args) in [
        ("zerogrep_surgical_brief", task.clone()),
        ("zerogrep_smart_query", task.clone()),
        (
            "zerogrep_smart_query",
            value!({"session_id":"local","task":"absent_symbol"}),
        ),
        ("zerogrep_verify_change", target.clone()),
        ("zerogrep_blast_radius", target.clone()),
        ("zerogrep_check_invariants", target.clone()),
        (
            "zerogrep_git_archaeology",
            value!({"session_id":"local","symbol_or_question":"lookup"}),
        ),
        ("zerogrep_locate", task),
        (
            "zerogrep_sweep",
            value!({"session_id":"local","rule":"find unused parameters"}),
        ),
    ] {
        let message = mcp.failed(tool, args).await?;
        assert!(
            message.contains("zerogrep_login"),
            "{tool} returned {message}"
        );
    }
    for args in [
        value!({"session_id":"local","task":"lookup"}),
        value!({"roots":[(docs)],"dep_roots":[(cli)],"task":"lookup"}),
    ] {
        let local = mcp.call("zerogrep_smart_query", args).await?;
        assert!(
            local.contains("local_rg") && local.contains("cli/core.rs"),
            "{local}"
        );
    }

    mcp.login().await?;
    for invalid in [value!({}), create] {
        mcp.failed("zerogrep_warm", invalid).await?;
    }
    let id = mcp.begin("zerogrep_warm", target.clone()).await?;
    mcp.http().await?.acknowledge().await?;
    let warm = mcp.finish(id).await?;
    assert!(
        warm.contains("75.0%") && warm.contains("compression") && warm.contains('$'),
        "{warm}"
    );
    let logout = mcp.call("zerogrep_logout", value!({})).await?;
    assert!(!facet_json::from_str::<AuthStatusReport>(&logout)?.logged_in);
    assert_locked(&mut mcp, &target).await?;
    let remove = value!({"session_id":"local","alias":"cli"});
    let status = mcp.status("zerogrep_session_remove_root", remove).await?;
    assert!(status.needs_compaction);
    let compact = mcp
        .status("zerogrep_session_compact", target.clone())
        .await?;
    assert_eq!(compact.roots.as_slice().len(), 1);
    assert_eq!(compact.delta_count, 0);
    mcp.call("zerogrep_session_delete", target).await?;
    assert!(!dir.join("state/local/session.json").exists());
    mcp.close().await
}

fn messages(body: &Value) -> &[Value] {
    field(body, "messages").as_array().unwrap().as_slice()
}

fn verify_prefix(body: &Value, status: &SessionStatus) {
    assert_eq!(string(body, "prompt_cache_key"), status.prompt_cache_key);
    let mut bytes = Vec::new();
    for message in &messages(body)[..2] {
        for key in ["role", "content"] {
            bytes.extend(string(message, key).bytes());
            bytes.push(0);
        }
    }
    assert_eq!(SnapshotSha256::of_bytes(&bytes), status.prefix_sha256);
}

async fn brief(mcp: &mut Pipe<'_>, session: &str, task: &str, file: &str) -> eyre::Result<Value> {
    let id = mcp
        .begin(
            "zerogrep_surgical_brief",
            value!({"session_id":(session),"task":(task)}),
        )
        .await?;
    let request = mcp
        .http()
        .await?
        .savant(value!({
            "summary":"Update lookup", "findings":[{"kind":"edit_target","claim":"Edit lookup",
            "detail":"","commits":[],"citations":[{"file":(file),"quote":"fn lookup() {}",
            "symbol":"lookup","why":"definition","start_line":1,"end_line":1}]}]
        }))
        .await?;
    mcp.http().await?.respond(value!({
        "answers":{"rel_0":{"noul":0.96},"sup_0":{"noul":0.97},"sufficient_evidence":{"noul":0.98}}
    })).await?;
    assert!(mcp.finish(id).await?.contains("Edit lookup"));
    Ok(request)
}

async fn sweeps(mcp: &mut Pipe<'_>) -> eyre::Result<()> {
    for (session, repeated) in [("proj-a", false), ("proj-a", true), ("proj-b", false)] {
        let args = value!({"session_id":(session),"rule":"Flag lookup functions"});
        let id = mcp.begin("zerogrep_sweep", args).await?;
        mcp.http()
            .await?
            .respond(value!({"answers":{"q0":{"noul":0.95}}}))
            .await?;
        let text = mcp.finish(id).await?;
        assert!(
            text.contains("docs/core.rs") && text.contains("lookup"),
            "{text}"
        );
        assert_eq!(text.contains("## Flagged again"), repeated, "{text}");
        assert_eq!(text.contains("score 0.95"), !repeated, "{text}");
    }
    Ok(())
}

async fn verify_tasks(mcp: &mut Pipe<'_>) -> eyre::Result<()> {
    let tasks = [
        ("proj-a", "Update client docs"),
        ("proj-b", "Update cloud API"),
    ];
    for (session, task) in tasks {
        brief(mcp, session, task, "docs/core.rs").await?;
    }
    for (session, task) in tasks {
        let id = mcp
            .begin("zerogrep_verify_change", value!({"session_id":(session)}))
            .await?;
        let request = mcp
            .http()
            .await?
            .savant(value!({"verdict":"pass","findings":[]}))
            .await?;
        let query = string(messages(&request).last().unwrap(), "content");
        assert!(
            query.contains(&format!("<task>\n{task}\n</task>")),
            "{query}"
        );
        assert!(mcp.finish(id).await?.contains("pass"));
    }
    Ok(())
}

#[tokio::test]
async fn parallel_projects_isolate_prefixes_sweep_keys_and_verification_tasks() -> eyre::Result<()>
{
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    // Both projects expose the exact same sweep key (file, qualified name, line).
    let docs = root(dir, "docs", "core.rs", "fn lookup() {}\n")?;
    let cli = root(dir, "cli", "README.md", "# CLI\n")?;
    let cloud = root(dir, "cloud", "docs/core.rs", "fn lookup() {}\n")?;
    // Untracked files supply working-tree diffs for verify without a task or diff argument.
    for repo in ["docs", "cli", "cloud"] {
        let output = Command::new("git")
            .current_dir(dir.join(repo))
            .arg("init")
            .output()?;
        assert!(output.status.success(), "{output:?}");
    }
    let mut mcp = Pipe::start(dir, &mock).await?;
    let a = mcp
        .status(
            "zerogrep_session_create",
            value!({"session_id":"proj-a","roots":[(docs),(cli)]}),
        )
        .await?;
    let b = mcp
        .status(
            "zerogrep_session_create",
            value!({"session_id":"proj-b","roots":[(cloud)]}),
        )
        .await?;
    assert_ne!(a.prefix_sha256, b.prefix_sha256);
    assert_ne!(a.prompt_cache_key, b.prompt_cache_key);

    mcp.login().await?;
    let project_a = value!({"session_id":"proj-a"});
    let first = mcp.begin("zerogrep_warm", project_a.clone()).await?;
    let held = mcp.http().await?;
    verify_prefix(&held.body, &a);

    let queued = mcp.begin("zerogrep_warm", project_a.clone()).await?;
    let other = mcp
        .begin("zerogrep_warm", value!({"session_id":"proj-b"}))
        .await?;
    let second = mcp.http().await?.acknowledge().await?;
    verify_prefix(&second, &b);
    assert!(mcp.finish(other).await?.contains("proj-b"));

    held.acknowledge().await?;
    let next = mcp.http().await?;
    verify_prefix(&next.body, &a);
    mcp.finish(first).await?;
    next.acknowledge().await?;
    mcp.finish(queued).await?;
    assert_eq!(
        mcp.status("zerogrep_session_status", project_a)
            .await?
            .calls,
        2
    );

    sweeps(&mut mcp).await?;
    verify_tasks(&mut mcp).await?;
    mcp.close().await
}

#[tokio::test]
async fn fresh_process_keeps_the_exact_warm_prefix_and_appends_both_deltas() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    let docs = root(dir, "docs", "README.md", "# Before\n")?;
    let cli = root(dir, "cli", "core.rs", "fn lookup() {}\n")?;
    let mut mcp = Pipe::start(dir, &mock).await?;
    let target = value!({"session_id":"survivor"});
    let create = value!({"session_id":"survivor","roots":[(docs)]});
    let initial = mcp.status("zerogrep_session_create", create).await?;
    mcp.login().await?;
    let warm = mcp.begin("zerogrep_warm", target.clone()).await?;
    let original = mcp.http().await?.acknowledge().await?;
    mcp.finish(warm).await?;
    verify_prefix(&original, &initial);

    let add = value!({"session_id":"survivor","root":(cli)});
    let extended = mcp.status("zerogrep_session_add_root", add).await?;
    assert_eq!(extended.delta_count, 1);
    assert_eq!(extended.prefix_sha256, initial.prefix_sha256);
    fs::write(dir.join("docs/README.md"), "# After\n")?;
    let refresh = mcp.begin("zerogrep_warm", target.clone()).await?;
    let refreshed = mcp.http().await?.acknowledge().await?;
    mcp.finish(refresh).await?;
    verify_prefix(&refreshed, &initial);
    let tail = string(&messages(&refreshed)[2], "content");
    let (deltas, _) = tail.split_once("</deltas>").unwrap();
    let (first, second) = deltas.split_once("<delta rev=\"2\">").unwrap();
    assert!(first.contains("<delta rev=\"1\">") && first.contains("fn lookup"));
    assert!(second.contains("+# After"), "{tail}");
    let saved = mcp
        .status("zerogrep_session_status", target.clone())
        .await?;
    assert_eq!(saved.delta_count, 2);
    mcp.close().await?;

    let mut restarted = Pipe::start(dir, &mock).await?;
    assert_locked(&mut restarted, &target).await?;
    restarted.login().await?;
    let request = brief(&mut restarted, "survivor", "Explain lookup", "cli/core.rs").await?;
    verify_prefix(&request, &initial);
    assert_eq!(
        string(&request, "prompt_cache_key").as_bytes(),
        string(&original, "prompt_cache_key").as_bytes()
    );
    assert_eq!(&messages(&request)[..2], &messages(&original)[..2]);
    let restored = string(&messages(&request)[2], "content");
    assert_eq!(restored.split_once("</deltas>").unwrap().0, deltas);
    let status = restarted.status("zerogrep_session_status", target).await?;
    assert_eq!(status.prefix_sha256, initial.prefix_sha256);
    assert_eq!(status.delta_count, 2);
    restarted.close().await
}

#[tokio::test]
async fn cancelled_request_releases_its_session_and_closes_the_http_call() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    let docs = root(dir, "docs", "core.rs", "fn lookup() {}\n")?;
    let mut mcp = Pipe::start(dir, &mock).await?;
    let args = value!({"session_id":"cancel","roots":[(docs)]});
    mcp.status("zerogrep_session_create", args).await?;
    mcp.login().await?;
    let target = value!({"session_id":"cancel"});
    let id = mcp.begin("zerogrep_warm", target.clone()).await?;
    let mut held = mcp.http().await?;
    mcp.call("zerogrep_logout", value!({})).await?;
    // A new request must fail before queuing on the in-flight session.
    assert_locked(&mut mcp, &target).await?;
    mcp.send(
        value!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":(id)}}),
    )
    .await?;
    let closed = timeout(WAIT, held.socket.read(&mut [0])).await?;
    match closed {
        Ok(0) => {}
        Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
        other => panic!("expected dropped HTTP request, got {other:?}"),
    }
    let status = mcp.status("zerogrep_session_status", target).await?;
    assert_eq!(status.calls, 0);
    mcp.close().await
}

#[tokio::test]
async fn stdin_eof_cancels_a_stalled_subq_request_and_exits_cleanly() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let mock = loopback(dir).await?;
    let docs = root(dir, "docs", "core.rs", "fn lookup() {}\n")?;
    let mut mcp = Pipe::start(dir, &mock).await?;
    mcp.login().await?;
    mcp.begin("zerogrep_warm", value!({"roots":[(docs)]}))
        .await?;
    let mut held = mcp.http().await?;
    // No response or cancellation notification. Dropping stdin must stop the call.
    timeout(Duration::from_secs(6), mcp.close()).await??;
    match timeout(WAIT, held.socket.read(&mut [0])).await? {
        Ok(0) => {}
        Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
        other => panic!("expected dropped HTTP request, got {other:?}"),
    }
    Ok(())
}

#[tokio::test]
async fn process_cancellation_exits_cleanly_with_stdin_open() -> eyre::Result<()> {
    let temp = tempfile::tempdir()?;
    let mock = loopback(temp.path()).await?;
    let server = Pipe::start_with_options(
        temp.path(),
        &mock,
        &["--stop-after-duration", "1s", "--output-format", "csv"],
    )
    .await?;
    server.wait_for_shutdown().await
}
