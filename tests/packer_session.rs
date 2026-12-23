use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::sync::Barrier;
use std::thread;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::RootAlias;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::domain::SessionId;
use teamy_zerogrep::domain::TokenBudget;
use teamy_zerogrep::packer::Calibration;
use teamy_zerogrep::packer::PackBudgetError;
use teamy_zerogrep::packer::PackConfig;
use teamy_zerogrep::packer::TokenCounter;
use teamy_zerogrep::packer::fit_marginal_slope;
use teamy_zerogrep::packer::pack;
use teamy_zerogrep::packer::parse_snapshot_files;
use teamy_zerogrep::packer::redact_secrets;
use teamy_zerogrep::packer::render_file;
use teamy_zerogrep::packer::scan_repo;
use teamy_zerogrep::paths::CacheHome;
use teamy_zerogrep::session::SessionStats;
use teamy_zerogrep::session::SessionStore;

fn root(dir: &Path, name: &str) -> eyre::Result<NamedRoot> {
    let path = dir.join(name);
    fs::create_dir_all(&path)?;
    NamedRoot::parse_cli_spec(&format!("{name}={}", path.display()), RootRole::Peer)
}

fn config(roots: Vec<NamedRoot>) -> eyre::Result<PackConfig> {
    Ok(PackConfig::new("sample".into(), RootSet::new(roots)?))
}

#[test]
fn cli_lifecycle() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let a = root(dir, "peerA")?;
    let b = root(dir, "peerB")?;
    fs::write(a.path.as_path().join("lib.rs"), "fn main(){}")?;
    fs::write(b.path.as_path().join("README.md"), "docs")?;
    let run = |args: &[&str]| -> eyre::Result<String> {
        let result = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
            .current_dir(dir)
            .env("TEAMY_ZEROGREP_CACHE_DIR", dir.join("cache"))
            .env("TEAMY_ZEROGREP_HOME_DIR", dir.join("home"))
            .args(args)
            .output()?;
        eyre::ensure!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(String::from_utf8(result.stdout)?)
    };
    let report = run(&[
        "pack",
        "--root",
        "a=peerA",
        "--root",
        "b=peerB",
        "--no-git-history",
        "--output",
        "snapshot.txt",
    ])?;
    assert!(report.contains("base_sha256"));
    let body = fs::read_to_string(dir.join("snapshot.txt"))?;
    assert!(body.contains("a/lib.rs") && body.contains("b/README.md"));
    run(&[
        "session",
        "create",
        "--id",
        "demo",
        "--root",
        "peerA",
        "--no-git-history",
    ])?;
    assert!(run(&["session", "list"])?.contains("demo"));
    assert!(run(&["doctor", "--root", "peerA", "--session", "demo"])?.contains("Rust"));
    let state = dir.join("cache/sessions/demo/session.json");
    let json = fs::read_to_string(&state)?;
    assert!(json.contains("\"roots\""));
    fs::write(
        &state,
        json.replace(teamy_zerogrep::session::PROMPT_VERSION.as_str(), "drift"),
    )?;
    let status = run(&["session", "status", "--id", "demo"])?;
    assert!(
        status
            .replace(' ', "")
            .contains("\"prompt_version_matches\":false"),
        "{status}"
    );
    run(&[
        "session",
        "root",
        "add",
        "--id",
        "demo",
        "--root",
        "b=peerB",
        "--role",
        "dependency",
    ])?;
    assert!(
        fs::read_to_string(dir.join("cache/sessions/demo/base_snapshot.txt"))?
            .contains("T5_EXTRA_REPOS")
    );
    run(&["session", "root", "remove", "--id", "demo", "--alias", "b"])?;
    run(&["session", "compact", "--id", "demo"])?;
    run(&["session", "delete", "--id", "demo"])?;
    assert!(!state.exists());
    run(&[
        "session",
        "create",
        "--id",
        "other",
        "--root",
        "peerA",
        "--state-dir",
        "custom",
    ])?;
    assert!(run(&["session", "list", "--state-dir", "custom"])?.contains("other"));
    Ok(())
}

