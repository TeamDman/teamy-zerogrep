use super::MockServer;
use super::Reply;
use super::logged_in;
use facet_value::Value;
use facet_value::value;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::credentials::AuthSessionStore;
use teamy_zerogrep::credentials::CredentialError;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::ReasoningEffort;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::domain::SessionId;
use teamy_zerogrep::domain::SessionTarget;
use teamy_zerogrep::operations::*;
use teamy_zerogrep::paths::APP_CACHE_ENV_VAR;
use teamy_zerogrep::paths::APP_HOME_ENV_VAR;
use teamy_zerogrep::paths::AppHome;
use teamy_zerogrep::paths::CacheHome;
use teamy_zerogrep::session::SessionStore;
use teamy_zerogrep::subq::DEFAULT_FIRST_TOKEN_TIMEOUT_SECS;
use teamy_zerogrep::subq::SubqError;
use teamy_zerogrep::subq::SubqRuntime;
use teamy_zerogrep::subq::assert_strict_schema;
use tokio::process::Command;
use tokio::sync::Notify;
use tokio::time;

const EFFORT: ReasoningEffort = ReasoningEffort::Low;

fn config(server: &MockServer) -> AppConfig {
    let mut config = AppConfig::default();
    config.values.subq_base_url.clone_from(&server.base_url);
    config
}
fn roots(dir: &Path, multi: bool) -> eyre::Result<RootSet> {
    let mut roots = Vec::new();
    for label in ["peer", "dep"].into_iter().take(if multi { 2 } else { 1 }) {
        let path = dir.join(label);
        fs::create_dir_all(&path)?;
        fs::write(path.join("core.rs"), "fn lookup() {}\n")?;
        let role = if label == "peer" {
            RootRole::Peer
        } else {
            RootRole::Dependency
        };
        let mut root = NamedRoot::parse_cli_spec(&format!("{label}={}", path.display()), role)?;
        if !multi {
            root.snapshot_prefix.clear();
        }
        roots.push(root);
    }
    RootSet::new(roots)
}

