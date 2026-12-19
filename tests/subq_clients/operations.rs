use super::MockServer;
use super::ack;
use super::logged_in;
use facet_value::Value;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::config::CredentialProviderKind;
use teamy_zerogrep::credentials::AuthSessionStore;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::ReasoningEffort;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::domain::SessionId;
use teamy_zerogrep::domain::SessionTarget;
use teamy_zerogrep::operations::CalibrateReport;
use teamy_zerogrep::operations::CalibrateRequest;
use teamy_zerogrep::operations::WarmReport;
use teamy_zerogrep::operations::WarmRequest;
use teamy_zerogrep::operations::calibrate;
use teamy_zerogrep::operations::warm;
use teamy_zerogrep::packer::Calibration;
use teamy_zerogrep::packer::PackBudgetError;
use teamy_zerogrep::packer::PackConfig;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
use teamy_zerogrep::paths::AppHome;
use teamy_zerogrep::paths::CacheHome;
use teamy_zerogrep::session::SessionStore;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::subq::SubqRuntime;
use teamy_zerogrep::subq::constants::savant_cost_usd;
use tokio::process::Command;

fn config(server: &MockServer) -> AppConfig {
    let mut config = AppConfig::default();
    config.values.subq_base_url.clone_from(&server.base_url);
    config
}

fn fixture(dir: &Path) -> eyre::Result<RootSet> {
    let repo = dir.join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "fn original() {}\n".repeat(2_000))?;
    let peer = NamedRoot::parse_cli_spec(&format!("peer={}", repo.display()), RootRole::Peer)?;
    RootSet::new(vec![peer])
}

#[tokio::test]
async fn login_required_before_scanning_or_creating_a_session() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![]).await?;
            let tmp = tempfile::tempdir()?;
            let home = CacheHome(tmp.path().join("cache"));
            let runtime = SubqRuntime::from_config(
                &config(&server),
                &home,
                Arc::new(AuthSessionStore::default()),
            )?;
            let target = SessionTarget::AdHoc(fixture(tmp.path())?);
            let warm_error = warm(
                WarmRequest {
                    target: target.clone(),
                    state_dir: None,
                    effort: ReasoningEffort::Low,
                },
                &runtime,
                &c,
            )
            .await
            .unwrap_err();
            let calibration_error = calibrate(
                CalibrateRequest {
                    target,
                    state_dir: None,
                    persist: true,
                },
                &runtime,
                &c,
            )
            .await
            .unwrap_err();
            for error in [warm_error, calibration_error] {
                assert!(matches!(
                    error.downcast_ref::<SubqError>(),
                    Some(SubqError::Auth(CredentialError::NotLoggedIn))
                ));
                assert!(error.to_string().contains("--login"));
                assert!(error.to_string().contains("zerogrep_login"));
            }
            assert!(server.requests().is_empty());
            assert_eq!(
                SessionStore::new(&home, None)?.list()?,
                [] as [SessionId; 0]
            );
            assert!(!home.join("calibration.json").exists());
            Ok(())
        })
        .await
}

fn message_content(body: &Value, index: usize) -> &str {
    body.as_object().unwrap()["messages"].as_array().unwrap()[index]
        .as_object()
        .unwrap()["content"]
        .as_string()
        .unwrap()
        .as_str()
}

#[tokio::test]
async fn warm_checks_saved_roots_and_the_current_context_limit_before_sending() -> eyre::Result<()>
{
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![]).await?;
            let tmp = tempfile::tempdir()?;
            let home = CacheHome(tmp.path().join("cache"));
            let store = SessionStore::new(&home, None)?;
            let roots = fixture(tmp.path())?;
            let id = SessionId::auto_from_roots(roots.as_slice());
            let other = fixture(&tmp.path().join("unrelated"))?;
            store.create(id.clone(), PackConfig::new("other".into(), other), &c)?;
            let mut config = config(&server);
            config.values.max_context_tokens = 10;
            let runtime = SubqRuntime::from_config(&config, &home, logged_in(&c).await?)?;
            let request = WarmRequest {
                target: SessionTarget::AdHoc(roots),
                state_dir: None,
                effort: ReasoningEffort::Low,
            };
            let mismatch = warm(request, &runtime, &c).await.unwrap_err();
            assert!(mismatch.to_string().contains("requested roots"));
            let request = WarmRequest {
                target: SessionTarget::Named(id),
                state_dir: None,
                effort: ReasoningEffort::Low,
            };
            let budget = warm(request, &runtime, &c).await.unwrap_err();
            assert!(budget.is::<PackBudgetError>());
            assert!(server.requests().is_empty());
            Ok(())
        })
        .await
}