#[test]
fn scan_and_redact() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = root(tmp.path(), "a")?;
    a.exclude_globs.push("*.skip".into());
    let dir = a.path.as_path();
    for name in [
        ".env",
        ".env.local",
        ".env.example",
        "id_rsa",
        "Cargo.lock",
        "x.png",
        "a.min.js",
        "ignored.rs",
        "a.skip",
        "target/a.rs",
        ".github/workflows/build.yml",
        "sub/ignored.py",
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, "example")?;
    }
    fs::write(dir.join(".gitignore"), "ignored.rs")?;
    fs::write(dir.join("sub/.gitignore"), "*.py")?;
    fs::write(dir.join("binary"), [0])?;
    fs::write(dir.join("invalid"), [255])?;
    fs::write(dir.join("bundle.js"), "a".repeat(2001))?;
    fs::write(dir.join("large"), vec![b'a'; (1 << 20) + 1])?;
    fs::write(dir.join("text"), "a\r\nb\rc\n")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let (files, report) = scan_repo(&a, 32768, &c)?;
        assert_eq!(files.len(), 5, "{:?}", report.included);
        assert!(
            files.contains_key("a/.env.example")
                && files.contains_key("a/.github/workflows/build.yml")
        );
        assert_eq!(files["a/text"], "a\nb\nc\n");
        assert_eq!(report.skipped["binary"], 2);
        Ok(())
    })?;
    let input = "sk-abcdefghijklmnopqrstuv sk-abcdefghijklmnopqrstuv1\n-----BEGIN RSA PRIVATE KEY-----\nsecret\n-----END RSA PRIVATE KEY-----\nkeep -----BEGIN PRIVATE KEY-----hidden-----END PRIVATE KEY----- ok\nsk-subq-1234567890123456";
    let (out, counts) = redact_secrets(input);
    assert_eq!(input.lines().count(), out.lines().count());
    assert_eq!(counts["private_key"], 2);
    assert_eq!(counts["subq_api_key"], 1);
    assert_eq!(counts["openai_or_anthropic_key"], 1);
    assert!(out.starts_with("sk-abcdefghijklmnopqrstuv [REDACTED:"));
    assert!(!out.contains("hidden") && !out.contains("secret"));
    let path = "a&<\"'.rs";
    assert_eq!(
        parse_snapshot_files(&render_file(path, "source", "one\n\nthree\n"))[path],
        "one\n\nthree"
    );
    Ok(())
}

#[test]
fn restart_and_refresh() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = CacheHome(tmp.path().join("cache"));
    let a = root(tmp.path(), "peerA")?;
    let b = root(tmp.path(), "peerB")?;
    let one = a.path.as_path().join("one.rs");
    let two = b.path.as_path().join("two.rs");
    let three = b.path.as_path().join("three.rs");
    fs::write(&one, "old\n")?;
    fs::write(&two, "delete")?;
    let id = SessionId::new("restart")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let store = SessionStore::new(&home, None)?;
        let cfg = config(vec![a, b])?;
        let mut s = store.create(id.clone(), cfg.clone(), &c)?;
        assert_eq!(
            s.state.base_sha256,
            pack(&cfg, &TokenCounter::default(), &c)?.base_sha256
        );
        let sha = s.prefix_sha256().clone();
        let key = s.prompt_cache_key();
        assert!(!s.refresh(&c)?);
        fs::write(&one, "edited")?;
        fs::remove_file(&two)?;
        fs::write(&three, "added")?;
        assert!(s.refresh(&c)?);
        fs::write(&one, "old")?;
        fs::remove_file(&three)?;
        assert!(s.refresh(&c)?);
        let tail = s.render_tail("q");
        for needle in [
            "<delta rev=\"1\">",
            "<delta rev=\"2\">",
            "@@ reverted:",
            "--- a/peerB/two.rs\n+++ /dev/null",
            "--- /dev/null\n+++ b/peerB/three.rs",
            "--- a/peerB/three.rs\n+++ /dev/null",
        ] {
            assert!(tail.contains(needle), "{tail}");
        }
        let mut loaded = SessionStore::new(&home, None)?.load(&id)?;
        assert_eq!(loaded.prefix_sha256(), &sha);
        assert_eq!(loaded.prompt_cache_key(), key);
        assert_eq!(loaded.render_tail("q"), tail);
        assert!(!loaded.refresh(&c)?);
        store.ledger(&id).record(&loaded.state.stats)?;
        store.ledger(&id).record(&loaded.state.stats)?;
        assert_eq!(
            fs::read_to_string(store.path(&id).join("ledger.jsonl"))?
                .lines()
                .count(),
            2
        );
        fs::write(store.path(&id).join("base_snapshot.txt"), "bad")?;
        assert!(store.load(&id).unwrap_err().to_string().contains("sha256"));
        Ok(())
    })
}

