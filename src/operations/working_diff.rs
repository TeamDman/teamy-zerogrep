use super::working_diff_report::WorkingDiffReport;
use crate::domain::NamedRoot;
use crate::domain::RootSet;
use crate::domain::canonical_within;
use crate::packer::HeadStatus;
use crate::packer::MAX_FILE_BYTES;
use crate::packer::globs;
use crate::packer::redact_secrets;
use crate::packer::skip_reason;
use crate::packer::working_tree_head;
use crate::session::unified_file_diff;
use regex::Regex;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use teamy_cancellation::CancellationScope;

fn checked(root: &Path, args: &[&str]) -> eyre::Result<String> {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .output()?;
    eyre::ensure!(
        output.status.success(),
        "git {} failed in {} ({})",
        args[0],
        root.display(),
        output.status
    );
    Ok(String::from_utf8(output.stdout)?)
}

pub(super) fn paths(line: &str) -> Option<(&str, &str)> {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^diff --git "?a/(.+?)"? "?b/(.+?)"?$"#).expect("valid git header")
    });
    let m = HEADER.captures(line)?;
    Some((m.get(1)?.as_str(), m.get(2)?.as_str()))
}

// The packer skips generated files and lockfiles. A tracked edit to one of
// them still belongs in the diff, even if we omit its full file body.
fn visible_in_diff(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default().trim();
    !name.is_empty()
        && !path.contains(['\\', '\0', '\n', '\r', '"', '\t'])
        && !path.split('/').any(|part| part == "..")
        && skip_reason(name) != Some("secret_filename")
        && !name
            .split_whitespace()
            .any(|word| skip_reason(word) == Some("secret_filename"))
}

pub(super) fn include(path: &str) -> bool {
    visible_in_diff(path) && skip_reason(path).is_none()
}

pub(super) fn unified_path(field: &str) -> &str {
    let path = field
        .split('\t')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_matches('"');
    path.strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path)
}

// Remaining lines on each side distinguish actual file headers from edited
// text starting with "-- " and "++ " inside a hunk.
pub(super) fn hunk(line: &str) -> Option<(usize, usize, usize)> {
    static HUNK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^@@ -\d+(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").expect("hunk header")
    });
    if !line.starts_with("@@ ") {
        return None;
    }
    let m = HUNK.captures(line)?;
    let count = |index| m.get(index).map_or(Some(1), |s| s.as_str().parse().ok());
    Some((count(1)?, m[2].parse().ok()?, count(3)?))
}

// Keep a Git header and its ---/+++ pair in one section. A second pair
// (or one after a hunk) starts a standalone unified diff.
fn sections(diff: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    let mut awaiting_pair = false;
    let (mut old_left, mut new_left) = (0usize, 0usize);
    for line in diff.split_inclusive('\n') {
        let git = line.starts_with("diff ") || line.starts_with("diff\t");
        let old = (line.starts_with("--- ") || line.starts_with("---\t"))
            && (old_left == 0 || new_left == 0);
        if git || (old && !awaiting_pair) {
            if start < offset {
                sections.push(&diff[start..offset]);
            }
            start = offset;
            awaiting_pair = git;
            (old_left, new_left) = (0, 0);
        } else if old {
            awaiting_pair = false;
        } else if let Some((old_count, _, new_count)) = hunk(line) {
            awaiting_pair = false;
            (old_left, new_left) = (old_count, new_count);
        } else {
            if line.starts_with(['-', ' ']) {
                old_left = old_left.saturating_sub(1);
            }
            if line.starts_with(['+', ' ']) {
                new_left = new_left.saturating_sub(1);
            }
        }
        offset += line.len();
    }
    if start < diff.len() {
        sections.push(&diff[start..]);
    }
    sections
}

fn rejected_path(section: &str, allowed: impl Fn(&str) -> bool) -> Option<&str> {
    const UNKNOWN: &str = "(unrecognized diff header)";
    let mut lines = section.lines().peekable();
    let first = lines.peek()?;
    if first.starts_with("diff ") {
        let Some((old, new)) = paths(first) else {
            return Some(UNKNOWN);
        };
        if let Some(path) = [old, new].into_iter().find(|p| !allowed(p)) {
            return Some(path);
        }
        lines.next();
    } else if !first.starts_with("--- ") {
        return Some(UNKNOWN);
    }
    while let Some(line) = lines.next() {
        if line.starts_with("---\t") || line.starts_with("+++\t") {
            return Some(UNKNOWN);
        }
        if let Some(old) = line.strip_prefix("--- ") {
            let Some(new) = lines.next().and_then(|s| s.strip_prefix("+++ ")) else {
                return Some(UNKNOWN);
            };
            for path in [unified_path(old), unified_path(new)] {
                if path != "/dev/null" && !allowed(path) {
                    return Some(path);
                }
            }
        } else if let Some(path) = ["rename from ", "rename to ", "copy from ", "copy to "]
            .iter()
            .find_map(|prefix| line.strip_prefix(prefix))
        {
            let path = path.trim_matches('"');
            if !allowed(path) {
                return Some(path);
            }
        } else if let Some(new) = line.strip_prefix("+++ ")
            && !allowed(unified_path(new))
        {
            return Some(unified_path(new));
        }
    }
    None
}

