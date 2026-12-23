use super::LocalMatch;
use super::grounding_file::GroundingFile;
use super::grounding_verifier::within;
use crate::child_process::drain_stderr;
use crate::domain::NamedRoot;
use crate::domain::RootSet;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::globs;
use crate::packer::scan_repo;
use facet_value::Value;
use globset::GlobSet;
use regex::Regex;
use std::env;
use std::io::BufRead;
use std::io::BufReader;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::sync::LazyLock;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationScope;

pub(super) fn bare_name(task: &str) -> Option<&str> {
    static BARE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s*[`'"]?([A-Za-z_][\w.]*(?:/[\w.\-]+)*)[`'"]?\s*[?.]?\s*$"#)
            .expect("valid bare-name expression")
    });
    let name = BARE.captures(task)?.get(1)?.as_str().trim_end_matches('.');
    (name.chars().count() >= 3).then_some(name)
}

fn inline_code(task: &str) -> impl Iterator<Item = &str> {
    static CODE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[^`])`{1,2}([^`\n]{2,120})`{1,2}").expect("inline code")
    });
    CODE.captures_iter(task).filter_map(|m| {
        (!task[m.get(0)?.end()..].starts_with('`')).then_some(m.get(1)?.as_str().trim())
    })
}

#[must_use]
pub fn extract_literal(task: &str) -> Option<String> {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?:^|[^\w"'])(?:[rRbBfFuU]{1,2})?["']([^"'\n]{2,120})["'](?:[^\w"']|$)"#)
            .expect("quoted literal")
    });
    static IDENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[A-Za-z_][A-Za-z0-9_.]{2,}").expect("identifier"));
    const STOP: &[&str] = &[
        "where", "what", "which", "defined", "define", "find", "the", "function", "class",
        "method", "file", "does", "this", "that", "with", "from", "into", "typo", "fix", "rename",
        "show", "used", "call", "calls", "called", "how", "why", "when", "and", "for", "are", "is",
        "in", "of", "e.g", "i.e", "etc",
    ];
    if let Some(s) = inline_code(task).next() {
        return Some(s.into());
    }
    if let Some(m) = QUOTED.captures(task) {
        return Some(m[1].trim().into());
    }
    // A standalone identifier can itself be a stop word ("class", "call", etc.).
    // A literal file path also needs to retain its directory separators.
    if let Some(name) = bare_name(task) {
        return Some(name.to_owned());
    }
    let mut first = None;
    for m in IDENT.find_iter(task) {
        let s = m.as_str().trim_end_matches('.');
        if s.len() < 3 || STOP.contains(&s.to_ascii_lowercase().as_str()) {
            continue;
        }
        if s.contains(['_', '.'])
            || (s.starts_with(char::is_uppercase) && s[1..].contains(char::is_uppercase))
        {
            return Some(s.into());
        }
        first.get_or_insert(s);
    }
    first.map(str::to_owned)
}

#[must_use]
pub fn extract_pattern(task: &str) -> Option<String> {
    static META: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\${1,3}[A-Z_][A-Z0-9_]*").expect("metavariable"));
    static SHELL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\$[A-Z_][A-Z0-9_]*/|^(?:export|echo|cd|source|unset|sudo|env)\s")
            .expect("shell expression")
    });
    inline_code(task)
        .find(|s| {
            META.is_match(s)
                && !SHELL.is_match(s)
                && META
                    .replace_all(s, "")
                    .chars()
                    .any(|c| c.is_ascii_alphanumeric() || c == '_')
        })
        .map(str::to_owned)
}

pub(super) fn executable(name: &str) -> Option<PathBuf> {
    let bin = format!("{name}{}", env::consts::EXE_SUFFIX);
    env::split_paths(&env::var_os("PATH")?)
        .filter(|p| p.is_absolute())
        .map(|dir| dir.join(&bin))
        .find(|p| p.is_file())
}

fn fallback(
    root: &NamedRoot,
    literal: &str,
    limit: usize,
    c: &CancellationScope,
    out: &mut Vec<LocalMatch>,
) -> eyre::Result<()> {
    for (path, text) in scan_repo(root, DEFAULT_MAX_DATA_FILE_BYTES, c)?.0 {
        c.bail_if_cancelled()?;
        for (index, line) in text
            .lines()
            .enumerate()
            .filter(|(_, s)| s.contains(literal))
            .take(20)
        {
            out.push(LocalMatch {
                path: path.clone(),
                line: index + 1,
                text: line.chars().take(300).collect(),
            });
            if out.len() == limit {
                return Ok(());
            }
        }
    }
    Ok(())
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.as_object()?.get(name)
}

fn event(raw: &str) -> Option<(String, usize)> {
    let value: Value = facet_json::from_str(raw).ok()?;
    let (path, number) = if let Some(data) = field(&value, "data") {
        if field(&value, "type")?.as_string()?.as_str() != "match" {
            return None;
        }
        let path = field(field(data, "path")?, "text")?;
        (path, field(data, "line_number")?.as_number()?.to_u64()?)
    } else {
        let start = field(field(&value, "range")?, "start")?;
        (
            field(&value, "file")?,
            field(start, "line")?
                .as_number()?
                .to_u64()?
                .checked_add(1)?,
        )
    };
    let path = path.as_string()?.as_str().replace('\\', "/");
    Some((
        path.trim_start_matches("./").into(),
        usize::try_from(number).ok()?,
    ))
}

