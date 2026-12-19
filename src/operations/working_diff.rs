use crate::domain::NamedRoot;
use crate::domain::RootSet;
use crate::packer::MAX_FILE_BYTES;
use crate::packer::globs;
use crate::packer::redact_secrets;
use crate::packer::skip_reason;
use crate::session::unified_file_diff;
use regex::Regex;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Output;
use std::sync::LazyLock;
use teamy_cancellation::CancellationScope;

fn git(root: &Path, args: &[&str]) -> eyre::Result<Output> {
    Ok(Command::new("git")
        .current_dir(root)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .output()?)
}

fn checked(root: &Path, args: &[&str]) -> eyre::Result<String> {
    let output = git(root, args)?;
    eyre::ensure!(
        output.status.success(),
        "git {} failed in {}",
        args[0],
        root.display()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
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
    let name = path.rsplit('/').next().unwrap_or_default();
    !path.contains(['\\', '\0', '\n', '\r'])
        && skip_reason(&name.to_ascii_lowercase()) != Some("secret_filename")
}

pub(super) fn include(path: &str) -> bool {
    visible_in_diff(path) && skip_reason(path).is_none()
}

fn tracked(root: &NamedRoot, out: &mut String, c: &CancellationScope) -> eyre::Result<()> {
    let dir = root.path.as_path();
    let prefix = &root.snapshot_prefix;
    let src = format!("--src-prefix=a/{prefix}");
    let dst = format!("--dst-prefix=b/{prefix}");
    let head = git(dir, &["rev-parse", "--verify", "HEAD"])?
        .status
        .success();
    let revisions = if head {
        vec!["HEAD"]
    } else {
        vec!["--cached", ""]
    };
    let excluded = globs(&root.exclude_globs)?;
    for revision in revisions {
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
        let mut keep = false;
        for line in diff.lines() {
            if line.starts_with("diff --git ") {
                keep = paths(line).is_some_and(|(a, b)| {
                    [a, b].iter().all(|p| {
                        p.strip_prefix(prefix)
                            .is_some_and(|rel| visible_in_diff(rel) && !excluded.is_match(rel))
                    })
                });
            }
            if keep {
                writeln!(out, "{line}")?;
            }
        }
    }
    Ok(())
}

fn untracked(root: &NamedRoot, out: &mut String, c: &CancellationScope) -> eyre::Result<()> {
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
        if !include(rel) || excluded.is_match(rel) {
            continue;
        }
        let path = base.join(rel);
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_file()
            || meta.len() > MAX_FILE_BYTES as u64
            || !dunce::canonicalize(&path)?.starts_with(base)
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        if text.contains('\0') {
            continue;
        }
        let file = format!("{}{rel}", root.snapshot_prefix);
        let body = text.lines().take(400).collect::<Vec<_>>().join("\n");
        writeln!(
            out,
            "diff --git a/{file} b/{file}\nnew file mode 100644\n{}",
            unified_file_diff(&file, None, Some(&body))
        )?;
    }
    Ok(())
}

/// Distinguish a clean tree from the absence of a Git work tree.
pub(super) fn working_diff(roots: &RootSet, c: &CancellationScope) -> eyre::Result<Option<String>> {
    let mut found = false;
    let mut out = String::new();
    for root in roots.as_slice() {
        c.bail_if_cancelled()?;
        let base = root.path.as_path();
        eyre::ensure!(base.is_absolute(), "expected an absolute git root");
        let check = git(base, &["rev-parse", "--is-inside-work-tree"])?;
        if !check.status.success() || String::from_utf8_lossy(&check.stdout).trim() != "true" {
            continue;
        }
        found = true;
        tracked(root, &mut out, c)?;
        untracked(root, &mut out, c)?;
    }
    Ok(found.then(|| redact_secrets(&out).0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracked_lockfile_changes_are_visible_but_secrets_stay_out() {
        assert!(visible_in_diff("Cargo.lock"));
        assert!(!include("Cargo.lock"));
        assert!(!visible_in_diff("dist/.env"));
        assert!(!visible_in_diff("nested/ID_RSA"));
    }
}