#[tokio::test]
async fn warm_records_usage_and_keeps_a_stable_prefix() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server =
                MockServer::start(vec![ack(1200, 800), ack(1250, 1000), ack(1250, 1200)]).await?;
            let tmp = tempfile::tempdir()?;
            let home = CacheHome(tmp.path().join("cache"));
            let runtime = SubqRuntime::from_config(&config(&server), &home, logged_in(&c).await?)?;
            let roots = fixture(tmp.path())?;
            let id = SessionId::auto_from_roots(roots.as_slice());
            let target = SessionTarget::AdHoc(roots);
            let first = warm(
                WarmRequest {
                    target: target.clone(),
                    state_dir: None,
                    effort: ReasoningEffort::Low,
                },
                &runtime,
                &c,
            )
            .await?;
            assert_eq!(first.status.session_id, id);
            let store = SessionStore::new(&home, None)?;
            let saved = store.load(&id)?;
            assert!(saved.status().warmed);
            let stats = &saved.state.stats;
            assert_eq!(stats.calls, 1);
            assert_eq!(stats.prompt_tokens, 1200);
            assert_eq!(stats.cached_tokens, 800);
            assert_eq!(stats.completion_tokens, 10);
            assert!((stats.cost_usd - savant_cost_usd(1200, 800, 10)).abs() < f64::EPSILON);
            let ledger = store.path(&id).join("ledger.jsonl");
            assert_eq!(fs::read_to_string(&ledger)?.lines().count(), 1);

            fs::write(tmp.path().join("repo/new.rs"), "fn edited() {}\n")?;
            let second = warm(
                WarmRequest {
                    target,
                    state_dir: None,
                    effort: ReasoningEffort::Low,
                },
                &runtime,
                &c,
            )
            .await?;
            assert_eq!(second.status.prefix_sha256, first.status.prefix_sha256);
            assert_eq!(
                second.status.prompt_cache_key,
                first.status.prompt_cache_key
            );
            assert_eq!(second.status.delta_count, 1);
            let third = warm(
                WarmRequest {
                    target: SessionTarget::by_id(id.clone()),
                    state_dir: None,
                    effort: ReasoningEffort::Low,
                },
                &runtime,
                &c,
            )
            .await?;
            assert_eq!(third.status.calls, 3);
            assert_eq!(third.status.delta_count, 1);
            assert_eq!(store.load(&id)?.state.stats.cached_tokens, 3000);
            let entries = fs::read_to_string(ledger)?;
            assert_eq!(entries.lines().count(), 3);
            assert!(!entries.contains("fn original"));
            let requests = server.requests();
            assert_eq!(requests.len(), 3);
            for request in &requests {
                let body = request.body.as_object().unwrap();
                assert_eq!(
                    body["prompt_cache_key"].as_string().unwrap().as_str(),
                    first.status.prompt_cache_key
                );
                let format = body["response_format"].as_object().unwrap();
                assert_eq!(
                    format["json_schema"].as_object().unwrap()["strict"].as_bool(),
                    Some(true)
                );
                assert_eq!(
                    body["reasoning_effort"].as_string().unwrap().as_str(),
                    "low"
                );
            }
            assert_eq!(
                message_content(&requests[0].body, 1),
                message_content(&requests[1].body, 1)
            );
            assert!(message_content(&requests[1].body, 2).contains("fn edited"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn calibration_uses_live_roots_or_frozen_snapshot_and_honors_persistence() -> eyre::Result<()>
{
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server =
                MockServer::start(vec![ack(515, 0), ack(8015, 0), ack(615, 0), ack(9615, 0)])
                    .await?;
            let tmp = tempfile::tempdir()?;
            let home = CacheHome(tmp.path().join("cache"));
            let runtime = SubqRuntime::from_config(&config(&server), &home, logged_in(&c).await?)?;
            let roots = fixture(tmp.path())?;
            let id = SessionId::new("frozen")?;
            let store = SessionStore::new(&home, None)?;
            store.create(
                id.clone(),
                PackConfig::new("sample".into(), roots.clone()),
                &c,
            )?;
            fs::write(
                tmp.path().join("repo/lib.rs"),
                "fn changed() {}\n".repeat(2000),
            )?;

            let request = CalibrateRequest {
                target: SessionTarget::AdHoc(roots),
                state_dir: None,
                persist: false,
            };
            let preview = calibrate(request, &runtime, &c).await?;
            assert!(!preview.persisted);
            assert!((preview.multiplier - 1.0).abs() < f64::EPSILON);
            assert!(!home.join("calibration.json").exists());

            let request = CalibrateRequest {
                target: SessionTarget::Named(id),
                state_dir: None,
                persist: true,
            };
            let report = calibrate(request, &runtime, &c).await?;
            assert!(report.persisted);
            assert!((report.multiplier - 1.2).abs() < f64::EPSILON);
            let saved = Calibration::load(&home)?;
            assert_eq!(saved.source, "live-two-point");
            assert!((saved.multiplier - report.multiplier).abs() < f64::EPSILON);
            let requests = server.requests();
            assert_eq!(requests.len(), 4);
            assert!(message_content(&requests[0].body, 0).contains("fn changed"));
            assert!(message_content(&requests[2].body, 0).contains("fn original"));
            Ok(())
        })
        .await
}