// Read the matching file to redact the entire PEM block, even for hits on interior lines.
fn matching_lines(root: &NamedRoot, rel: &str, exclude: &GlobSet) -> Option<Vec<String>> {
    let path = within(root, rel, exclude)?;
    Some(
        GroundingFile::read_redacted(&path)?
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}

fn successful(tool: &str, code: Option<i32>, stderr: &str) -> bool {
    code == Some(0) || (code == Some(1) && (tool == "rg" || stderr.is_empty()))
}

fn run(
    root: &NamedRoot,
    tool: &str,
    command: &mut Command,
    limit: usize,
    timeout: Duration,
    c: &CancellationScope,
    out: &mut Vec<LocalMatch>,
) -> eyre::Result<()> {
    c.bail_if_cancelled()?;
    let exclude = globs(&root.exclude_globs)?;
    let base = root.path.as_path();
    let mut child = command
        .current_dir(base)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let start = Instant::now();
    thread::scope(|scope| {
        let diagnostics = scope.spawn(move || drain_stderr(stderr));
        // Bound memory and terminate the child promptly on cancellation or result cap.
        let (tx, rx) = mpsc::sync_channel(32);
        scope.spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let result = (|| -> eyre::Result<()> {
            let mut previous = String::new();
            let mut lines = None;
            while out.len() < limit {
                c.bail_if_cancelled()?;
                let remaining = timeout.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    eyre::bail!(
                        "{tool} timed out after {}s in {}",
                        timeout.as_secs_f64(),
                        base.display()
                    );
                }
                let raw = match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
                    Ok(raw) => raw?,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        // EOF can precede process exit. Keep the deadline and
                        // cancellation active until the process has exited.
                        if child.try_wait()?.is_some() {
                            break;
                        }
                        thread::sleep(remaining.min(Duration::from_millis(5)));
                        continue;
                    }
                };
                let Some((path, line)) = event(&raw) else {
                    continue;
                };
                if previous != path {
                    lines = matching_lines(root, &path, &exclude);
                    previous.clone_from(&path);
                }
                if let Some(text) = lines.as_ref().and_then(|v| v.get(line.wrapping_sub(1))) {
                    out.push(LocalMatch {
                        path: format!("{}{path}", root.snapshot_prefix),
                        line,
                        text: text.chars().take(300).collect(),
                    });
                }
            }
            Ok(())
        })();
        drop(rx);
        let capped = out.len() >= limit;
        if (capped || result.is_err())
            && let Err(error) = child.kill()
        {
            tracing::warn!(%error, tool, "failed to stop search process");
        }
        let status = child.wait()?;
        let stderr = diagnostics.join().expect("search stderr drain panicked")?;
        result?;
        c.bail_if_cancelled()?;
        if !capped && !successful(tool, status.code(), &stderr) {
            eyre::bail!(
                "{tool} failed in {} ({status}): {}",
                base.display(),
                stderr.trim()
            );
        }
        Ok(())
    })
}

/// Fixed-string search across snapshots, with a built-in scanner for machines without ripgrep.
///
/// # Errors
/// Reports cancellation, invalid roots or scanner errors.
pub fn local_rg(
    roots: &RootSet,
    literal: &str,
    max_results: usize,
    c: &CancellationScope,
) -> eyre::Result<Vec<LocalMatch>> {
    c.bail_if_cancelled()?;
    let mut results = Vec::new();
    let exe = executable("rg");
    for root in roots.as_slice() {
        if results.len() == max_results || literal.is_empty() {
            break;
        }
        c.bail_if_cancelled()?;
        eyre::ensure!(root.path.as_path().is_absolute(), "invalid root directory");
        if let Some(exe) = &exe {
            let command = &mut Command::new(exe);
            command.args([
                "--json",
                "-F",
                "-n",
                "--no-config",
                "--max-count",
                "20",
                "--max-columns",
                "300",
                "--",
                literal,
                ".",
            ]);
            run(
                root,
                "rg",
                command,
                max_results,
                Duration::from_secs(10),
                c,
                &mut results,
            )?;
        } else {
            fallback(root, literal, max_results, c, &mut results)?;
        }
    }
    Ok(results)
}

