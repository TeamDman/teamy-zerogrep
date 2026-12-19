use super::LocalMatch;
use super::grounding_file::GroundingFile;
use super::grounding_verifier::within;
use crate::domain::NamedRoot;
use crate::domain::RootSet;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::scan_repo;
use crate::packer::skip_reason;
use facet_value::Value;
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
        let name = path.rsplit('/').next().unwrap_or_default();
        if skip_reason(&name.to_ascii_lowercase()) == Some("secret_filename") {
            continue;
        }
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
fn matching_lines(root: &NamedRoot, rel: &str) -> Option<Vec<String>> {
    let path = within(root, rel)?;
    Some(
        GroundingFile::read_redacted(&path)?
            .lines()
            .map(str::to_owned)
            .collect(),
    )
}

fn run(
    root: &NamedRoot,
    command: &mut Command,
    limit: usize,
    timeout: Duration,
    c: &CancellationScope,
    out: &mut Vec<LocalMatch>,
) -> eyre::Result<()> {
    let mut child = command
        .current_dir(root.path.as_path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let start = Instant::now();
    thread::scope(|scope| {
        // Bound memory and terminate the child promptly on cancellation or result cap.
        let (tx, rx) = mpsc::sync_channel(32);
        scope.spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut previous = String::new();
        let mut lines = None;
        while out.len() < limit && start.elapsed() < timeout && c.bail_if_cancelled().is_ok() {
            let raw = match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(raw) => raw,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let Some((path, line)) = event(&raw) else {
                continue;
            };
            if previous != path {
                lines = matching_lines(root, &path);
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
        drop(rx);
        let _ = child.kill();
        let _ = child.wait();
    });
    c.bail_if_cancelled()?;
    Ok(())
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
}