fn cli(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"));
    cmd.current_dir(dir)
        .env(APP_HOME_ENV_VAR, dir.join("home"))
        .env(APP_CACHE_ENV_VAR, dir.join("cache"))
        .env("SUBQ_API_KEY", "loopback-test-key");
    cmd
}

#[tokio::test]
async fn cli_login_policy_and_explicit_targeting() -> eyre::Result<()> {
    let server = MockServer::start(vec![ack(1200, 0), ack(515, 0), ack(8015, 0)]).await?;
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    fixture(dir)?;
    let home = AppHome(dir.join("home"));
    let mut config = config(&server);
    config.save(&home)?;
    for args in [
        &["warm"][..],
        &["calibrate", "--session", "demo", "--root", "repo"],
        &["warm", "--dep-root", "repo"],
    ] {
        let output = cli(dir).args(args).output().await?;
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--root"));
    }
    fs::create_dir(dir.join("dependency"))?;
    fs::write(dir.join("dependency/lib.rs"), "fn dependency() {}\n")?;
    let warm = cli(dir)
        .args([
            "warm",
            "--root",
            "repo",
            "--extra-repo",
            "dep=dependency",
            "--state-dir",
            "custom-sessions",
        ])
        .output()
        .await?;
    assert!(warm.status.success(), "{warm:?}");
    let report: WarmReport = facet_json::from_slice(&warm.stdout)?;
    assert!(report.status.warmed);
    assert_eq!(report.status.roots.as_slice()[1].role, RootRole::Dependency);
    assert!(
        dir.join("custom-sessions")
            .join(report.status.session_id.as_str())
            .join("session.json")
            .is_file()
    );
    let calibration = cli(dir)
        .args([
            "calibrate",
            "--session-id",
            report.status.session_id.as_str(),
            "--state-dir",
            "custom-sessions",
            "--login",
            "--no-persist",
        ])
        .output()
        .await?;
    assert!(calibration.status.success(), "{calibration:?}");
    assert!(!facet_json::from_slice::<CalibrateReport>(&calibration.stdout)?.persisted);
    assert!(!dir.join("cache/calibration.json").exists());
    let missing = cli(dir)
        .env_remove("SUBQ_API_KEY")
        .args(["warm", "--root", "repo"])
        .output()
        .await?;
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("--login"));
    let empty = cli(dir)
        .env("SUBQ_API_KEY", "")
        .args(["warm", "--root", "repo"])
        .output()
        .await?;
    assert!(!empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stderr).contains("--login"));
    let explicit = cli(dir)
        .env_remove("SUBQ_API_KEY")
        .args(["warm", "--root", "repo", "--login"])
        .output()
        .await?;
    assert!(!explicit.status.success());
    assert!(String::from_utf8_lossy(&explicit.stderr).contains("Set SUBQ_API_KEY"));
    config.values.credential.provider = CredentialProviderKind::TeamyBroker;
    config.save(&home)?;
    let broker = cli(dir)
        .args(["calibrate", "--root", "repo"])
        .output()
        .await?;
    assert!(!broker.status.success());
    let diagnostic = String::from_utf8_lossy(&broker.stderr);
    assert!(diagnostic.contains("--login") && diagnostic.contains("zerogrep_login"));
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert!(
        requests
            .iter()
            .all(|r| r.authorization == "Bearer loopback-test-key")
    );
    Ok(())
}
