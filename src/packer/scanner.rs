use super::ALWAYS_SKIP_DIRS;
use super::DATA_EXTS;
use super::MANIFEST_NAMES;
use super::ScanReport;
use super::extension;
use super::globs;
use super::normalize_text;
use super::redact_secrets;
use super::skip_reason;
use crate::domain::CommandBudget;
use crate::domain::NamedRoot;
use crate::domain::canonical_within;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;
use teamy_cancellation::CancellationScope;

pub const MAX_FILE_BYTES: usize = 1 << 20;
pub const MINIFIED_MEAN_LINE_LEN: usize = 400;
pub type Files = BTreeMap<String, String>;

fn read(path: &Path, rel: &str, limit: usize) -> Result<String, &'static str> {
    let Ok(meta) = path.metadata() else {
        return Err("unreadable");
    };
    if meta.len() > MAX_FILE_BYTES as u64 {
        return Err("too_large");
    }
    let Ok(bytes) = fs::read(path) else {
        return Err("unreadable");
    };
    if bytes.len() > MAX_FILE_BYTES {
        return Err("too_large");
    }
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return Err("binary");
    }
    let Ok(text) = String::from_utf8(bytes) else {
        return Err("binary");
    };
    let text = normalize_text(&text);
    let n = text.chars().count();
    if n > 2000 && n > MINIFIED_MEAN_LINE_LEN * text.split('\n').count() {
        return Err("minified");
    }
    if limit > 0
        && text.len() > limit
        && DATA_EXTS.contains(&extension(rel).as_str())
        && !MANIFEST_NAMES.contains(&rel.rsplit('/').next().unwrap_or_default())
    {
        return Err("bulk_data");
    }
    Ok(text)
}

fn record_walk_error(root: &NamedRoot, report: &mut ScanReport, error: &ignore::Error) {
    tracing::warn!(%error, root = root.alias.as_str(), "skipping unreadable scan entry");
    report.skip("unreadable");
    if let ignore::Error::WithPath { path, .. } = error
        && let Ok(relative) = path.strip_prefix(root.path.as_path())
        && let Some(rel) = relative.to_str()
    {
        let mut key = format!("{}{}", root.snapshot_prefix, rel.replace('\\', "/"));
        if !rel.is_empty() {
            match path.symlink_metadata() {
                Ok(meta) if meta.is_dir() => key.push('/'),
                Ok(_) => {}
                Err(error) => {
                    // The failed entry could be a directory. Preserve any known descendants too.
                    tracing::warn!(%error, %key, "could not determine unreadable entry type");
                    report.unreadable_paths.push(format!("{key}/"));
                }
            }
        }
        report.unreadable_paths.push(key);
    } else if error.is_io() {
        // A failed directory iterator can lose the path. This scan cannot confirm removals.
        report.unreadable_paths.push(root.snapshot_prefix.clone());
    }
}

