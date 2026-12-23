use std::fs;
use std::path::Path;
use std::process::Command;
use teamy_cancellation::CancellationToken;
use teamy_zerogrep::domain::NamedRoot;
use teamy_zerogrep::domain::RootRole;
use teamy_zerogrep::domain::RootSet;
use teamy_zerogrep::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use teamy_zerogrep::packer::scan_repo;
use teamy_zerogrep::verify::Citation;
use teamy_zerogrep::verify::CitationStatus;
use teamy_zerogrep::verify::GroundingVerifier;
use teamy_zerogrep::verify::extract_literal;
use teamy_zerogrep::verify::extract_pattern;
use teamy_zerogrep::verify::local_rg;

fn roots(dir: &Path, names: &[&str]) -> eyre::Result<RootSet> {
    let mut roots = Vec::new();
    for &name in names {
        let path = dir.join(name);
        fs::create_dir_all(&path)?;
        let role = if name == "dep" {
            RootRole::Dependency
        } else {
            RootRole::Peer
        };
        let mut root = NamedRoot::parse_cli_spec(&format!("{name}={}", path.display()), role)?;
        if names.len() == 1 {
            root.snapshot_prefix.clear();
        }
        roots.push(root);
    }
    RootSet::new(roots)
}

fn citation(path: &str, line: usize, quote: &str, symbol: &str) -> Citation {
    Citation {
        file: path.into(),
        start_line: line,
        end_line: line,
        quote: quote.into(),
        symbol: symbol.into(),
        why: String::new(),
    }
}

#[test]
fn multiline_quotes_symbols_and_live_edits() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["core"])?);
    let path = dir.path().join("core/app.py");
    let text = "MAX_ITEMS = 31\nclass Router:\n    def dispatch(self):\n\n        data   = None\n        return data or MAX_ITEMS\n";
    fs::write(&path, text)?;
    let quote = "3| def dispatch(self):\r\n4| ...\r\n5| data = None\n6| return data";
    let exact = citation("app.py", 3, quote, "app.Router.dispatch()");
    let nearby = citation("./app.py", 28, "def dispatch", "Router.dispatch");
    let missing = [
        citation("app.py", 3, "def imaginary", ""),
        citation("app.py", 3, "def dispatch", "Wrong.dispatch"),
        citation("app.py", 3, "def dispatch", "unknown"),
        citation("missing.py", 1, "", ""),
        citation("app.py", usize::MAX, "", ""),
    ];
    let result = verifier.verify_all(&[vec![exact, nearby], missing.to_vec()].concat(), true);
    assert_eq!(
        (
            result.stats.exact,
            result.stats.shifted,
            result.stats.stripped
        ),
        (1, 1, 5)
    );
    assert_eq!(result.stripped.len(), 5);
    assert!(
        result
            .stripped
            .iter()
            .all(|v| v.status == CitationStatus::Ungrounded && v.snippet.is_none())
    );
    assert!((result.stats.grounding_rate - 0.2857).abs() < f64::EPSILON);
    let hit = &result.verified[0];
    assert_eq!((hit.start_line, hit.end_line), (3, 6));
    assert_eq!(hit.status, CitationStatus::Exact);
    assert_eq!(facet_json::to_string(&hit.status)?, r#""EXACT""#);
    let moved = &result.verified[1];
    assert_eq!((moved.start_line, moved.original_start), (3, 28));
    assert_eq!(moved.status, CitationStatus::Shifted);
    let symbol = verifier.verify(&citation("app.py", 1, "", "Router.dispatch"));
    assert_eq!(symbol.evidence, "symbol");
    assert_eq!(symbol.start_line, 3);
    for name in ["MAX_ITEMS", "Router"] {
        assert_eq!(
            verifier.verify(&citation("app.py", 1, "", name)).evidence,
            "symbol"
        );
    }
    fs::write(&path, format!("{}{text}", "\n".repeat(80)))?;
    let far = citation("app.py", 3, "def dispatch(self):", "");
    let moved = verifier.verify(&far);
    assert_eq!(
        (moved.status, moved.start_line),
        (CitationStatus::Shifted, 83)
    );
    let short = verifier.verify(&citation("app.py", 3, "dispatch", ""));
    assert_eq!(short.status, CitationStatus::Ungrounded);
    fs::write(&path, format!("{}{text}{text}", "\n".repeat(80)))?;
    assert_eq!(verifier.verify(&far).status, CitationStatus::Ungrounded);
    Ok(())
}

