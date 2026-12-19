use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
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
        store.create(id.clone(), cfg, &c)?;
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
        fs::copy(&base, dir.join("previous_snapshot.txt"))?;
        fs::write(&base, "incomplete replacement")?;
        let restored = store.load(&id)?;
        assert_eq!(s.prefix_messages(), restored.prefix_messages());
        assert_eq!(restored.status().delta_count, 0);
        fs::write(dir.join("session.json"), r#"{"schema_version":2}"#)?;
        assert!(
            store
                .load(&id)
                .unwrap_err()
                .to_string()
                .contains("schema_version")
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
