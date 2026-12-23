use super::MockServer;
use super::Reply;
use super::logged_in;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use teamy_cancellation::CancellationScope;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::config::AppConfig;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::ReasoningEffort;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::domain::SessionId;
use teamy_zerogrep::domain::SessionTarget;
use teamy_zerogrep::index::RepoView;
use teamy_zerogrep::operations::LocateRequest;
use teamy_zerogrep::operations::SnapSweeper;
use teamy_zerogrep::operations::SweepCondition;
use teamy_zerogrep::operations::SweepRequest;
use teamy_zerogrep::operations::locate;
use teamy_zerogrep::operations::sweep;
use teamy_zerogrep::packer::PackConfig;
use teamy_zerogrep::paths::CacheHome;
use teamy_zerogrep::session::SessionStore;
use teamy_zerogrep::subq::SubqRuntime;

async fn fixture(
    dir: &Path,
    server: &MockServer,
    c: &CancellationScope,
) -> eyre::Result<(SubqRuntime, RootSet)> {
    let app = dir.join("app");
    let dep = dir.join("dep");
    fs::create_dir_all(app.join("src"))?;
    fs::create_dir_all(&dep)?;
    fs::write(
        app.join("src/lib.rs"),
        "pub fn lookup() {\n    let _marker = 12;\n}\nfn nearby() {}\n",
    )?;
    fs::write(app.join("src_backup.rs"), "fn ignored() {}\n")?;
    fs::write(app.join("README.md"), "# API\n")?;
    fs::write(dep.join("lib.rs"), "pub fn helper() {}\n")?;
    fs::write(dep.join(".env"), "DONT_SHARE=this")?;
    let roots = RootSet::new(vec![
        NamedRoot::parse_cli_spec(&format!("app={}", app.display()), RootRole::Peer)?,
        NamedRoot::parse_cli_spec(&format!("dep={}", dep.display()), RootRole::Dependency)?,
    ])?;
    let mut config = AppConfig::default();
    config.values.subq_base_url.clone_from(&server.base_url);
    let runtime =
        SubqRuntime::from_config(&config, &CacheHome(dir.join("cache")), logged_in(c).await?)?;
    Ok((runtime, roots))
}

// The lens and deep read start concurrently. Either request can arrive first.
fn reply(scores: &[f64], content: &Value) -> Reply {
    let mut answers = VObject::new();
    for (i, score) in scores.iter().enumerate() {
        answers.insert(format!("q{i}").as_str(), value!({"noul": (*score)}));
    }
    let message = facet_json::to_string(content).unwrap();
    let data = value!({
        "answers":(answers),
        "choices":[{"message":{"content":(message)},"finish_reason":"stop"}],
        "usage":{"input_tokens":500,"output_tokens":50,"prompt_tokens":500,"completion_tokens":50}
    });
    Reply::json(200, facet_json::to_string(&data).unwrap())
}

fn scores(values: &[f64]) -> Reply {
    reply(values, &value!({}))
}

fn choice() -> Reply {
    let answer = value!({"choice":"0","probabilities":{"0":0.9,"1":0.1}});
    let data = value!({"answers":{"primary":(answer.clone()),"context":(answer)},"usage":{"input_tokens":200}});
    Reply::json(200, facet_json::to_string(&data).unwrap())
}

fn locate_request(roots: RootSet) -> LocateRequest {
    LocateRequest {
        target: SessionTarget::AdHoc(roots),
        state_dir: None,
        task: "Fix lookup in app/src/lib.rs".into(),
        deep: false,
        precise: false,
        hydrate: false,
        max_files: Some(1),
        effort: ReasoningEffort::Low,
    }
}