fn answer(file: &str, kind: &str, quote: &str) -> Reply {
    let symbol = if quote.is_empty() { "" } else { "lookup" };
    let mut finding = value!({
        "kind": (kind), "claim":"lookup is defined", "detail":"", "commits":[],
        "citations":[
            {"file":(file),"quote":(quote),"symbol":(symbol),"why":"definition","start_line":1,"end_line":1},
            {"file":"invented.rs","quote":"missing","symbol":"","why":"","start_line":3,"end_line":3}
        ]
    });
    let fields = finding.as_object_mut().unwrap();
    match kind {
        "caller" => {
            fields.insert("likely_breaks", true);
        }
        "invariant" => {
            fields.insert("status", "violated");
            fields.insert("invariant", "Use the same lookup.");
        }
        _ => {}
    }
    let mut raw = value!({
        "abstain":false, "abstain_reason":"", "summary":"Look at lookup.",
        "plan_steps":["check lookup"], "findings":[(finding)]
    });
    let fields = raw.as_object_mut().unwrap();
    match kind {
        "caller" => {
            fields.insert("risk_level", "medium");
        }
        "overreach" | "parity_gap" => {
            fields.insert("verdict", "revise");
            fields.insert("recommended_tests", value!(["tests/core.rs"]));
        }
        _ => {}
    }
    let response = value!({
        "choices":[{"delta":{"content":(facet_json::to_string(&raw).unwrap())},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":1000,"completion_tokens":81,"prompt_tokens_details":{"cached_tokens":750}}
    });
    let event = facet_json::to_string(&response).unwrap();
    Reply::stream(&format!("data: {event}\n\ndata: [DONE]\n\n"))
}

fn gate() -> Reply {
    Reply::json(
        200,
        r#"{"usage":{"input_tokens":50,"output_tokens":10},"answers":{"rel_0":{"noul":0.94},"sup_0":{"noul":0.91},"sev_0":{"score":2},"sufficient_evidence":{"noul":0.95}}}"#,
    )
}

fn route_choice(route: &str) -> Reply {
    Reply::json(200,facet_json::to_string(&value!({"answers":{"route":{"choice":(route),"confidence":0.9},"primitive":{"choice":"surgical_brief"}}})).unwrap())
}
fn query(body: &Value) -> &str {
    body.as_object().unwrap()["messages"]
        .as_array()
        .unwrap()
        .iter()
        .last()
        .unwrap()
        .as_object()
        .unwrap()["content"]
        .as_string()
        .unwrap()
        .as_str()
}

fn assert_login_error<T: std::fmt::Debug>(result: eyre::Result<T>) {
    let error = result.unwrap_err();
    assert!(
        matches!(
            error.downcast_ref::<SubqError>(),
            Some(SubqError::Auth(CredentialError::NotLoggedIn))
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn all_paid_paths_require_login_before_touching_state() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![]).await?;
            let temp = tempfile::tempdir()?;
            let cache = CacheHome(temp.path().join("cache"));
            let rt = SubqRuntime::from_config(
                &config(&server),
                &cache,
                Arc::new(AuthSessionStore::default()),
            )?;
            let target = SessionTarget::Named(SessionId::new("unavailable")?);
            macro_rules! check {
                ($op:ident, $request:ident, $($field:ident : $value:expr),+ $(,)?) => {
                    assert_login_error($op($request {
                        target: target.clone(),
                        state_dir: None,
                        effort: EFFORT,
                        $($field: $value,)+
                    }, &rt, &c).await);
                };
            }
            check!(brief, BriefRequest, task: "inspect".into());
            check!(blast, BlastRequest, diff_or_plan: String::new());
            check!(invariants, InvariantsRequest, diff_or_plan: String::new());
            check!(archaeology, ArchaeologyRequest, question: "why?".into());
            check!(verify_change, VerifyRequest, task: String::new(), diff: String::new());
            check!(
                locate, LocateRequest, task: "fix it".into(),
                deep: true, precise: false, hydrate: false, max_files: None,
            );
            check!(sweep, SweepRequest, rule: "flag it".into(), under: None, confirm: true);
            check!(ask, AskRequest, task: "find the callers".into());
            assert_login_error(
                route(
                    RouteRequest {
                        target: target.clone(),
                        state_dir: None,
                        task: "find the callers".into(),
                    },
                    &rt,
                    &c,
                )
                .await,
            );
            assert!(server.requests().is_empty());
            assert!(!cache.0.join("sessions").exists());
            Ok(())
        })
        .await
}

#[tokio::test]
async fn local_commands_search_all_roots_before_auth() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![]).await?;
            let temp = tempfile::tempdir()?;
            let cache = CacheHome(temp.path().join("cache"));
            let rt = SubqRuntime::from_config(
                &config(&server),
                &cache,
                Arc::new(AuthSessionStore::default()),
            )?;
            let target = SessionTarget::AdHoc(roots(temp.path(), true)?);
            fs::write(temp.path().join("peer/.env"), "lookup")?;
            let route = route(
                RouteRequest {
                    target: target.clone(),
                    state_dir: None,
                    task: "lookup".into(),
                },
                &rt,
                &c,
            )
            .await?;
            assert_eq!(route.route.route, "local_rg");
            assert!(!route.route.used_snap);
            let AskReport::Brief(report) = ask(
                AskRequest {
                    target: target.clone(),
                    state_dir: None,
                    task: "lookup".into(),
                    effort: EFFORT,
                },
                &rt,
                &c,
            )
            .await?
            else {
                panic!("expected local matches")
            };
            assert_eq!(report.local_matches.len(), 2);
            assert!(report.local_matches.iter().any(|m| m.path == "dep/core.rs"));
            assert!(report.usage.cost_usd.abs() < f64::EPSILON);
            assert_login_error(
                ask(
                    AskRequest {
                        target,
                        state_dir: None,
                        task: "unknownName".into(),
                        effort: EFFORT,
                    },
                    &rt,
                    &c,
                )
                .await,
            );
            assert!(server.requests().is_empty());
            assert!(!cache.0.join("sessions").exists());
            Ok(())
        })
        .await
}