#[test]
fn root_changes_and_promotion() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let mut a = root(tmp.path(), "a")?;
    a.snapshot_prefix.clear();
    let b = root(tmp.path(), "b")?;
    fs::write(a.path.as_path().join("a.rs"), "one")?;
    fs::write(b.path.as_path().join("b.rs"), "two")?;
    let auto = SessionId::auto_from_roots(&[a.clone()]);
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let mut s = store.create(auto.clone(), config(vec![a.clone()])?, &c)?;
        let sha = s.prefix_sha256().clone();
        let _ = s.add_root(b.clone(), false, None, &c).unwrap_err();
        s.add_root(b.clone(), false, Some(SessionId::new("named")?), &c)?;
        assert_eq!(store.load(&auto)?.state.config.roots.as_slice().len(), 1);
        assert_ne!(s.prefix_sha256(), &sha);
        assert!(s.state.deltas.is_empty());
        s.remove_root(&b.alias, false, None, &c)?;
        assert_eq!(&sha, s.prefix_sha256());
        let _ = s.remove_root(&a.alias, false, None, &c).unwrap_err();
        let _ = s.remove_root(&b.alias, false, None, &c).unwrap_err();
        let mut duplicate = b.clone();
        duplicate.alias = a.alias.clone();
        let _ = s.add_root(duplicate, false, None, &c).unwrap_err();
        let mut duplicate = a.clone();
        duplicate.alias = RootAlias::new("other")?;
        let _ = s.add_root(duplicate, false, None, &c).unwrap_err();
        s.state.stats.calls = 1;
        s.state.warmed_prefix_sha256 = Some(s.prefix_sha256().clone());
        s.save()?;
        let key = s.prompt_cache_key();
        s.add_root(b.clone(), false, None, &c)?;
        assert_eq!(&sha, s.prefix_sha256());
        assert_eq!(s.prompt_cache_key(), key);
        assert_eq!(s.state.config.roots.as_slice()[0].snapshot_prefix, "");
        assert!(s.render_tail("").contains("+++ b/b/b.rs"));
        let mut s = store.load(&s.state.session_id)?;
        assert!(!s.refresh(&c)?);
        s.remove_root(&b.alias, false, None, &c)?;
        assert!(s.status().needs_compaction);
        assert!(s.render_tail("").contains("--- a/b/b.rs\n+++ /dev/null"));
        assert_eq!(&sha, s.prefix_sha256());
        s.add_root(b.clone(), true, None, &c)?;
        assert_ne!(&sha, s.prefix_sha256());
        assert!(s.state.deltas.is_empty());
        s.remove_root(&b.alias, true, None, &c)?;
        assert_eq!(&sha, s.prefix_sha256());
        Ok(())
    })
}

