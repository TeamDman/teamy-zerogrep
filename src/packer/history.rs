use super::PackConfig;
use super::T1;
use super::T2;
use super::T3;
use super::classify;
use super::globs;
use super::redact_secrets;
use super::skip_reason;
use crate::domain::NamedRoot;
use std::collections::HashMap;
use std::fmt::Write;
use std::process::Command;
use teamy_cancellation::CancellationScope;

const GIT_SHOW_BATCH_SIZE: usize = 100;
const MAX_COMMIT_BODY_CHARS: usize = 1200;
const MAX_COMMIT_STAT_LINES: usize = 40;

struct CommitRecord {
    hash: String,
    time: i64,
    date: String,
    subject: String,
    body: String,
    stat: Vec<String>,
}

fn git(root: &NamedRoot, args: &[&str]) -> eyre::Result<String> {
    let out = Command::new("git")
        .current_dir(root.path.as_path())
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .output()?;
    eyre::ensure!(
        out.status.success(),
        "git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(super) fn head(root: &NamedRoot) -> String {
    if root.path.as_path().join(".git").exists()
        && let Ok(s) = git(root, &["rev-parse", "--verify", "HEAD"])
    {
        return s.trim().to_owned();
    }
    "unknown".into()
}

fn diff_priority(path: &str) -> u8 {
    match classify(path) {
        T2 => 0,
        T3 => 1,
        T1 => 2,
        _ => 3,
    }
}

fn extract_key_diff(diff_text: &str, exclude: &globset::GlobSet, cfg: &PackConfig) -> String {
    let mut per_file: Vec<(u8, String, Vec<String>)> = Vec::new();
    for section in diff_text.split("diff --git ").skip(1) {
        let Some((header, body)) = section.split_once('\n') else {
            continue;
        };
        let Some((_, path)) = header.split_once(" b/") else {
            continue;
        };
        if skip_reason(path).is_some()
            || exclude.is_match(path)
            || [".md", ".rst", ".txt", ".lock", ".svg", ".json"]
                .iter()
                .any(|s| path.ends_with(s))
        {
            continue;
        }
        let clean = redact_secrets(body).0;
        let lines: Vec<String> = clean
            .lines()
            .filter(|l| {
                l.starts_with(['+', '-'])
                    && !l.starts_with("+++")
                    && !l.starts_with("---")
                    && !l[1..].trim().is_empty()
            })
            .map(|line| {
                let mut truncated = String::new();
                let mut chars = line.chars();
                truncated.extend(chars.by_ref().take(cfg.max_diff_line_chars));
                if chars.next().is_some() {
                    truncated.push('…');
                }
                truncated
            })
            .collect();
        if !lines.is_empty() {
            per_file.push((diff_priority(path), path.to_owned(), lines));
        }
    }
    per_file.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut out = String::new();
    let mut remaining = cfg.max_diff_lines_per_commit;
    for (_, path, lines) in per_file {
        if remaining == 0 {
            break;
        }
        let take = lines.len().min(remaining);
        let _ = writeln!(out, "@ {path}");
        for line in &lines[..take] {
            let _ = writeln!(out, "{line}");
        }
        remaining -= take;
    }
    out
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
        c.bail_if_cancelled()?;
        let mut args = vec![
            "show",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--unified=0",
            "--format=%x1e%H",
        ];
        for commit in chunk {
            args.push(commit.hash.as_str());
        }
        args.push("--");
        args.push(".");
        let output = git(root, &args)?;
        for record in output.split('\x1e').skip(1) {
            let Some((hash, patch)) = record.split_once('\n') else {
                continue;
            };
            let hash = hash.trim();
            if hash.is_empty() {
                continue;
            }
            let extracted = extract_key_diff(patch, &exclude, cfg);
            if !extracted.is_empty() {
                diffs.insert(hash.to_owned(), extracted);
            }
        }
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
