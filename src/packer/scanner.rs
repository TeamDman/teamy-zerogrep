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

/// # Errors
/// Reports invalid exclusions, traversal errors and cancellation.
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
    let mut paths = Vec::new();
    for entry in ignore::WalkBuilder::new(base)
        .hidden(false)
        .require_git(false)
        .parents(false)
        .git_global(false)
        .ignore(false)
        .filter_entry(|e| {
            e.depth() == 0
                || !ALWAYS_SKIP_DIRS.contains(&e.file_name().to_str().unwrap_or_default())
        })
        .build()
    {
        c.bail_if_cancelled()?;
        let entry = entry?;
        if entry.file_type().is_some_and(|t| t.is_file()) {
            let rel = entry
                .path()
                .strip_prefix(base)?
                .to_str()
                .ok_or_else(|| eyre::eyre!("non-UTF8 filename"))?
                .replace('\\', "/");
            paths.push((rel, entry.into_path()));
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
            } else if dunce::canonicalize(&path).is_ok_and(|p| p.starts_with(base)) {
                read(&path, &rel, limit).map(|s| redact_secrets(&s))
            } else {
                Err("outside_root")
            };
            Ok((format!("{}{rel}", root.snapshot_prefix), result))
        })
        .collect::<eyre::Result<Vec<_>>>()?;
    let mut report = ScanReport::default();
    let mut files = Files::new();
    for (path, result) in rows {
        match result {
            Ok((text, counts)) => {
                files.insert(path, text);
                for (k, n) in counts {
                    *report.redactions.entry(k).or_default() += n;
                }
            }
            Err(reason) => *report.skipped.entry(reason.into()).or_default() += 1,
        }
    }
    report.included = files.keys().cloned().collect();
    timer.finish();
    Ok((files, report))
}