/// # Errors
/// Reports invalid roots, invalid exclusions and cancellation.
pub fn scan_repo(
    root: &NamedRoot,
    limit: usize,
    c: &CancellationScope,
) -> eyre::Result<(Files, ScanReport)> {
    c.bail_if_cancelled()?;
    let timer = CommandBudget::new("scan", Duration::from_secs(5));
    let base = root.path.as_path();
    eyre::ensure!(
        base.is_absolute() && base.is_dir(),
        "invalid scan root {}",
        base.display()
    );
    let exclude = globs(&root.exclude_globs)?;
    let mut report = ScanReport::default();
    let mut paths = Vec::new();
    for entry in ignore::WalkBuilder::new(base)
        .hidden(false)
        .require_git(false)
        .parents(true)
        .git_global(false)
        .ignore(false)
        .filter_entry(|e| {
            e.depth() == 0
                || !e.file_name().to_str().is_some_and(|name| {
                    ALWAYS_SKIP_DIRS.contains(&name.to_ascii_lowercase().as_str())
                })
        })
        .build()
    {
        c.bail_if_cancelled()?;
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                record_walk_error(root, &mut report, &error);
                continue;
            }
        };
        if let Some(error) = entry.error() {
            tracing::warn!(%error, path = %entry.path().display(), "error reading ignore rules");
        }
        if entry.file_type().is_some_and(|t| t.is_file()) {
            let Some(rel) = entry.path().strip_prefix(base)?.to_str() else {
                tracing::warn!(path = %entry.path().display(), "skipping non-UTF-8 filename");
                report.skip("non_utf8_filename");
                continue;
            };
            paths.push((rel.replace('\\', "/"), entry.into_path()));
        }
    }
    let rows = paths
        .into_par_iter()
        .map(|(rel, path)| {
            c.bail_if_cancelled()?;
            let result = if let Some(reason) = skip_reason(&rel) {
                Err(reason)
            } else if exclude.is_match(&rel) {
                Err("excluded_glob")
            } else if let Some(canon) = canonical_within(base, &path) {
                read(&canon, &rel, limit).map(|s| redact_secrets(&s))
            } else if path.symlink_metadata().is_ok_and(|m| m.is_symlink()) {
                Err("outside_root")
            } else {
                // The walker already saw a regular file. It may now be locked or unavailable.
                Err("unreadable")
            };
            Ok((format!("{}{rel}", root.snapshot_prefix), result))
        })
        .collect::<eyre::Result<Vec<_>>>()?;
    let mut files = Files::new();
    for (path, result) in rows {
        match result {
            Ok((text, counts)) => {
                files.insert(path, text);
                for (k, n) in counts {
                    *report.redactions.entry(k).or_default() += n;
                }
            }
            Err(reason) => {
                report.skip(reason);
                if reason == "unreadable" {
                    tracing::warn!(%path, "could not read file during scan");
                    report.unreadable_paths.push(path);
                }
            }
        }
    }
    report.included = files.keys().cloned().collect();
    report.unreadable_paths.sort_unstable();
    timer.finish();
    Ok((files, report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::RootRole;
    use teamy_cancellation::CancellationToken;

    fn peer(path: &Path) -> eyre::Result<NamedRoot> {
        NamedRoot::parse_cli_spec(&format!("peer={}", path.display()), RootRole::Peer)
    }

    #[test]
    fn nested_root_respects_ancestor_ignores_and_prunes_mixed_case_dirs() -> eyre::Result<()> {
        let repo = tempfile::tempdir()?;
        let nested = repo.path().join("src");
        fs::create_dir(repo.path().join(".git"))?;
        fs::write(repo.path().join(".gitignore"), "/src/ignored.rs\n")?;
        fs::create_dir_all(nested.join("Node_Modules"))?;
        for name in [
            "ok.rs",
            "ignored.rs",
            "Node_Modules/a.rs",
            "tiny.Har",
            ".ENV.local",
        ] {
            fs::write(nested.join(name), "sample")?;
        }
        let root = peer(&nested)?;
        let (_, report) = CancellationToken::new().with_scope(|c| scan_repo(&root, 0, &c))?;
        assert_eq!(report.included, ["peer/ok.rs"]);
        assert_eq!(report.skipped["secret_filename"], 2);
        assert!(!report.skipped.contains_key("skip_dir"));
        Ok(())
    }

    #[test]
    fn traversal_failure_records_the_unreadable_subtree() -> eyre::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = peer(dir.path())?;
        let path = root.path.as_path().join("subdir");
        fs::create_dir(&path)?;
        let mut report = ScanReport::default();
        let error = ignore::Error::WithPath {
            path,
            err: Box::new(ignore::Error::Io(std::io::Error::other("locked"))),
        };
        record_walk_error(&root, &mut report, &error);
        assert_eq!(report.skipped["unreadable"], 1);
        assert_eq!(report.unreadable_paths, ["peer/subdir/"]);
        let error = ignore::Error::Io(std::io::Error::other("iterator failed"));
        record_walk_error(&root, &mut report, &error);
        assert_eq!(report.unreadable_paths, ["peer/subdir/", "peer/"]);
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn non_utf8_filename_does_not_abort_scan() -> eyre::Result<()> {
        use std::ffi::OsString;
        #[cfg(unix)]
        use std::os::unix::ffi::OsStringExt;
        #[cfg(windows)]
        use std::os::windows::ffi::OsStringExt;

        #[cfg(unix)]
        let invalid = OsString::from_vec(vec![0xff]);
        #[cfg(windows)]
        let invalid = OsString::from_wide(&[0xd800]);

        let dir = tempfile::tempdir()?;
        let root = peer(dir.path())?;
        fs::write(dir.path().join(invalid), "bad name")?;
        fs::write(dir.path().join("ok.rs"), "good name")?;
        let (_, report) = CancellationToken::new().with_scope(|c| scan_repo(&root, 0, &c))?;
        assert_eq!(report.included, ["peer/ok.rs"]);
        assert_eq!(report.skipped["non_utf8_filename"], 1);
        Ok(())
    }
}