#[tokio::test]
async fn brief_and_verify_enforce_configured_first_answer_deadline() -> eyre::Result<()> {
    async fn expect_deadline(
        server: &MockServer,
        expected_secs: u64,
        call: impl Future<Output = eyre::Result<OmniscientBrief>>,
    ) -> eyre::Result<()> {
        tokio::pin!(call);
        tokio::select! {
            result = &mut call => {
                eyre::bail!("unexpected completion before mock reply: {result:?}");
            }
            () = server.received.notified() => {}
        }
        // Keep the real clock for file and socket setup. Skip only the stalled response.
        time::pause();
        let started = time::Instant::now();
        let result = time::timeout(Duration::from_secs(expected_secs + 1), call).await;
        let elapsed = started.elapsed();
        time::resume();
        let error = result?.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<SubqError>(),
                Some(SubqError::Deadline { .. })
            ),
            "{error:?}"
        );
        assert!(
            elapsed >= Duration::from_secs(expected_secs.saturating_sub(1)),
            "{elapsed:?}"
        );
        Ok(())
    }

    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let closed = Arc::new(Notify::new());
            let stalled = || Reply::stream("").stall(&closed);
            let server = MockServer::start(vec![stalled(), stalled(), stalled()]).await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let default_secs = DEFAULT_FIRST_TOKEN_TIMEOUT_SECS;
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, false)?);
            let request = BriefRequest {
                target: target.clone(),
                state_dir: None,
                effort: EFFORT,
                task: "fix lookup".into(),
            };
            expect_deadline(&server, default_secs, brief(request, &rt, &c)).await?;
            let request = VerifyRequest {
                target: target.clone(),
                state_dir: None,
                effort: EFFORT,
                task: "review lookup".into(),
                diff: "diff --git a/core.rs b/core.rs".into(),
            };
            expect_deadline(&server, default_secs, verify_change(request, &rt, &c)).await?;

            // Explicit config override adjusts the first-token deadline without changing defaults.
            let mut custom_cfg = config(&server);
            custom_cfg.values.first_token_timeout_secs = Some(120);
            let custom_rt = SubqRuntime::from_config(
                &custom_cfg,
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let request = BriefRequest {
                target,
                state_dir: None,
                effort: EFFORT,
                task: "fix lookup custom".into(),
            };
            expect_deadline(&server, 120, brief(request, &custom_rt, &c)).await?;
            assert_eq!(server.requests().len(), 3);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn cached_primitives_verify_adjudicate_and_account_across_roots() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let replies = ["edit_target", "caller", "invariant", "origin"]
                .into_iter()
                .flat_map(|kind| [answer("dep/core.rs", kind, "fn lookup() {}"), gate()])
                .collect();
            let server = MockServer::start(replies).await?;
            let temp = tempfile::tempdir()?;
            let home = CacheHome(temp.path().join("cache"));
            let rt = SubqRuntime::from_config(&config(&server), &home, logged_in(&c).await?)?;
            let roots = roots(temp.path(), true)?;
            fs::create_dir_all(temp.path().join("dep/tests"))?;
            fs::write(
                temp.path().join("dep/tests/core.rs"),
                "fn test_lookup(){lookup();}\n",
            )?;
            let id = SessionId::auto_from_roots(roots.as_slice());
            let target = SessionTarget::Named(id.clone());
            let first = brief(
                BriefRequest {
                    target: SessionTarget::AdHoc(roots),
                    state_dir: None,
                    effort: EFFORT,
                    task: "fix lookup".into(),
                },
                &rt,
                &c,
            )
            .await?;
            assert_eq!(first.related_tests, ["dep/tests/core.rs"]);
            let second = blast(
                BlastRequest {
                    target: target.clone(),
                    state_dir: None,
                    effort: EFFORT,
                    diff_or_plan: concat!(
                        "diff --git a/peer/.env b/peer/.env\n+DB_PASSWORD=supersecret\n",
                        "diff --git a/dep/core.rs b/dep/core.rs\n-fn lookup() {}\n"
                    )
                    .into(),
                },
                &rt,
                &c,
            )
            .await?;
            let third = invariants(
                InvariantsRequest {
                    target: target.clone(),
                    state_dir: None,
                    effort: EFFORT,
                    diff_or_plan: concat!(
                        "--- a/peer/.ENV.local\n+++ b/peer/.ENV.local\n+DB_PASSWORD=supersecret\n",
                        "--- a/dep/core.rs\n+++ b/dep/core.rs\n+fn lookup() {}\n"
                    )
                    .into(),
                },
                &rt,
                &c,
            )
            .await?;
            let fourth = archaeology(
                ArchaeologyRequest {
                    target,
                    state_dir: None,
                    effort: EFFORT,
                    question: "why lookup?".into(),
                },
                &rt,
                &c,
            )
            .await?;
            assert_eq!(third.findings[0].severity.as_deref(), Some("High"));
            for request in server.requests().iter().skip(2).step_by(2).take(2) {
                let task = query(&request.body);
                assert!(!task.contains("supersecret"));
                assert!(task.contains("dep/core.rs"));
            }
            assert_session_usage(&server, &home, &id, [first, second, third, fourth])?;
            Ok(())
        })
        .await
}

