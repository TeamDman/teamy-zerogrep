use super::HeadStatus;
use super::PackConfig;
use super::T1;
use super::classify;
use super::commit_record::CommitRecord;
use super::globs;
use super::key_diff::KeyDiff;
use super::redact_secrets;
use crate::child_process::drain_stderr;
use crate::domain::NamedRoot;
use globset::GlobSet;
use std::collections::HashMap;
use std::fmt::Write;
use std::io::BufReader;
use std::process::Command;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::thread;
use std::time::Duration;
use teamy_cancellation::CancellationScope;

const GIT_SHOW_BATCH_SIZE: usize = 100;
const MAX_COMMIT_BODY_CHARS: usize = 1200;
const MAX_COMMIT_STAT_LINES: usize = 40;

fn git_command(root: &NamedRoot) -> Command {
    let mut command = Command::new("git");
    command
        .current_dir(root.path.as_path())
        .stdin(Stdio::null())
        .args(["-c", "core.quotepath=off"]);
    command
}

fn git(root: &NamedRoot, args: &[&str]) -> eyre::Result<String> {
    let out = git_command(root).args(args).output()?;
    eyre::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(crate) fn working_tree_head(root: &NamedRoot) -> eyre::Result<HeadStatus> {
    let out = git_command(root)
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .output()?;
    if out.status.success() {
        return Ok(HeadStatus::Commit(
            String::from_utf8(out.stdout)?.trim().into(),
        ));
    }
    if out.status.code() == Some(1) && out.stderr.is_empty() {
        // A missing branch ref is normal in a newly initialized repository. A broken
        // or detached HEAD must not mask a failed revision lookup.
        let branch = git(root, &["symbolic-ref", "HEAD"])?;
        let check = git_command(root)
            .args(["show-ref", "--verify", "--quiet", branch.trim()])
            .output()?;
        if check.status.code() == Some(1) && check.stderr.is_empty() {
            return Ok(HeadStatus::UnbornHead);
        }
        eyre::ensure!(
            check.status.success(),
            "git show-ref failed: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
    eyre::bail!(
        "git rev-parse failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    );
}

pub(super) fn head_status(root: &NamedRoot) -> HeadStatus {
    // Avoid including an enclosing repo's history when targeting only a subdirectory.
    match root.path.as_path().join(".git").try_exists() {
        Ok(false) => HeadStatus::NotGitRepo,
        Ok(true) => {
            working_tree_head(root).unwrap_or_else(|error| HeadStatus::GitError(error.to_string()))
        }
        Err(error) => HeadStatus::GitError(error.to_string()),
    }
}

fn stream_show(
    command: &mut Command,
    exclude: &GlobSet,
    cfg: &PackConfig,
    c: &CancellationScope,
    diffs: &mut HashMap<String, String>,
) -> eyre::Result<()> {
    c.bail_if_cancelled()?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped git stdout");
    let stderr = child.stderr.take().expect("piped git stderr");
    let child = Arc::new(Mutex::new(child));
    // Interrupt blocking stdout reads, including before Git has emitted its first line.
    let _listener = c.register_listener({
        let child = Arc::clone(&child);
        move |_| {
            let mut child = child.lock().unwrap_or_else(PoisonError::into_inner);
            drop(child.stdin.take());
            if let Err(error) = child.kill() {
                tracing::warn!(%error, "could not stop cancelled git show");
            }
        }
    });
    thread::scope(|scope| {
        let diagnostic = scope.spawn(move || drain_stderr(stderr));
        let parsed = KeyDiff::read_stream(BufReader::new(stdout), exclude, cfg, c, diffs);
        if parsed.is_err()
            && !c.is_cancelled()
            && let Err(error) = child.lock().unwrap_or_else(PoisonError::into_inner).kill()
        {
            tracing::warn!(%error, "could not stop git show after read failure");
        }
        // EOF can precede process exit. Keep the mutex available for cancellation until reaped.
        let status = loop {
            if let Some(status) = child
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .try_wait()?
            {
                break status;
            }
            thread::sleep(Duration::from_millis(10));
        };
        let stderr = diagnostic.join().expect("git stderr drain panicked")?;
        c.bail_if_cancelled()?;
        parsed?;
        eyre::ensure!(status.success(), "git show failed ({status}): {stderr}");
        Ok(())
    })
}

fn collect_key_diffs(
    root: &NamedRoot,
    commits: &[CommitRecord],
    cfg: &PackConfig,
    c: &CancellationScope,
) -> eyre::Result<HashMap<String, String>> {
    let mut diffs = HashMap::new();
    if commits.is_empty() || cfg.max_diff_lines_per_commit == 0 {
        return Ok(diffs);
    }
    let exclude = globs(&root.exclude_globs)?;
    for chunk in commits.chunks(GIT_SHOW_BATCH_SIZE) {
        let mut command = git_command(root);
        command
            .args([
                "show",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--unified=0",
                "--format=%x1e%H",
            ])
            .args(chunk.iter().map(|commit| &commit.hash))
            .args(["--", "."]);
        stream_show(&mut command, &exclude, cfg, c, &mut diffs)?;
    }
    Ok(diffs)
}

pub(super) fn collect(
    root: &NamedRoot,
    head: &str,
    cfg: &PackConfig,
    c: &CancellationScope,
) -> eyre::Result<Vec<(i64, String)>> {
    if head == "unknown" || !cfg.include_git_history || root.max_commits == 0 {
        return Ok(vec![]);
    }
    let n = u64::from(root.max_commits) * if cfg.history_code_commits_only { 8 } else { 1 };
    let log = git(
        root,
        &[
            "log",
            "--no-merges",
            &format!("-n{n}"),
            "--date=short",
            "--no-color",
            "--format=%x1e%H%x1f%ct%x1f%ad%x1f%s%x1f%b%x1f",
            "--numstat",
            head,
        ],
    )?;
    let mut records = Vec::new();
    for record in log.split('\x1e').skip(1) {
        c.bail_if_cancelled()?;
        let fields = record.splitn(6, '\x1f').collect::<Vec<_>>();
        let [hash, time, date, subject, body, stat] = fields.as_slice() else {
            continue;
        };
        eyre::ensure!(
            hash.len() >= 12 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid git log hash"
        );
        let paths = stat
            .lines()
            .filter_map(|l| l.split('\t').nth(2))
            .collect::<Vec<_>>();
        if cfg.history_code_commits_only
            && !paths.is_empty()
            && paths.iter().all(|p| classify(p) == T1)
        {
            continue;
        }
        let stat_lines = stat
            .trim()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<String>>();
        records.push(CommitRecord {
            hash: (*hash).to_owned(),
            time: time.parse()?,
            date: (*date).to_owned(),
            subject: subject.trim().to_owned(),
            body: body.trim().to_owned(),
            stat: stat_lines,
        });
        if records.len() == root.max_commits as usize {
            break;
        }
    }
    records.reverse();
    let diffs = collect_key_diffs(root, &records, cfg, c)?;
    let repo = if cfg.roots.as_slice().len() > 1 {
        format!(" repo=\"{}\"", root.alias.as_str())
    } else {
        String::new()
    };
    let mut commits = Vec::with_capacity(records.len());
    for commit in records {
        let mut body_text = String::new();
        let mut body_chars = commit.body.chars();
        body_text.extend(body_chars.by_ref().take(MAX_COMMIT_BODY_CHARS));
        if body_chars.next().is_some() {
            body_text.push('…');
        }
        let mut stat_text = String::new();
        for line in commit.stat.iter().take(MAX_COMMIT_STAT_LINES) {
            let _ = writeln!(stat_text, "{line}");
        }
        if commit.stat.len() > MAX_COMMIT_STAT_LINES {
            let _ = writeln!(
                stat_text,
                "… {} more files",
                commit.stat.len() - MAX_COMMIT_STAT_LINES
            );
        }
        let mut content = format!("{}\n{body_text}\nstat:\n{stat_text}", commit.subject);
        if let Some(diff) = diffs.get(&commit.hash) {
            content.push_str("key_diff:\n");
            content.push_str(diff);
        }
        let clean = redact_secrets(&content).0.replace('<', "&lt;");
        commits.push((
            commit.time,
            format!(
                "<commit{repo} hash=\"{}\" date=\"{}\">\n{clean}</commit>\n",
                &commit.hash[..12],
                commit.date
            ),
        ));
    }
    Ok(commits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RootRole;
    use crate::domain::RootSet;
    use crate::packer::TokenCounter;
    use crate::packer::pack;
    use std::fs;
    use std::path::Path;
    use teamy_cancellation::CancellationToken;

    fn peer(path: &Path) -> eyre::Result<NamedRoot> {
        NamedRoot::parse_cli_spec(&format!("peer={}", path.display()), RootRole::Peer)
    }

    #[test]
    fn non_git_and_unborn_heads_are_distinct_from_git_errors() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = peer(dir.path())?;
        assert_eq!(head_status(&root), HeadStatus::NotGitRepo);
        git(&root, &["init", "-q", "-b", "main"])?;
        assert_eq!(head_status(&root), HeadStatus::UnbornHead);
        let nested = dir.path().join("nested");
        fs::create_dir(&nested)?;
        let nested = peer(&nested)?;
        assert_eq!(head_status(&nested), HeadStatus::NotGitRepo);
        assert_eq!(working_tree_head(&nested)?, HeadStatus::UnbornHead);
        fs::write(dir.path().join(".git/HEAD"), "invalid HEAD\n")?;
        assert!(matches!(head_status(&root), HeadStatus::GitError(_)));
        let cfg = PackConfig::new("test".into(), RootSet::new(vec![root])?);
        let packed =
            CancellationToken::new().with_scope(|c| pack(&cfg, &TokenCounter::default(), &c))?;
        assert!(
            packed.manifest.scan["peer"]
                .history_error
                .as_deref()
                .is_some_and(|e| e.contains("git rev-parse"))
        );
        Ok(())
    }

    #[test]
    fn show_reports_git_diagnostics_and_stops_on_cancellation() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = peer(dir.path())?;
        let cfg = PackConfig::new("test".into(), RootSet::new(vec![root.clone()])?);
        let exclude = globs(&root.exclude_globs)?;
        let mut diffs = HashMap::new();
        let mut bad = git_command(&root);
        bad.arg("show");
        let error = CancellationToken::new()
            .with_scope(|c| stream_show(&mut bad, &exclude, &cfg, &c, &mut diffs))
            .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("git show failed") && !message.ends_with(": "),
            "{message}"
        );

        // This child blocks until the input pipe closes. No stdout line arrives to poll.
        let mut blocked = git_command(&root);
        blocked
            .args(["hash-object", "--stdin"])
            .stdin(Stdio::piped());
        let token = CancellationToken::new();
        let error = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                token.request_cancel("stop git show");
            });
            token
                .with_scope(|c| stream_show(&mut blocked, &exclude, &cfg, &c, &mut diffs))
                .unwrap_err()
        });
        assert!(error.to_string().contains("stop git show"), "{error}");
        Ok(())
    }
}