fn fixture_history(dir: &Path) -> eyre::Result<()> {
    let result = Command::new("git")
        .current_dir(dir)
        .args(["init", "-q", "-b", "main"])
        .output()?;
    eyre::ensure!(result.status.success(), "git init failed");
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(["fast-import", "--quiet"])
        .stdin(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    for (time, subject) in [(1_000_000_000, "first"), (1_000_000_001, "second")] {
        let key = "sk-subq-1234567890123456";
        let message = format!("{subject} {key}\n\nbody {key}");
        let data = format!("{subject} {key}\n");
        writeln!(
            input,
            "commit refs/heads/main\ncommitter Tester <test@example.org> {time} +0000\ndata {}\n{message}\nM 100644 inline lib.rs\ndata {}\n{data}",
            message.len(),
            data.len()
        )?;
    }
    drop(input);
    eyre::ensure!(child.wait()?.success(), "git fast-import failed");
    Ok(())
}

#[test]
fn history_and_budget() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let home = CacheHome(tmp.path().join("cache"));
    let a = root(tmp.path(), "a")?;
    let mut b = root(tmp.path(), "b")?;
    b.role = RootRole::Dependency;
    b.max_commits = 2;
    let dir = a.path.as_path();
    fixture_history(dir)?;
    fixture_history(b.path.as_path())?;
    fs::write(dir.join("lib.rs"), "hello")?;
    let test = dir.join("test_main.py");
    for path in [
        test.clone(),
        dir.join("README.md"),
        dir.join("data.csv"),
        b.path.as_path().join("extra.rs"),
    ] {
        fs::write(path, "data\n".repeat(150))?;
    }
    let mut cfg = config(vec![a, b])?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let counter = TokenCounter::default();
        let full = pack(&cfg, &counter, &c)?;
        assert!(full.body.find("first").unwrap() < full.body.find("second").unwrap());
        assert!(!full.body.contains("sk-subq-"));
        assert!(
            full.body.contains("<commit repo=\"a\"")
                && full.body.contains("+first [REDACTED:subq_api_key]")
        );
        cfg.max_tokens = TokenBudget::new(1)?;
        let err = pack(&cfg, &counter, &c)
            .unwrap_err()
            .downcast::<PackBudgetError>()?;
        cfg.max_tokens = TokenBudget::new(err.required.try_into()?)?;
        let trimmed = pack(&cfg, &counter, &c)?;
        assert_eq!(
            trimmed.manifest.dropped,
            [
                "commits",
                "commits",
                "extra_commits",
                "extra_commits",
                "tests",
                "docs",
                "data_files",
                "extra_files"
            ]
        );
        let store = SessionStore::new(&home, None)?;
        let id = SessionId::new("trim")?;
        // Reserve room for the edit while keeping the original test file out of the base.
        cfg.max_tokens = TokenBudget::new(cfg.max_tokens.get() + 100)?;
        let session = store.create(id.clone(), cfg, &c)?;
        assert!(
            session
                .state
                .excluded_baseline_hashes
                .contains_key("a/test_main.py")
        );
        fs::write(test, "edited")?;
        let mut s = store.load(&id)?;
        assert!(s.refresh(&c)?);
        assert!(s.render_tail("").contains("+edited"));
        assert!(!s.refresh(&c)?);
        Ok(())
    })
}

#[test]
fn calibration() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = CacheHome(dir.path().into());
    let multiplier = fit_marginal_slope(100, 140, 200, 260)?;
    Calibration {
        multiplier,
        source: "fixture".into(),
    }
    .save(&home)?;
    let cal = Calibration::load(&home)?;
    assert_eq!(cal.source, "fixture");
    assert_eq!(TokenCounter { calibration: cal }.from_raw(100), 120);
    let _ = fit_marginal_slope(10, 1, 11, 10).unwrap_err();
    Ok(())
}

#[test]
fn recovery_and_failed_mutations() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let a = root(tmp.path(), "a")?;
    let b = root(tmp.path(), "b")?;
    fs::write(a.path.as_path().join("a.rs"), "fn a(){}")?;
    fs::write(b.path.as_path().join("b.rs"), "fn b(){}\n".repeat(500))?;
    let id = SessionId::new("recovery")?;
    let mut cfg = config(vec![a])?;
    cfg.max_tokens = TokenBudget::new(500)?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let mut s = store.create(id.clone(), cfg, &c)?;
        let mut stale = store.load(&id)?;
        s.state.stats.calls = 1;
        s.state.warmed_prefix_sha256 = Some(s.prefix_sha256().clone());
        s.save()?;
        assert!(
            stale
                .save()
                .unwrap_err()
                .to_string()
                .contains("changed on disk")
        );
        let err = s.add_root(b, false, None, &c).unwrap_err();
        assert!(err.is::<PackBudgetError>());
        assert_eq!(s.state.config.roots.as_slice().len(), 1);
        let dir = store.path(&id);
        let base = dir.join("base_snapshot.txt");
        let backup = dir.join("previous_snapshot.txt");
        fs::write(&backup, "obsolete generation")?;
        assert_eq!(store.load(&id)?.prefix_messages(), s.prefix_messages());
        assert!(!backup.try_exists()?);
        fs::copy(&base, dir.join("previous_snapshot.txt"))?;
        fs::write(&base, "incomplete replacement")?;
        let restored = store.load(&id)?;
        assert_eq!(s.prefix_messages(), restored.prefix_messages());
        assert_eq!(restored.status().delta_count, 0);
        fs::write(dir.join("session.json"), r#"{"schema_version":2}"#)?;
        assert_eq!(store.list()?, std::slice::from_ref(&id));
        assert!(
            store
                .load(&id)
                .unwrap_err()
                .to_string()
                .contains("schema_version")
        );
        let error = store
            .record_usage(&id, &SessionStats::default(), None)
            .unwrap_err();
        assert!(error.to_string().contains("schema_version"));
        assert_eq!(
            fs::read_to_string(dir.join("session.json"))?,
            r#"{"schema_version":2}"#
        );
        // Deleting an incompatible or corrupt session still cleans up safely.
        store.delete(&id)?;
        assert!(!dir.exists());
        // Loading a missing session reports an explicit error without creating a stray .lock file.
        let missing = SessionId::new("does-not-exist")?;
        assert!(
            store
                .load(&missing)
                .unwrap_err()
                .to_string()
                .contains("does not exist")
        );
        assert!(!store.path(&missing).exists());
        Ok(())
    })
}