fn filter_sections(diff: &str, roots: &[NamedRoot]) -> (String, Vec<String>) {
    let mut exclusions = Vec::new();
    for root in roots {
        let set = globs(&root.exclude_globs).inspect_err(|error| {
            tracing::warn!(%error, root = root.alias.as_str(), "invalid diff exclusions");
        });
        exclusions.push((root.snapshot_prefix.as_str(), set));
    }
    let allowed = |path: &str| {
        let path = path.trim_start_matches("./");
        visible_in_diff(path)
            && exclusions.iter().all(|(prefix, set)| {
                let rel = path.strip_prefix(prefix).unwrap_or(path);
                set.as_ref().is_ok_and(|set| !set.is_match(rel))
            })
    };
    let mut kept = String::new();
    let mut omitted = Vec::new();
    for section in sections(diff) {
        if section.trim().is_empty() {
            continue;
        }
        if let Some(path) = rejected_path(section, allowed) {
            omitted.push(path.to_owned());
        } else {
            kept.push_str(section);
        }
    }
    (redact_secrets(&kept).0, omitted)
}

pub(super) fn filter_supplied_diff(diff: &str, roots: &RootSet) -> (String, Vec<String>) {
    filter_sections(diff, roots.as_slice())
}

fn tracked(
    root: &NamedRoot,
    report: &mut WorkingDiffReport,
    c: &CancellationScope,
) -> eyre::Result<()> {
    let dir = root.path.as_path();
    let prefix = &root.snapshot_prefix;
    let src = format!("--src-prefix=a/{prefix}");
    let dst = format!("--dst-prefix=b/{prefix}");
    let head = working_tree_head(root)?;
    let revisions: &[&str] = match &head {
        HeadStatus::Commit(hash) => &[hash],
        HeadStatus::UnbornHead => &["--cached", ""],
        HeadStatus::NotGitRepo => return Err(eyre::eyre!("not a Git repository")),
        HeadStatus::GitError(error) => return Err(eyre::eyre!("failed to inspect HEAD: {error}")),
    };
    for &revision in revisions {
        c.bail_if_cancelled()?;
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            "--relative",
            &src,
            &dst,
        ];
        if !revision.is_empty() {
            args.push(revision);
        }
        args.extend(["--", "."]);
        let diff = checked(dir, &args)?;
        let (kept, omitted) = filter_sections(&diff, std::slice::from_ref(root));
        report.filtered_sections += omitted.len();
        report.diff.push_str(&kept);
    }
    Ok(())
}

fn untracked(
    root: &NamedRoot,
    report: &mut WorkingDiffReport,
    c: &CancellationScope,
) -> eyre::Result<()> {
    let base = root.path.as_path();
    let excluded = globs(&root.exclude_globs)?;
    let files = checked(
        base,
        &[
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--",
            ".",
        ],
    )?;
    for rel in files.split_terminator('\0') {
        c.bail_if_cancelled()?;
        let file = format!("{}{rel}", root.snapshot_prefix);
        let reason = skip_reason(rel);
        if excluded.is_match(rel)
            || !visible_in_diff(rel)
            || !matches!(reason, None | Some("binary_ext"))
        {
            report.filtered_sections += 1;
            continue;
        }
        let path = base.join(rel);
        let Some(canon) = canonical_within(base, &path) else {
            report.skipped_untracked.push(file);
            continue;
        };
        if reason == Some("binary_ext")
            || !path.symlink_metadata().is_ok_and(|meta| meta.is_file())
            || !canon
                .metadata()
                .is_ok_and(|meta| meta.len() <= MAX_FILE_BYTES as u64)
        {
            report.skipped_untracked.push(file);
            continue;
        }
        let Ok(text) = fs::read_to_string(&canon) else {
            report.skipped_untracked.push(file);
            continue;
        };
        if text.contains('\0') || text.len() > MAX_FILE_BYTES {
            report.skipped_untracked.push(file);
            continue;
        }
        let mut lines = text.lines();
        let body = lines.by_ref().take(400).collect::<Vec<_>>().join("\n");
        if lines.next().is_some() {
            report.truncated_files.push(file.clone());
        }
        writeln!(
            report.diff,
            "diff --git a/{file} b/{file}\nnew file mode 100644\n{}",
            unified_file_diff(&file, None, Some(&body))
        )?;
    }
    Ok(())
}