#[tokio::test]
async fn fast_locate_splits_rejected_shards_and_hydrates_selected_file() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let answers = [0.1, 0.9, 0.2, 0.4];
            let server = MockServer::start(vec![
                Reply::json(413, "shard too large"),
                scores(&answers),
                scores(&answers),
                scores(&[0.9, 0.85, 0.95, 0.3, 0.2, 0.2, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1]),
                choice(),
                choice(),
                scores(&[0.9, 0.0]),
            ])
            .await?;
            let tmp = tempfile::tempdir()?;
            let (runtime, roots) = fixture(tmp.path(), &server, &c).await?;
            let mut request = locate_request(roots);
            request.hydrate = true;
            let report = locate(request, &runtime, &c).await?;
            assert_eq!(report.mode, "fast");
            assert_eq!(report.files_total, 4);
            assert_eq!(report.files.len(), 1);
            assert_eq!(report.files[0].path, "app/src/lib.rs");
            assert_eq!(report.files[0].lenses.len(), 3);
            assert!(report.files[0].nominated_by.iter().any(|s| s == "mention"));
            assert_eq!(report.snap.snap_calls, 6);
            assert!(report.snap.errors.is_empty(), "{:?}", report.snap.errors);
            assert_eq!(report.snap.questions, 22);
            assert!(report.cost_usd > 0.);
            assert!(report.to_markdown().contains("let _marker = 12;"));
            assert!(report.savant.is_none());
            let requests = server.requests();
            assert_eq!(requests.len(), 7);
            for request in &requests {
                assert_eq!(request.path, "/v1/systemone");
                assert!(!facet_json::to_string(&request.body)?.contains("DONT_SHARE"));
            }
            let split = facet_json::to_string(&requests[2].body)?;
            assert!(split.contains("dep/lib.rs"));
            assert!(split.contains("state.files[0]"));
            assert!(!split.contains("state.files[2]"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn deep_locate_reads_a_numbered_focus_pack_and_rejects_invented_paths() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let data = value!({"files":[
                {"file":"dep/lib.rs","why":"helper contract"},
                {"file":"made_up.rs","why":"fiction"}
            ]});
            let server = MockServer::start(vec![
                scores(&[0.1, 0.9, 0.3, 0.4]),
                reply(&[0.8; 12], &data),
                reply(&[0.8; 12], &data),
                choice(),
                choice(),
            ])
            .await?;
            let tmp = tempfile::tempdir()?;
            let (runtime, roots) = fixture(tmp.path(), &server, &c).await?;
            let mut request = locate_request(roots);
            request.deep = true;
            let report = locate(request, &runtime, &c).await?;
            assert_eq!(report.mode, "deep");
            assert_eq!(report.files[0].path, "dep/lib.rs");
            assert_eq!(report.files[0].source, "snap+savant");
            assert_eq!(report.savant.as_ref().unwrap().prompt_tokens, 500);
            assert!(report.cost_usd > report.snap.cost_usd);
            assert!(report.snap.errors.is_empty(), "{:?}", report.snap.errors);
            let requests = server.requests();
            let savant = requests
                .iter()
                .find(|r| r.path.ends_with("/chat/completions"))
                .unwrap();
            let body = facet_json::to_string(&savant.body)?;
            for expected in [
                "<focus_pack",
                "<directory_tree>",
                "app/src/lib.rs",
                "dep/lib.rs",
                "1| pub fn lookup",
                "localization",
            ] {
                assert!(body.contains(expected), "missing {expected}");
            }
            assert!(!body.contains("DONT_SHARE"));
            assert!(!report.to_markdown().contains("made_up.rs"));
            Ok(())
        })
        .await
}

#[tokio::test]
async fn precise_locate_replaces_deep_and_puts_edits_before_context() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let data = value!({"files":[
                {"file":"app/src/lib.rs","role":"context","why":"caller"},
                {"file":"fake.rs","role":"edit","why":"invalid"},
                {"file":"dep/lib.rs","role":"edit","why":"fix helper"}
            ]});
            let server = MockServer::start(vec![
                scores(&[0.1, 0.9, 0.3, 0.4]),
                scores(&[0.8; 12]),
                choice(),
                choice(),
                reply(&[], &data),
            ])
            .await?;
            let tmp = tempfile::tempdir()?;
            let (runtime, roots) = fixture(tmp.path(), &server, &c).await?;
            let mut request = locate_request(roots);
            request.deep = true;
            request.precise = true;
            request.max_files = None;
            let report = locate(request, &runtime, &c).await?;
            assert_eq!(report.mode, "precise");
            assert_eq!(report.files.len(), 2);
            assert_eq!(report.files[0].path, "dep/lib.rs");
            assert_eq!(report.files[0].why, "[edit] fix helper");
            assert_eq!(report.candidates[0].0, "dep/lib.rs");
            assert_eq!(server.requests().len(), 5);
            Ok(())
        })
        .await
}