#[test]
fn aliases_git_paths_and_containment() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let verifier = GroundingVerifier::new(roots(dir.path(), &["peerA", "peerB", "dep"])?);
    for name in ["peerA", "peerB", "dep"] {
        let path = format!("{name}/lib.rs");
        fs::write(dir.path().join(&path), format!("fn {name}() {{}}"))?;
        let v = verifier.verify(&citation(&path, 1, &format!("fn {name}"), name));
        assert_eq!(v.status, CitationStatus::Exact);
        assert_eq!(v.resolved_path, path);
    }
    fs::write(dir.path().join("dep/unique.rs"), "fn unique() {}")?;
    fs::create_dir(dir.path().join("peerB/a"))?;
    fs::write(dir.path().join("peerB/a/lib.rs"), "fn literal() {}")?;
    for (path, expected) in [
        ("a/lib.rs", "peerB/a/lib.rs"),
        ("a/peerA/lib.rs", "peerA/lib.rs"),
        ("b/peerB/lib.rs", "peerB/lib.rs"),
        ("unique.rs", "dep/unique.rs"),
        ("`.\\dep\\unique.rs:1-2`", "dep/unique.rs"),
    ] {
        assert_eq!(verifier.resolve(path).unwrap().1, expected);
    }
    for name in ["outside.rs", "dep/id_rsa", "peerA/.env", "peerB/key.pem"] {
        fs::write(dir.path().join(name), "fn private() {}")?;
    }
    for path in [
        "../outside.rs",
        "peerA/../outside.rs",
        "peerB/../peerA/lib.rs",
        "peerA/.env",
        "id_rsa",
        "dep/id_rsa",
        "peerB/key.pem",
    ] {
        assert_eq!(
            verifier.verify(&citation(path, 1, "", "")).status,
            CitationStatus::Ungrounded
        );
    }
    assert!(
        verifier
            .resolve(&dir.path().join("outside.rs").to_string_lossy())
            .is_none()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(
            dir.path().join("outside.rs"),
            dir.path().join("dep/link.rs"),
        )?;
        symlink(
            dir.path().join("peerA/.env"),
            dir.path().join("peerA/innocent.rs"),
        )?;
        symlink(
            dir.path().join("outside.rs"),
            dir.path().join("peerB/a/unique.rs"),
        )?;
        assert!(verifier.resolve("a/unique.rs").is_none());
        assert!(verifier.resolve("dep/link.rs").is_none());
        assert!(verifier.resolve("peerA/innocent.rs").is_none());
    }
    Ok(())
}

#[test]
fn excluded_files_cannot_be_resolved_verified_or_hydrated() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut targets = roots(dir.path(), &["project"])?.into_vec();
    targets[0].exclude_globs.push("private/**".into());
    let base = dir.path().join("project");
    fs::create_dir(base.join(".git"))?;
    fs::write(base.join(".gitignore"), "ignored.rs\nhidden/\n*.tmp\n")?;
    fs::create_dir_all(base.join("hidden/.git"))?;
    fs::create_dir(base.join("src"))?;
    fs::write(base.join("src/.gitignore"), "!public.tmp\n")?;
    fs::write(base.join("src/public.tmp"), "accessible")?;
    let mut verifier = GroundingVerifier::new(RootSet::new(targets)?);
    let blocked = [
        ".git/config",
        ".ENV.local",
        "trace.har",
        "Cargo.lock",
        "bundle.min.js",
        "file.bin",
        "ignored.rs",
        "hidden/test_router.py",
        "private/key.rs",
        "src/other.tmp",
    ];
    for rel in blocked {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, "private content")?;
        assert!(verifier.resolve(rel).is_none(), "{rel}");
        let result = verifier.verify_all(&[citation(rel, 1, "private content", "")], true);
        assert_eq!(result.stats.stripped, 1, "{rel}");
        assert!(result.stripped[0].snippet.is_none());
    }
    #[cfg(unix)]
    for (index, rel) in blocked.iter().enumerate() {
        use std::os::unix::fs::symlink;
        let alias = format!("alias_{index}.rs");
        symlink(base.join(rel), base.join(&alias))?;
        assert!(verifier.resolve(&alias).is_none(), "{rel}");
    }
    assert!(verifier.resolve("src/public.tmp").is_some());
    Ok(())
}