#[test]
fn unrelated_projects_in_state_dir_are_left_intact() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), Some(tmp.path()))?;
    let project = root(tmp.path(), "project")?;
    let source = root(tmp.path(), "source")?;
    let id = SessionId::new("project")?;
    let dir = project.path.as_path();
    fs::write(dir.join("README.md"), "keep me")?;
    fs::write(dir.join(".gitignore"), "private")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let err = store
            .create(id.clone(), config(vec![source])?, &c)
            .unwrap_err();
        assert!(err.to_string().contains("README.md"));
        assert!(!dir.join("session.json").try_exists()?);
        assert!(!dir.join(".teamy-zerogrep-session").try_exists()?);
        fs::write(dir.join("session.json"), "not a session")?;
        assert_eq!(store.list()?, Vec::<SessionId>::new());
        let _ = store.load(&id).unwrap_err();
        let _ = store
            .record_usage(&id, &SessionStats::default(), None)
            .unwrap_err();
        let _ = store.delete(&id).unwrap_err();
        assert_eq!(
            fs::read_to_string(dir.join("session.json"))?,
            "not a session"
        );
        assert_eq!(fs::read_to_string(dir.join("README.md"))?, "keep me");
        assert_eq!(fs::read_to_string(dir.join(".gitignore"))?, "private");
        assert!(!dir.join(".lock").try_exists()?);
        Ok(())
    })
}

#[cfg(any(unix, windows))]
#[test]
fn redirected_session_directory_is_never_claimed_or_deleted() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let state = tmp.path().join("state");
    let foreign = tmp.path().join("foreign");
    fs::create_dir(&state)?;
    fs::create_dir(&foreign)?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), Some(&state))?;
    let id = SessionId::new("redirected")?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&foreign, store.path(&id))?;
    // Directory junctions exercise reparse points without developer mode.
    #[cfg(windows)]
    let result = Command::new("cmd.exe")
        .current_dir(tmp.path())
        .args(["/d", "/c", "mklink", "/J", r"state\redirected", "foreign"])
        .output()?;
    #[cfg(windows)]
    eyre::ensure!(
        result.status.success(),
        "junction fixture failed: {result:?}"
    );
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let source = root(tmp.path(), "source")?;
        let _ = store
            .create(id.clone(), config(vec![source])?, &c)
            .unwrap_err();
        assert!(fs::read_dir(&foreign)?.next().is_none());
        let marker = foreign.join(".teamy-zerogrep-session");
        fs::write(&marker, b"teamy-zerogrep-session-v1\n")?;
        fs::write(foreign.join(".gitignore"), "keep me")?;
        assert_eq!(store.list()?, Vec::<SessionId>::new());
        let _ = store.delete(&id).unwrap_err();
        assert!(marker.is_file());
        assert_eq!(fs::read_to_string(foreign.join(".gitignore"))?, "keep me");
        assert!(!foreign.join(".lock").try_exists()?);
        Ok(())
    })
}