fn assert_session_usage(
    server: &MockServer,
    home: &CacheHome,
    id: &SessionId,
    reports: [OmniscientBrief; 4],
) -> eyre::Result<()> {
    let store = SessionStore::new(home, None)?;
    let saved = store.load(id)?;
    let key = saved.prompt_cache_key();
    let requests = server.requests();
    assert_eq!(requests.len(), 8);
    let mut cost = 0.0;
    for (i, report) in reports.into_iter().enumerate() {
        assert!(!report.abstained);
        assert_eq!(report.grounding.exact, 1);
        assert_eq!(report.quarantined.len(), 1);
        assert_eq!(report.findings.len(), 1);
        assert!(report.adjudication.adjudicated);
        assert_eq!(report.findings[0].citations.len(), 1);
        assert!(
            report.findings[0].citations[0]
                .snippet
                .as_deref()
                .unwrap()
                .contains("fn lookup")
        );
        assert!(report.to_markdown(32_000).contains("dep/core.rs"));
        assert_eq!(report.usage.cached_tokens, 750);
        cost += report.usage.cost_usd;
        let request = requests[2 * i].body.as_object().unwrap();
        assert_eq!(request["stream"], value!(true));
        assert_eq!(request["stream_options"], value!({"include_usage":true}));
        assert_eq!(
            request["prompt_cache_key"].as_string().unwrap().as_str(),
            key.as_str()
        );
        let contract = request["response_format"].as_object().unwrap()["json_schema"]
            .as_object()
            .unwrap();
        assert_eq!(
            contract["name"].as_string().unwrap().as_str(),
            format!("zerogrep_{}", report.primitive)
        );
        assert_strict_schema(&contract["schema"])?;
        assert!(query(&requests[2 * i].body).contains(&report.task));
    }
    assert_eq!(saved.state.stats.calls, 4);
    assert!(saved.status().warmed);
    assert_eq!(saved.state.stats.prompt_tokens, 4000);
    assert!((saved.state.stats.cost_usd - cost).abs() < 1e-9);
    assert_eq!(
        fs::read_to_string(store.path(id).join("ledger.jsonl"))?
            .lines()
            .count(),
        8
    );
    Ok(())
}

async fn initialize_git(dir: &Path) -> eyre::Result<()> {
    fs::write(dir.join("Cargo.lock"), "old lockfile\n")?;
    for args in [
        &["init", "--quiet"][..],
        &["add", "core.rs", "Cargo.lock"],
        &[
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "initial",
        ],
    ] {
        let result = Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .await?;
        eyre::ensure!(result.status.success(), "{result:?}");
    }
    Ok(())
}