#[test]
fn range_only_citations_require_packed_context() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["app", "dep"])?)
        .with_allowed_files(["app/lib.rs".into()].into());
    for path in ["app/lib.rs", "dep/lib.rs"] {
        fs::write(dir.path().join(path), "fn example() {}")?;
    }
    let findings = verifier.verify_all(
        &[
            citation("app/lib.rs", 1, "", ""),
            citation("dep/lib.rs", 1, "", ""),
            citation("dep/lib.rs", 1, "fn example", ""),
        ],
        true,
    );
    assert_eq!(findings.verified.len(), 2);
    assert_eq!(findings.verified[0].evidence, "range_only");
    assert_eq!(findings.verified[1].evidence, "quote");
    assert_eq!(findings.stripped.len(), 1);
    let stripped = &findings.stripped[0];
    assert_eq!(stripped.status, CitationStatus::Ungrounded);
    assert_eq!(
        stripped.reason,
        "range-only citation targets file outside packed context"
    );
    assert!(stripped.snippet.is_none());
    assert!(verifier.snippet(stripped).is_none());
    Ok(())
}

#[test]
fn scanner_and_verifier_share_long_path_containment() -> eyre::Result<()> {
    CancellationToken::new().with_scope(|c| {
        let dir = tempfile::tempdir()?;
        let targets = roots(dir.path(), &["project"])?;
        let root = &targets.as_slice()[0];
        let rel = format!("{}file.rs", "deep_directory/".repeat(20));
        let path = fs::canonicalize(root.path.as_path())?.join(&rel);
        assert!(path.as_os_str().len() > 260);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, "fn example() {}")?;
        let (files, _) = scan_repo(root, DEFAULT_MAX_DATA_FILE_BYTES, &c)?;
        assert_eq!(files[&rel], "fn example() {}");
        let verifier = GroundingVerifier::new(targets);
        let (resolved, _) = verifier.resolve(&rel).expect("contained long path");
        assert_eq!(fs::read_to_string(resolved)?, files[&rel]);
        Ok(())
    })
}

#[test]
fn a_quote_must_intersect_the_named_symbol() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    let mut check = |file: &str, source: &str| -> eyre::Result<()> {
        fs::write(dir.path().join("project").join(file), source)?;
        let wrong = citation(file, 2, "erase()", "authorize");
        let result = verifier.verify_all(&[wrong], true);
        assert_eq!(result.stats.stripped, 1);
        assert_eq!(
            result.stripped[0].reason,
            r#"quote does not fall within symbol "authorize""#
        );
        assert!(result.stripped[0].snippet.is_none());
        // Even though audit() occurs in both bodies, it is unique inside authorize.
        for line in [3, 99] {
            let moved = verifier.verify(&citation(file, line, "audit()", "authorize"));
            assert_eq!(
                (moved.status, moved.start_line),
                (CitationStatus::Shifted, 6)
            );
        }
        Ok(())
    };
    check(
        "auth.py",
        "def delete_user():\n    erase()\n    audit()\n\ndef authorize():\n    audit()\n",
    )?;
    #[cfg(feature = "treesitter")]
    check(
        "auth.rs",
        "fn delete_user() {\n    erase();\n    audit();\n}\nfn authorize() {\n    audit();\n}\n",
    )?;
    Ok(())
}