#[test]
fn markerless_sessions_require_matching_v1_metadata() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let id = SessionId::new("legacy")?;
    let other = SessionId::new("other")?;
    let dir = store.path(&id);
    let marker = dir.join(".teamy-zerogrep-session");
    let meta = dir.join("session.json");
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        store.create(id.clone(), config(vec![root(tmp.path(), "src")?])?, &c)?;
        assert_eq!(fs::read(&marker)?, b"teamy-zerogrep-session-v1\n");
        fs::remove_file(&marker)?;
        let legacy = fs::read_to_string(&meta)?
            .lines()
            .filter(|line| !line.contains("\"warmed_prefix_sha256\""))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&meta, &legacy)?;
        fs::create_dir(store.path(&other))?;
        fs::copy(&meta, store.path(&other).join("session.json"))?;
        assert_eq!(store.list()?, std::slice::from_ref(&id));
        let _ = store.delete(&other).unwrap_err();
        fs::write(
            store.path(&other).join(".teamy-zerogrep-session"),
            b"teamy-zerogrep-session-v1\n",
        )?;
        let error = store
            .record_usage(&other, &SessionStats::default(), None)
            .unwrap_err();
        assert!(error.to_string().contains("session id mismatch"));
        assert_eq!(
            fs::read_to_string(store.path(&other).join("session.json"))?,
            legacy
        );
        let mut session = store.load(&id)?;
        assert!(!session.status().warmed);
        session.save()?;
        assert!(marker.is_file());
        fs::remove_file(marker)?;
        store.delete(&id)?;
        assert!(!dir.try_exists()?);
        Ok(())
    })
}

#[test]
fn concurrent_usage_updates_merge_into_the_latest_session() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let id = SessionId::new("usage")?;
    let source = root(tmp.path(), "source")?;
    let path = source.path.as_path().join("lib.rs");
    fs::write(&path, "original")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let mut session = store.create(id.clone(), config(vec![source])?, &c)?;
        let prefix = session.prefix_sha256().clone();
        fs::write(path, "new contents")?;
        assert!(session.refresh(&c)?);
        let barrier = Barrier::new(2);
        let record = |n| {
            let delta = SessionStats {
                calls: 1,
                prompt_tokens: 100 * n,
                cached_tokens: 10 * n,
                completion_tokens: n,
                cost_usd: 0.25,
            };
            barrier.wait();
            store.record_usage(&id, &delta, Some(&prefix))
        };
        let mut statuses = thread::scope(|scope| -> eyre::Result<_> {
            let first = scope.spawn(|| record(1));
            let second = scope.spawn(|| record(2));
            Ok([first.join().unwrap()?, second.join().unwrap()?])
        })?;
        statuses.sort_by_key(|s| s.calls);
        assert_eq!(statuses[0].calls, 1);
        assert_eq!(statuses[1].calls, 2);
        let saved = store.load(&id)?;
        let stats = &saved.state.stats;
        assert_eq!(stats.calls, 2);
        assert_eq!(stats.prompt_tokens, 300);
        assert_eq!(stats.cached_tokens, 30);
        assert_eq!(stats.completion_tokens, 3);
        assert!((stats.cost_usd - 0.5).abs() < f64::EPSILON);
        assert!(saved.status().warmed);
        assert_eq!(saved.render_tail(""), session.render_tail(""));
        for status in statuses {
            assert!(status.warmed);
            assert_eq!(status.prompt_cache_key, session.prompt_cache_key().as_str());
            assert_eq!(status.delta_tokens, session.status().delta_tokens);
        }
        Ok(())
    })
}

#[test]
fn compaction_clears_warmth_and_late_usage_only_counts_the_call() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let id = SessionId::new("compact")?;
    let source = root(tmp.path(), "source")?;
    let peer = root(tmp.path(), "peer")?;
    let file = source.path.as_path().join("lib.rs");
    fs::write(&file, "original")?;
    fs::write(peer.path.as_path().join("peer.rs"), "peer")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let session = store.create(id.clone(), config(vec![source])?, &c)?;
        let delta = SessionStats {
            calls: 1,
            ..Default::default()
        };
        let prefix = session.prefix_sha256();
        assert!(store.record_usage(&id, &delta, Some(prefix))?.warmed);
        let mut current = store.load(&id)?;
        fs::write(file, "edited")?;
        current.compact_snapshot(&c)?;
        assert_ne!(current.prefix_sha256(), prefix);
        assert!(!current.status().warmed);
        assert_eq!(current.status().calls, 1);
        let late = store.record_usage(&id, &delta, Some(prefix))?;
        assert!(!late.warmed);
        assert_eq!(late.calls, 2);
        let mut current = store.load(&id)?;
        assert!(!current.status().warmed);
        current.add_root(peer.clone(), false, None, &c)?;
        assert!(current.state.deltas.is_empty());
        current.remove_root(&peer.alias, false, None, &c)?;
        assert!(current.state.deltas.is_empty());
        Ok(())
    })
}