#[tokio::test]
async fn live_review_distinguishes_clean_missing_and_grounded_changes() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                answer("peer/core.rs", "overreach", "fictional line"),
                answer("peer/core.rs", "overreach", "fn lookup() { changed(); }"),
                answer("dep/new.rs", "caller", "fn lookup() {}"),
                gate(),
                answer("dep/new.rs", "invariant", "fn lookup() {}"),
                gate(),
            ])
            .await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, true)?);
            let request = VerifyRequest {
                target: target.clone(),
                state_dir: None,
                effort: EFFORT,
                task: "fix lookup".into(),
                diff: String::new(),
            };
            let unavailable = verify_change(request.clone(), &rt, &c).await?;
            assert!(unavailable.abstained);
            assert_eq!(unavailable.verdict.as_deref(), Some("revise"));
            initialize_git(&dir.join("peer")).await?;
            initialize_git(&dir.join("dep")).await?;
            let clean = verify_change(request.clone(), &rt, &c).await?;
            assert_eq!(clean.verdict.as_deref(), Some("pass"));
            assert!(!clean.abstained);
            assert!(server.requests().is_empty());
            fs::write(dir.join("peer/core.rs"), "fn lookup() { changed(); }\n")?;
            fs::write(dir.join("peer/Cargo.lock"), "updated lockfile\n")?;
            fs::write(dir.join("dep/new.rs"), "fn lookup() {}\n")?;
            fs::write(dir.join("dep/.env"), "secret_untouched")?;
            let pass = verify_change(request.clone(), &rt, &c).await?;
            assert_eq!(pass.verdict.as_deref(), Some("pass"));
            assert_eq!(pass.quarantined.len(), 2);
            let revise = verify_change(request, &rt, &c).await?;
            assert_eq!(revise.verdict.as_deref(), Some("revise"));
            assert_eq!(revise.grounding.exact, 1);
            assert!(!revise.adjudication.adjudicated);
            let blast = blast(
                BlastRequest {
                    target: target.clone(),
                    state_dir: None,
                    effort: EFFORT,
                    diff_or_plan: String::new(),
                },
                &rt,
                &c,
            )
            .await?;
            let inv = invariants(
                InvariantsRequest {
                    target,
                    state_dir: None,
                    effort: EFFORT,
                    diff_or_plan: "  ".into(),
                },
                &rt,
                &c,
            )
            .await?;
            for report in [blast, inv] {
                assert!(report.task.contains("b/peer/core.rs"));
                assert!(report.task.contains("b/dep/new.rs"));
                assert!(!report.task.contains("secret_untouched"));
            }
            let requests = server.requests();
            assert_eq!(requests.len(), 6);
            assert_eq!(
                requests[0].body.as_object().unwrap()["stream"],
                value!(true)
            );
            let text = query(&requests[0].body);
            for expected in [
                "<unified_diff>",
                "b/peer/Cargo.lock",
                "b/peer/core.rs",
                "b/dep/new.rs",
                "1| fn lookup() { changed(); }",
                "<focus_pack",
            ] {
                assert!(text.contains(expected), "{text}");
            }
            assert!(!text.contains("secret_untouched"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn supplied_diff_filters_secret_sections_before_review_and_scopes_ranges() -> eyre::Result<()>
{
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![answer("other.rs", "overreach", "")]).await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let mut request = VerifyRequest {
                target: SessionTarget::AdHoc(roots(dir, false)?),
                state_dir: None,
                effort: EFFORT,
                task: "review lookup".into(),
                diff: concat!(
                    "diff --git a/foo.txt b/.env\nrename from foo.txt\nrename to .env\n",
                    "@@ -1 +1 @@\n+DB_PASSWORD=supersecret\n",
                    "--- a/.ENV.local\n+++ b/.ENV.local\n@@ -1 +1 @@\n+DB_PASSWORD=supersecret\n",
                    "diff --git a/trace.har b/trace.har\n@@ -1 +1 @@\n+leaked_archive\n",
                )
                .into(),
            };
            fs::write(dir.join("peer/other.rs"), "fn other() {}\n")?;
            let empty = verify_change(request.clone(), &rt, &c).await?;
            assert!(empty.abstained);
            assert_eq!(empty.verdict.as_deref(), Some("revise"));
            assert!(server.requests().is_empty());
            request
                .diff
                .push_str("--- a/core.rs\n+++ b/core.rs\n@@ -1 +1 @@\n+fn lookup() {}\n");
            let report = verify_change(request, &rt, &c).await?;
            let requests = server.requests();
            assert_eq!(requests.len(), 1);
            let text = query(&requests[0].body);
            assert!(text.contains("+fn lookup() {}"));
            for secret in [
                "supersecret",
                "DB_PASSWORD",
                ".env",
                ".ENV.local",
                "trace.har",
                "leaked_archive",
            ] {
                assert!(!text.contains(secret), "{secret}");
            }
            assert!(
                report
                    .quarantined
                    .iter()
                    .any(|v| v.reason.contains("outside packed context"))
            );
            assert_eq!(report.verdict.as_deref(), Some("pass"));
            assert!(report.adjudication.note.contains("Filtered 3"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn incomplete_git_inspection_abstains_or_discloses_partial_review() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server =
                MockServer::start(vec![answer("peer/new.rs", "overreach", "not found")]).await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let targets = roots(dir, true)?;
            let mut request = VerifyRequest {
                target: SessionTarget::AdHoc(targets.clone()),
                state_dir: None,
                effort: EFFORT,
                task: "review lookup".into(),
                diff: String::new(),
            };
            let peer = dir.join("peer");
            fs::remove_file(peer.join("core.rs"))?;
            let init = Command::new("git")
                .current_dir(&peer)
                .args(["init", "--quiet"])
                .output()
                .await?;
            eyre::ensure!(init.status.success(), "{init:?}");
            let partial = verify_change(request.clone(), &rt, &c).await?;
            assert!(partial.abstained && partial.abstain_reason.contains("dep"));
            assert_eq!(partial.verdict.as_deref(), Some("revise"));
            assert!(partial.summary.contains("Git inspection failed"));
            fs::write(peer.join("huge.rs"), vec![b'x'; (1 << 20) + 1])?;
            request.target =
                SessionTarget::AdHoc(RootSet::new(vec![targets.as_slice()[0].clone()])?);
            let skipped = verify_change(request.clone(), &rt, &c).await?;
            assert!(skipped.abstained && skipped.abstain_reason.contains("huge.rs"));
            assert_eq!(skipped.verdict.as_deref(), Some("revise"));
            assert!(skipped.summary.contains("Skipped untracked"));
            assert!(server.requests().is_empty());

            request.target = SessionTarget::AdHoc(targets);
            fs::write(
                peer.join("new.rs"),
                format!("// {}\n", "a".repeat(105)).repeat(401),
            )?;
            let reviewed = verify_change(request, &rt, &c).await?;
            let requests = server.requests();
            let text = query(&requests[0].body);
            assert!(text.contains("<coverage_warnings>"));
            for message in [
                "Git inspection failed for dep",
                "huge.rs",
                "400 lines",
                "new.rs",
                "truncated to 40000 characters",
            ] {
                assert!(text.contains(message), "{message}");
                assert!(reviewed.adjudication.note.contains(message), "{message}");
            }
            Ok(())
        })
        .await
}

#[tokio::test]
async fn verify_large_source_uses_live_hunk_numbers_and_redacts_inline_secrets() -> eyre::Result<()>
{
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server =
                MockServer::start(vec![answer("core.rs", "overreach", "not found")]).await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, false)?);
            let mut text = "fn before() {}\n".repeat(12000);
            text.push_str("fn lookup() {}\n");
            fs::write(dir.join("peer/core.rs"), text)?;
            let diff = concat!(
                "diff --git a/core.rs b/core.rs\n",
                "@@ -12001 +12001 @@\n",
                "+fn lookup() {} // ghp_abcdefghijklmnopqrstuvwxyzABCDEFGHIJ"
            )
            .to_owned();
            verify_change(
                VerifyRequest {
                    target,
                    state_dir: None,
                    effort: EFFORT,
                    task: String::new(),
                    diff,
                },
                &rt,
                &c,
            )
            .await?;
            let requests = server.requests();
            let text = query(&requests[0].body);
            assert!(text.contains("sliced=\"around_diff\""));
            assert!(text.contains("12001| fn lookup()"));
            assert!(!text.contains("ghp_"));
            assert!(!text.contains("\n1| fn before"));
            Ok(())
        })
        .await
}