#[tokio::test]
async fn named_sweep_filters_path_components_and_confirms_flagged_and_borderline_functions()
-> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let confirm = value!({"verdicts":[
                {"id":"c0","evidence":"not applicable","violates":false},
                {"id":"c1","evidence":"missing check","violates":true}
            ]});
            let server = MockServer::start(vec![
                scores(&[0.6, 0.3]),
                scores(&[0.6, 0.3]),
                reply(&[], &confirm),
            ])
            .await?;
            let tmp = tempfile::tempdir()?;
            let (runtime, roots) = fixture(tmp.path(), &server, &c).await?;
            let state = tmp.path().join("state");
            let store = SessionStore::new(&runtime.cache_home, Some(&state))?;
            let id = SessionId::new("audit")?;
            store.create(id.clone(), PackConfig::new("app".into(), roots), &c)?;
            let mut request = SweepRequest {
                target: SessionTarget::Named(id),
                state_dir: Some(state.clone()),
                rule: "missing checks".into(),
                under: Some("./app\\src/".into()),
                confirm: false,
                effort: ReasoningEffort::Low,
            };
            let fast = sweep(request.clone(), &runtime, &c).await?;
            assert_eq!((fast.functions_judged, fast.files_judged), (2, 1));
            assert_eq!(fast.flagged.len(), 1);
            assert_eq!(fast.near.len(), 1);
            let unit = &fast.flagged[0].unit;
            assert_eq!(unit.file, "app/src/lib.rs");
            assert_eq!(unit.qualname, "lookup");
            assert_eq!(unit.start, 1);
            let listed = fast.rendered_keys(&request.rule, &BTreeSet::new());
            assert!(
                fast.to_markdown(&request.rule, &listed)
                    .contains("Flagged again")
            );
            request.confirm = true;
            let confirmed = sweep(request, &runtime, &c).await?;
            assert_eq!(confirmed.candidates, 2);
            assert_eq!(confirmed.flagged.len(), 1);
            assert_eq!(confirmed.flagged[0].unit.qualname, "nearby");
            assert_eq!(confirmed.flagged[0].confirmed, Some(true));
            assert_eq!(confirmed.flagged[0].evidence, "missing check");
            assert!(confirmed.cost_usd > fast.cost_usd);
            let requests = server.requests();
            assert_eq!(requests.len(), 3);
            for request in &requests {
                let body = facet_json::to_string(&request.body)?;
                assert!(!body.contains("src_backup"));
                assert!(!body.contains("dep/lib.rs"));
                assert!(body.contains("4| fn nearby"));
            }
            assert_eq!(
                fs::read_to_string(state.join("audit/ledger.jsonl"))?
                    .lines()
                    .count(),
                3
            );
            Ok(())
        })
        .await
}

#[tokio::test]
async fn focused_checklist_uses_the_lowest_condition_probability() -> eyre::Result<()> {
    CancellationToken::new()
        .cancellable_scope(|c| async move {
            let server = MockServer::start(vec![scores(&[0.8, 0.7, 0.35, 0.7, 0.95, 0.8])]).await?;
            let tmp = tempfile::tempdir()?;
            let (runtime, roots) = fixture(tmp.path(), &server, &c).await?;
            let mut view = RepoView::scan(&roots, 32_768, &c)?;
            view.outlines.retain(|k, _| k == "app/src/lib.rs");
            let conditions = ["is public", "is unused"].map(|ask| SweepCondition {
                ask: ask.into(),
                yes: "yes".into(),
                no: "no".into(),
            });
            let (functions, usage) = SnapSweeper::new(&runtime.snap)
                .sweep_focused(
                    "unused public functions",
                    &view.files,
                    &view.outlines,
                    &conditions,
                    "sweep:functions",
                    None,
                    &c,
                )
                .await?;
            assert_eq!(usage.questions, 6);
            assert!((functions[0].score - 0.35).abs() < 1e-6);
            assert!((functions[1].score - 0.8).abs() < 1e-6);
            Ok(())
        })
        .await
}