#[cfg(feature = "treesitter")]
#[test]
fn shared_symbols_use_all_matching_spans() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    fs::write(
        dir.path().join("project/job.rs"),
        "impl A { fn run() { work(); } }\n\nimpl B { fn run() { halt(); } }\n",
    )?;
    for quote in ["", "halt()"] {
        let hit = verifier.verify(&citation("job.rs", 3, quote, "run"));
        assert_eq!((hit.status, hit.start_line), (CitationStatus::Exact, 3));
    }
    let closest = verifier.verify(&citation("job.rs", 4, "", "run"));
    assert_eq!(
        (closest.status, closest.start_line),
        (CitationStatus::Shifted, 3)
    );
    Ok(())
}

#[test]
fn hydration_redacts_deduplicates_and_limits() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let roots = roots(dir.path(), &["project"])?;
    let mut verifier = GroundingVerifier::new(roots.clone());
    let body = format!(
        "@decorator\ndef run():\n    token = 'sk-subq-abcdefghijklmnop'\n{}    return 42\n\ndef large():\n{}",
        "    work()\n".repeat(48),
        "    run()\n".repeat(190)
    );
    fs::write(dir.path().join("project/work.py"), body)?;
    let small = citation("work.py", 26, "work()", "run");
    let large = citation("work.py", 153, "run()", "large");
    let result = verifier.verify_all(&[small.clone(), small.clone(), large], true);
    let text = result.verified[0].snippet.as_ref().unwrap();
    assert!(text.contains("1| @decorator") && text.contains("52|     return 42"));
    assert!(text.contains("[REDACTED:subq_api_key]") && !text.contains("abcdefghijklmnop"));
    assert!(result.verified[1].snippet.is_none());
    let big = result.verified[2].snippet.as_ref().unwrap();
    assert!(big.lines().count() <= 120 && big.contains("153|     run()"));
    assert!(
        verifier
            .verify_all(std::slice::from_ref(&small), true)
            .verified[0]
            .snippet
            .is_none()
    );
    let mut tight = GroundingVerifier::new(roots);
    tight.max_snippet_tokens = 2;
    assert!(
        tight.verify_all(&[small], true).verified[0]
            .snippet
            .is_none()
    );
    Ok(())
}

#[cfg(feature = "treesitter")]
#[test]
fn symbol_spans_and_snippets_end_at_the_definition() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    for (file, symbol, source, first, start, end) in [
        (
            "job.rs",
            "Job::run()",
            "impl Other { fn run() {} }\nimpl Job {\n    #[inline]\n    fn run() {\n        work();\n    }\n}\n// after\n",
            3,
            4,
            6,
        ),
        (
            "job.py",
            "Job.run",
            "class Job:\n    @logged\n    def run(self):\n        work()\n\n# after\n",
            2,
            3,
            4,
        ),
        (
            "job.ts",
            "Job.run",
            "class Job {\n    run(): void {\n        work();\n    }\n}\n// after\n",
            2,
            2,
            4,
        ),
        (
            "job.tsx",
            "View",
            "export const View = () => {\n    return <main />;\n};\n\n// after\n",
            1,
            1,
            3,
        ),
        (
            "job.js",
            "run",
            "const run = function () {\n    work();\n};\n// after\n",
            1,
            1,
            3,
        ),
        (
            "job.jsx",
            "Job.render",
            "class Job {\n    render() {\n        return <main />;\n    }\n}\n// after\n",
            2,
            2,
            4,
        ),
        (
            "job.go",
            "Server.Serve",
            "package main\nfunc (c *Client) Serve() {}\nfunc (s *Server) Serve() {\n    work()\n}\n\n// after\n",
            3,
            3,
            5,
        ),
    ] {
        fs::write(dir.path().join("project").join(file), source)?;
        let result = verifier.verify_all(&[citation(file, 99, "", symbol)], true);
        assert_eq!(result.stats.shifted, 1, "{file}");
        let hit = &result.verified[0];
        assert_eq!((hit.start_line, hit.end_line), (start, end), "{file}");
        let snippet = hit.snippet.as_ref().unwrap();
        assert!(snippet.starts_with(&format!("{first}| ")), "{file}");
        assert_eq!(snippet.lines().count(), end - first + 1, "{file}");
    }
    Ok(())
}