fn scores() -> Reply {
    Reply::json(
        200,
        r#"{"answers":{"q0":{"noul":0.94},"q1":{"noul":0.81},"q2":{"noul":0.92}}}"#,
    )
}

#[tokio::test]
async fn local_miss_routes_once_to_locate_or_a_grounded_brief() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                route_choice("locate"),
                scores(),
                scores(),
                route_choice("savant_ram"),
                answer("core.rs", "edit_target", "fn lookup() {}"),
                gate(),
            ])
            .await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let rt = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, false)?);
            let request = AskRequest {
                target,
                state_dir: None,
                effort: EFFORT,
                task: "missingSymbol".into(),
            };
            let AskReport::Locate { result, route, .. } = ask(request.clone(), &rt, &c).await?
            else {
                panic!("expected locate")
            };
            assert!(route.used_snap);
            assert_eq!(result.files[0].path, "core.rs");
            let AskReport::Brief(report) = ask(request, &rt, &c).await? else {
                panic!("expected brief")
            };
            assert_eq!(report.findings.len(), 1);
            assert_eq!(report.route.unwrap().route, "savant_ram");
            assert_eq!(server.requests().len(), 6);
            Ok(())
        })
        .await
}

fn binary(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"));
    cmd.current_dir(dir)
        .env(APP_HOME_ENV_VAR, dir.join("home"))
        .env(APP_CACHE_ENV_VAR, dir.join("cache"))
        .env("SUBQ_API_KEY", "test-loopback");
    cmd
}