/// Structural search using an installed ast-grep executable.
///
/// # Errors
/// Reports cancellation, invalid roots or subprocess errors.
pub fn local_ast_grep(
    roots: &RootSet,
    pattern: &str,
    max_results: usize,
    c: &CancellationScope,
) -> eyre::Result<Vec<LocalMatch>> {
    c.bail_if_cancelled()?;
    let mut results = Vec::new();
    let Some(exe) = executable("ast-grep") else {
        return Ok(results);
    };
    for root in roots.as_slice() {
        if results.len() == max_results || pattern.trim().is_empty() {
            break;
        }
        c.bail_if_cancelled()?;
        eyre::ensure!(root.path.as_path().is_absolute(), "invalid root directory");
        let command = &mut Command::new(&exe);
        command.args(["run", "--pattern", pattern, "--json=stream", "."]);
        run(
            root,
            "ast-grep",
            command,
            max_results,
            Duration::from_secs(30),
            c,
            &mut results,
        )?;
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RootRole;
    use std::fs;
    use teamy_cancellation::CancellationToken;

    #[test]
    fn scanner_fallback_uses_literal_matches_and_redacted_lines() -> eyre::Result<()> {
        CancellationToken::new().with_scope(|c| {
            let dir = tempfile::tempdir()?;
            let root = NamedRoot::parse_cli_spec(
                &format!("project={}", dir.path().display()),
                RootRole::Peer,
            )?;
            fs::write(
                dir.path().join("lib.rs"),
                "fn foo() {}\nfn f.o() {} // sk-subq-abcdefghijklmnop",
            )?;
            fs::write(dir.path().join("id_rsa"), "f.o")?;
            let mut hits = Vec::new();
            fallback(&root, "f.o", 5, &c, &mut hits)?;
            assert_eq!(
                hits,
                [LocalMatch {
                    path: "project/lib.rs".into(),
                    line: 2,
                    text: "fn f.o() {} // [REDACTED:subq_api_key]".into(),
                }]
            );
            Ok(())
        })
    }

    #[test]
    fn ast_grep_stream_line_is_zero_based() {
        let raw = r#"{"file":".\\pkg\\app.rs","range":{"start":{"line":2}}}"#;
        assert_eq!(event(raw), Some(("pkg/app.rs".into(), 3)));
    }

    #[test]
    fn only_documented_no_match_statuses_are_successful() {
        for tool in ["rg", "ast-grep"] {
            assert!(successful(tool, Some(0), "warning"));
            assert!(successful(tool, Some(1), ""));
            assert!(!successful(tool, Some(2), ""));
            assert!(!successful(tool, None, ""));
        }
        assert!(successful("rg", Some(1), "warning"));
        assert!(!successful("ast-grep", Some(1), "invalid pattern"));
    }

    #[test]
    fn process_failure_includes_bounded_stderr() -> eyre::Result<()> {
        CancellationToken::new().with_scope(|c| {
            let dir = tempfile::tempdir()?;
            let root = NamedRoot::parse_cli_spec(
                &format!("project={}", dir.path().display()),
                RootRole::Peer,
            )?;
            // Use Git to exercise real pipes without requiring either search tool.
            let mut command = Command::new("git");
            command.arg(format!("--invalid-search-option-{}-tail", "x".repeat(8192)));
            let error = run(
                &root,
                "ast-grep",
                &mut command,
                1,
                Duration::from_secs(10),
                &c,
                &mut Vec::new(),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("ast-grep failed"), "{error}");
            assert!(error.contains("invalid-search-option"), "{error}");
            assert!(!error.contains("-tail"));
            Ok(())
        })
    }

    #[test]
    fn silent_child_times_out_before_eof() -> eyre::Result<()> {
        const CHILD: &str = "TEAMY_ZEROGREP_TEST_SILENT_SEARCH";
        if env::var_os(CHILD).is_some() {
            thread::sleep(Duration::from_secs(5));
            return Ok(());
        }
        CancellationToken::new().with_scope(|c| {
            let dir = tempfile::tempdir()?;
            let root = NamedRoot::parse_cli_spec(
                &format!("project={}", dir.path().display()),
                RootRole::Peer,
            )?;
            let mut command = Command::new(env::current_exe()?);
            command
                .arg("--exact")
                .arg(thread::current().name().unwrap())
                .env(CHILD, "1");
            let timeout = run(
                &root,
                "rg",
                &mut command,
                1,
                Duration::from_millis(100),
                &c,
                &mut Vec::new(),
            )
            .unwrap_err()
            .to_string();
            assert!(timeout.contains("rg timed out after 0.1s in"), "{timeout}");
            Ok(())
        })
    }

    #[test]
    fn result_cap_is_success_and_cancellation_propagates() -> eyre::Result<()> {
        CancellationToken::new().with_scope(|c| {
            let dir = tempfile::tempdir()?;
            let root = NamedRoot::parse_cli_spec(
                &format!("project={}", dir.path().display()),
                RootRole::Peer,
            )?;
            fs::write(dir.path().join("lib.rs"), "fn hit() {}")?;
            let mut command = Command::new("git");
            command.args([
                "-c",
                r#"fixture.match={"file":"lib.rs","range":{"start":{"line":0}}}"#,
                "config",
                "--get",
                "fixture.match",
            ]);
            let mut hits = Vec::new();
            let timeout = Duration::from_secs(10);
            run(&root, "ast-grep", &mut command, 1, timeout, &c, &mut hits)?;
            assert_eq!(hits[0].text, "fn hit() {}");
            c.request_cancel("stop local search");
            let error =
                run(&root, "ast-grep", &mut command, 2, timeout, &c, &mut hits).unwrap_err();
            assert!(error.to_string().contains("stop local search"));
            Ok(())
        })
    }
}