#[cfg(feature = "treesitter")]
#[test]
fn hydration_prefers_the_innermost_body_that_contains_the_quote() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    verifier.max_snippet_lines = 3;
    verifier.context_lines = 0;
    fs::write(
        dir.path().join("project/job.rs"),
        "fn run() {\n    fn inner() {\n        work();\n    }\n    inner();\n}\n// after\n",
    )?;
    let result = verifier.verify_all(&[citation("job.rs", 2, "fn inner", "")], true);
    assert_eq!(
        result.verified[0].snippet.as_deref(),
        Some("2|     fn inner() {\n3|         work();\n4|     }")
    );
    let wrong = verifier.verify(&citation("job.rs", 3, "", "Other::inner"));
    assert_eq!(wrong.status, CitationStatus::Ungrounded);
    let large = verifier.verify(&citation("job.rs", 5, "inner();", ""));
    assert_eq!(
        verifier.snippet(&large).as_deref(),
        Some("4|     }\n5|     inner();\n6| }")
    );
    let by_symbol = verifier.verify(&citation("job.rs", 5, "", "run"));
    assert_eq!(by_symbol.status, CitationStatus::Exact);
    assert_eq!(verifier.snippet(&by_symbol), verifier.snippet(&large));
    Ok(())
}

#[cfg(feature = "treesitter")]
#[test]
fn module_and_type_qualifiers_disambiguate_a_shared_name() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    fs::write(
        dir.path().join("project/job.rs"),
        "impl Job { fn run() {} }\nfn run() {\n    work();\n}\n",
    )?;
    for (symbol, expected) in [("Job::run", (1, 1)), ("job::run", (2, 4)), ("run", (2, 4))] {
        let hit = verifier.verify(&citation("job.rs", 99, "", symbol));
        assert_eq!((hit.start_line, hit.end_line), expected);
    }
    let wrong = verifier.verify(&citation("job.rs", 99, "", "Other::run"));
    assert_eq!(wrong.status, CitationStatus::Ungrounded);
    Ok(())
}

#[test]
fn partial_syntax_uses_only_the_regex_definition_line() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut verifier = GroundingVerifier::new(roots(dir.path(), &["project"])?);
    verifier.context_lines = 0;
    fs::write(
        dir.path().join("project/job.rs"),
        "fn run() {\n    work();\n}\n\n// after\nfn unfinished(",
    )?;
    let result = verifier.verify_all(&[citation("job.rs", 99, "", "run")], true);
    let hit = &result.verified[0];
    assert_eq!((hit.start_line, hit.end_line), (1, 1));
    assert_eq!(hit.snippet.as_deref(), Some("1| fn run() {"));
    Ok(())
}

#[test]
fn commits_and_related_tests_include_dependencies() -> eyre::Result<()> {
    let dir = tempfile::tempdir()?;
    let verifier = GroundingVerifier::new(roots(dir.path(), &["app", "dep"])?);
    let dep = dir.path().join("dep");
    let git = |args: &[&str]| -> eyre::Result<String> {
        let output = Command::new("git")
            .current_dir(&dep)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
            ])
            .args(args)
            .output()?;
        eyre::ensure!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8(output.stdout)?.trim().to_owned())
    };
    git(&["init", "-q"])?;
    let tree = git(&["write-tree"])?;
    let hash = git(&["commit-tree", &tree, "-m", "fixture"])?;
    assert_eq!(verifier.verify_commit(&hash[..12]), Some(hash));
    assert!(verifier.verify_commit("deadbeefdead").is_none());
    assert!(verifier.verify_commit("--help").is_none());
    fs::write(
        dep.join("test_router.py"),
        "def test_dispatch():\n    dispatch()\n",
    )?;
    fs::write(
        dir.path().join("app/router_test.go"),
        "func TestDispatch() { dispatch() }\n",
    )?;
    let tests = CancellationToken::new().with_scope(|c| {
        verifier.related_tests(
            &["Router.dispatch".into()],
            &["dep/router.py".into()],
            5,
            &c,
        )
    })?;
    assert_eq!(
        tests,
        ["dep/test_router.py::test_dispatch", "app/router_test.go"]
    );
    Ok(())
}