#[tokio::test]
async fn analysis_cli_help_and_json() -> eyre::Result<()> {
    let server = MockServer::start(vec![
        scores(),
        scores(),
        scores(),
        answer("core.rs", "edit_target", "fn lookup() {}"),
        gate(),
        answer("core.rs", "overreach", "fn lookup() {}"),
        answer("core.rs", "caller", "fn lookup() {}"),
        gate(),
        answer("core.rs", "invariant", "fn lookup() {}"),
        gate(),
        answer("core.rs", "origin", "fn lookup() {}"),
        gate(),
    ])
    .await?;
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    let set = roots(dir, false)?;
    let id = SessionId::auto_from_roots(set.as_slice());
    let home = AppHome(dir.join("home"));
    config(&server).save(&home)?;
    let commands = [
        &[
            "locate",
            "--task",
            "fix lookup",
            "--no-deep",
            "--max-files",
            "1",
        ][..],
        &["sweep", "flag empty bodies"],
        &["brief", "fix lookup"],
        &[
            "verify",
            "--task",
            "fix lookup",
            "--diff",
            "diff --git a/core.rs b/core.rs",
        ],
        &["blast", "--diff-or-plan", "remove lookup"],
        &["invariants", "--diff-or-plan", "change lookup"],
        &["archaeology", "why lookup?"],
        &["route", "lookup"],
        &["ask", "--task", "lookup"],
    ];
    for args in commands {
        let help = binary(dir).args([args[0], "--help"]).output().await?;
        assert!(help.status.success(), "{args:?} {help:?}");
        let text = String::from_utf8_lossy(&help.stdout);
        assert!(
            text.contains("--root") && text.contains("--session"),
            "{args:?} {text}"
        );
        let mut cmd = binary(dir);
        cmd.args(["--output-format", "json"])
            .args(args)
            .args(["--state-dir", "sessions"]);
        if args[0] == "ask" || args[0] == "route" {
            cmd.env_remove("SUBQ_API_KEY")
                .args(["--session-id", id.as_str()]);
        } else {
            cmd.args(["--root", "peer"]);
        }
        let output = cmd.output().await?;
        assert!(
            output.status.success(),
            "{args:?} {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = facet_json::from_slice(&output.stdout)?;
        assert!(report.is_object(), "{report:?}");
        if args[0] == "ask" {
            assert!(String::from_utf8_lossy(&output.stdout).contains("fn lookup"));
        }
    }
    assert_eq!(server.requests().len(), 12);
    let no_target = binary(dir).args(["ask", "lookup"]).output().await?;
    assert!(!no_target.status.success());
    assert!(String::from_utf8_lossy(&no_target.stderr).contains("--root"));
    Ok(())
}

#[tokio::test]
async fn oversized_repository_falls_back_to_a_ranked_pack() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                scores(),
                answer("core.rs", "edit_target", "fn lookup() {}"),
                gate(),
            ])
            .await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let mut cfg = config(&server);
            cfg.values.max_context_tokens = 500;
            let rt = SubqRuntime::from_config(
                &cfg,
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, false)?);
            fs::write(dir.join("peer/large.rs"), "fn large() {}\n".repeat(1000))?;
            let report = brief(
                BriefRequest {
                    target,
                    state_dir: None,
                    task: "fix lookup".into(),
                    effort: EFFORT,
                },
                &rt,
                &c,
            )
            .await?;
            assert_eq!(
                report.cache["mode"].as_string().unwrap().as_str(),
                "focus_pack_fallback"
            );
            assert_eq!(report.findings.len(), 1);
            let requests = server.requests();
            assert_eq!(requests.len(), 3);
            assert!(query(&requests[1].body).contains("<focus_pack"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn failed_fallback_ranking_stops_before_savant() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![Reply::json(200, r#"{"answers":{}}"#)]).await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let mut cfg = config(&server);
            cfg.values.max_context_tokens = 500;
            let rt = SubqRuntime::from_config(
                &cfg,
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let target = SessionTarget::AdHoc(roots(dir, false)?);
            fs::write(dir.join("peer/large.rs"), "fn large() {}\n".repeat(1000))?;
            let request = BriefRequest {
                target,
                state_dir: None,
                task: "fix lookup".into(),
                effort: EFFORT,
            };
            let error = brief(request, &rt, &c).await.unwrap_err().to_string();
            assert!(error.contains("fallback Snap ranking failed"), "{error}");
            assert!(error.contains("missing answer for q0"), "{error}");
            let requests = server.requests();
            assert_eq!(requests.len(), 1);
            assert_eq!(requests[0].path, "/v1/systemone");
            Ok(())
        })
        .await
}

#[tokio::test]
async fn clean_zero_violation_sweep_returns_without_escalating() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                route_choice("sweep"),
                Reply::json(200, r#"{"answers":{"q0":{"noul":0.1}}}"#),
            ])
            .await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let runtime = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let request = AskRequest {
                task: "Find all calls to removed functions".into(),
                target: SessionTarget::AdHoc(roots(dir, false)?),
                state_dir: None,
                effort: EFFORT,
            };
            let AskReport::Sweep { route, result, .. } = ask(request, &runtime, &c).await? else {
                panic!("expected clean zero-violation sweep report");
            };
            assert_eq!(route.route, "sweep");
            assert_eq!(result.flagged.len(), 0);
            assert_eq!(result.snap.errors, Vec::<String>::new());
            assert_eq!(server.requests().len(), 2);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn failed_sweep_escalates_to_a_grounded_brief() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![
                route_choice("sweep"),
                Reply::json(400, r#"{"error":"state too large"}"#),
                answer("core.rs", "edit_target", "fn lookup() {}"),
                gate(),
            ])
            .await?;
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let runtime = SubqRuntime::from_config(
                &config(&server),
                &CacheHome(dir.join("cache")),
                logged_in(&c).await?,
            )?;
            let request = AskRequest {
                task: "Find all calls to removed functions".into(),
                target: SessionTarget::AdHoc(roots(dir, false)?),
                state_dir: None,
                effort: EFFORT,
            };
            let AskReport::Brief(report) = ask(request, &runtime, &c).await? else {
                panic!("expected the fallback brief");
            };
            let info = report.route.unwrap();
            assert_eq!(info.route, "savant_ram");
            assert_eq!(info.primitive.as_deref(), Some("surgical_brief"));
            assert!(info.reason.contains("sweep found nothing"));
            assert!(report.adjudication.adjudicated);
            assert_eq!(report.findings.len(), 1);
            assert_eq!(server.requests().len(), 4);
            Ok(())
        })
        .await
}