/// Distinguish a clean tree from the absence of a Git work tree.
pub(super) fn working_diff(
    roots: &RootSet,
    c: &CancellationScope,
) -> eyre::Result<WorkingDiffReport> {
    let mut report = WorkingDiffReport::default();
    for root in roots.as_slice() {
        c.bail_if_cancelled()?;
        let base = root.path.as_path();
        eyre::ensure!(base.is_absolute(), "expected an absolute git root");
        let result = checked(base, &["rev-parse", "--is-inside-work-tree"]).and_then(|inside| {
            eyre::ensure!(inside.trim() == "true", "not a Git work tree");
            tracked(root, &mut report, c)?;
            untracked(root, &mut report, c)
        });
        if let Err(error) = result {
            c.bail_if_cancelled()?;
            tracing::warn!(%error, root = root.alias.as_str(), "Git inspection failed");
            report.failed_roots.push(root.alias.as_str().to_owned());
        } else {
            report.git_roots_checked += 1;
        }
    }
    report.diff = redact_secrets(&report.diff).0;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RootRole;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    use teamy_cancellation::CancellationToken;

    #[test]
    fn tracked_lockfile_changes_are_visible_but_secrets_stay_out() {
        assert!(visible_in_diff("Cargo.lock"));
        assert!(!include("Cargo.lock"));
        assert!(!visible_in_diff("dist/.env"));
        assert!(!visible_in_diff("nested/ID_RSA"));
    }

    #[test]
    fn supplied_diff_checks_both_names_and_excludes_whole_sections() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut root =
            NamedRoot::parse_cli_spec(&format!("app={}", dir.path().display()), RootRole::Peer)?;
        root.exclude_globs.push("private/**".into());
        let roots = RootSet::new(vec![root])?;
        let good = "--- a/app/good file.rs\t2024-06-25\n+++ b/app/good file.rs\n@@ -1 +1 @@\n+ok\n";
        for header in [
            "diff --git a/app/.ENV.local b/app/normal",
            "diff --git a/app/normal b/app/.env",
            "diff --git a/app/old b/app/new\nrename from old\nrename to .env",
            "diff --git a/app/old b/app/new\n--- a/app/old\n+++ b/app/trace.HAR",
            "diff --git \"a/app/.env\" \"b/app/other file\"",
            "diff --git not-decodable .env",
            "diff\t--git a/.env b/ok",
            "---\ta/.env\n+++\tb/file",
            "diff --git a/app/ok b/app/.env unexpected",
            "diff --git a/app/.env b/app/.env\n@@ -1 +1 @@\n--- old\n+++ new",
            "--- .env\n+++ public",
            "--- /dev/null\n+++ b/app/.ENV.local\t2026-01-01",
            "--- a/app/private/foo.rs\n+++ b/app/ok.rs",
            "--- a/app/ok.rs\n+++ b/app/private/foo.rs",
        ] {
            let input = format!("{good}{header}\n@@ -1 +1 @@\n+DB_PASSWORD=supersecret\n{good}");
            let (filtered, omitted) = filter_supplied_diff(&input, &roots);
            assert_eq!(omitted.len(), 1, "{header}");
            assert_eq!(filtered, good.repeat(2), "{header}");
        }
        Ok(())
    }

    #[test]
    fn broken_untracked_link_and_binary_files_are_reported() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        checked(dir.path(), &["init", "--quiet"])?;
        let root =
            NamedRoot::parse_cli_spec(&format!("app={}", dir.path().display()), RootRole::Peer)?;
        let roots = RootSet::new(vec![root])?;
        fs::write(dir.path().join("binary.dat"), b"hello\0world")?;
        fs::write(dir.path().join("image.png"), b"png")?;
        let mut expected = vec!["app/binary.dat", "app/image.png"];
        match symlink(dir.path().join("missing"), dir.path().join("broken.rs")) {
            Ok(()) => {
                expected.insert(1, "app/broken.rs");
            }
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(1314) => {}
            Err(error) => return Err(error.into()),
        }
        let report = CancellationToken::new().with_scope(|c| working_diff(&roots, &c))?;
        assert_eq!(report.git_roots_checked, 1);
        assert_eq!(report.diff, "");
        assert_eq!(report.skipped_untracked, expected);
        Ok(())
    }
}