#[test]
fn parent_ignore_and_exclusions_apply_to_grounding_tests_and_local_search() -> eyre::Result<()> {
    CancellationToken::new().with_scope(|c| {
        let dir = tempfile::tempdir()?;
        fs::create_dir(dir.path().join(".git"))?;
        fs::write(dir.path().join(".gitignore"), "/app/test_ignored.py\n")?;
        let mut targets = roots(dir.path(), &["app"])?.into_vec();
        targets[0].exclude_globs.push("test_hidden.py".into());
        for name in ["test_visible.py", "test_ignored.py", "test_hidden.py"] {
            fs::write(
                dir.path().join("app").join(name),
                "def test_check():\n    dispatch()\n",
            )?;
        }
        let targets = RootSet::new(targets)?;
        let hits = local_rg(&targets, "dispatch", 10, &c)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, "test_visible.py");
        let verifier = GroundingVerifier::new(targets);
        assert!(verifier.resolve("test_ignored.py").is_none());
        let symbols = ["dispatch".into()];
        let tests = verifier.related_tests(&symbols, &[], 10, &c)?;
        assert_eq!(tests, ["test_visible.py::test_check"]);
        c.request_cancel("cancel related tests");
        let error = verifier.related_tests(&symbols, &[], 10, &c).unwrap_err();
        assert!(error.to_string().contains("cancel related tests"));
        Ok(())
    })
}

#[test]
fn literal_and_pattern_extraction() {
    for (task, literal) in [
        (
            "Where's the handler that doesn't validate parse_config?",
            "parse_config",
        ),
        ("find parse_config.", "parse_config"),
        ("class", "class"),
        ("src/test.rs", "src/test.rs"),
        ("see ``UserRequest`` and 'config'", "UserRequest"),
        (
            "the log says 'connection reset by peer'",
            "connection reset by peer",
        ),
        ("the validator uses r'^[a-z]+$'", "^[a-z]+$"),
        (
            "```yaml\nuser: admin\n```\nwhere is load_config",
            "load_config",
        ),
    ] {
        assert_eq!(extract_literal(task).as_deref(), Some(literal));
    }
    for bad in [
        "`$HOME`",
        "`$HOME/bin`",
        "`export PATH=$PATH:/x`",
        "`$$$ARGS`",
        "```js\nfoo($X)\n```",
    ] {
        assert!(extract_pattern(bad).is_none());
    }
    for (task, expected) in [
        ("find `foo($X)`", "foo($X)"),
        ("`$HOME`, then `os.environ[$KEY]`", "os.environ[$KEY]"),
        ("``debug($$$ARGS)``", "debug($$$ARGS)"),
    ] {
        assert_eq!(extract_pattern(task).as_deref(), Some(expected));
    }
}

#[test]
fn local_hits_preserve_prefix_and_skip_secrets() -> eyre::Result<()> {
    CancellationToken::new().with_scope(|c| {
        let dir = tempfile::tempdir()?;
        let roots = roots(dir.path(), &["peerA", "peerB", "dep"])?;
        for root in roots.as_slice() {
            let path = root.path.as_path();
            fs::write(path.join("lib.rs"), "// public\nfn needle() {}")?;
            fs::write(path.join(".env"), "needle")?;
            fs::write(path.join("id_rsa"), "needle")?;
        }
        let matches = local_rg(&roots, "needle", 50, &c)?;
        assert_eq!(matches.len(), 3);
        for (hit, name) in matches.iter().zip(["peerA", "peerB", "dep"]) {
            assert_eq!(hit.path, format!("{name}/lib.rs"));
            assert_eq!(hit.line, 2);
            assert_eq!(hit.text, "fn needle() {}");
        }
        assert_eq!(local_rg(&roots, "needle", 1, &c)?.len(), 1);
        let empty = local_rg(&roots, "needle", 0, &c)?;
        assert_eq!(empty, []);
        Ok(())
    })
}