#[test]
fn refresh_rejects_over_budget_edits_without_saving_them() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let id = SessionId::new("budget")?;
    let source = root(tmp.path(), "source")?;
    let file = source.path.as_path().join("lib.rs");
    fs::write(&file, "fn original() {}")?;
    let mut cfg = config(vec![source])?;
    cfg.max_tokens = TokenBudget::new(500)?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let mut session = store.create(id.clone(), cfg, &c)?;
        let metadata = store.path(&id).join("session.json");
        let saved = fs::read(&metadata)?;
        let hashes = session.state.last_hashes.clone();
        fs::write(file, "fn oversized() {}\n".repeat(500))?;
        let err = session
            .refresh(&c)
            .unwrap_err()
            .downcast::<PackBudgetError>()?;
        assert!(err.required > 500);
        assert_eq!(err.max_tokens, 500);
        assert!(session.state.deltas.is_empty());
        assert_eq!(session.state.last_hashes, hashes);
        assert_eq!(fs::read(metadata)?, saved);
        Ok(())
    })
}

#[cfg(windows)]
#[test]
fn refresh_preserves_an_unreadable_file_while_recording_other_changes() -> eyre::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;

    let tmp = tempfile::tempdir()?;
    let store = SessionStore::new(&CacheHome(tmp.path().join("cache")), None)?;
    let id = SessionId::new("transient")?;
    let source = root(tmp.path(), "source")?;
    let file = source.path.as_path().join("locked.rs");
    let other = source.path.as_path().join("other.rs");
    fs::write(&file, "keep this file")?;
    CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
        let mut session = store.create(id.clone(), config(vec![source])?, &c)?;
        let path = "source/locked.rs";
        let hash = session.state.last_hashes[path].clone();
        let locked = fs::File::options().read(true).share_mode(0).open(&file)?;
        fs::write(other, "new file")?;
        assert!(session.refresh(&c)?);
        let mut saved = store.load(&id)?;
        assert_eq!(saved.state.deltas[0].changed_files, ["source/other.rs"]);
        assert_eq!(saved.state.last_hashes[path], hash);
        assert_eq!(saved.state.owners[path], "source");
        drop(locked);
        assert!(!saved.refresh(&c)?);
        fs::remove_file(file)?;
        assert!(saved.refresh(&c)?);
        assert_eq!(saved.state.deltas[1].changed_files, [path]);
        Ok(())
    })
}

#[test]
fn pack_cli_accepts_savant_1_5_4m_budget_and_rejects_above_max() -> eyre::Result<()> {
    let tmp = tempfile::tempdir()?;
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo)?;
    fs::write(repo.join("lib.rs"), "pub fn budget_ok() {}\n")?;

    let ok = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env("TEAMY_ZEROGREP_HOME_DIR", tmp.path().join("home"))
        .env("TEAMY_ZEROGREP_CACHE_DIR", tmp.path().join("cache"))
        .args([
            "--output-format",
            "json",
            "pack",
            "--root",
            &repo.display().to_string(),
            "--max-tokens",
            &TokenBudget::MAX.to_string(),
        ])
        .output()?;
    assert!(
        ok.status.success(),
        "pack with 4M budget failed: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let report: teamy_zerogrep::operations::PackReport = facet_json::from_slice(&ok.stdout)?;
    assert_eq!(report.manifest.max_tokens, TokenBudget::MAX);

    let too_large = Command::new(env!("CARGO_BIN_EXE_teamy-zerogrep"))
        .env("TEAMY_ZEROGREP_HOME_DIR", tmp.path().join("home"))
        .env("TEAMY_ZEROGREP_CACHE_DIR", tmp.path().join("cache"))
        .args([
            "pack",
            "--root",
            &repo.display().to_string(),
            "--max-tokens",
            &(TokenBudget::MAX + 1).to_string(),
        ])
        .output()?;
    assert!(!too_large.status.success());
    Ok(())
}
