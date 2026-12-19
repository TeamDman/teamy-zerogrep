use super::grounding_file::GroundingFile;
use super::grounding_verifier::within;
use crate::domain::RootSet;
use crate::index::outline_file;
use crate::packer::ALWAYS_SKIP_DIRS;
use crate::packer::T3;
use crate::packer::classify;
use crate::packer::extension;
use crate::packer::skip_reason;
use ignore::WalkBuilder;
use regex::Regex;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;

fn tests(roots: &RootSet) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    for root in roots.as_slice() {
        let base = root.path.as_path();
        if !base.is_absolute() {
            continue;
        }
        let walker = WalkBuilder::new(base)
            .parents(false)
            .git_global(false)
            .filter_entry(|e| {
                let name = e.file_name().to_str().unwrap_or_default();
                e.depth() == 0 || (!ALWAYS_SKIP_DIRS.contains(&name) && name != "vendor")
            })
            .build();
        for entry in walker.flatten() {
            if !entry.file_type().is_some_and(|t| t.is_file()) || entry.file_name() == "conftest.py"
            {
                continue;
            }
            let Some(rel) = entry.path().strip_prefix(base).ok().and_then(Path::to_str) else {
                continue;
            };
            let rel = rel.replace('\\', "/");
            if skip_reason(&rel).is_some()
                || (classify(&rel) != T3
                    && !rel.ends_with("_test.rs")
                    && !rel.ends_with("_tests.rs"))
            {
                continue;
            }
            if let Some(path) = within(root, &rel)
                && let Some(raw) = GroundingFile::read_redacted(&path)
                && !raw.is_empty()
            {
                files.insert(format!("{}{rel}", root.snapshot_prefix), raw);
            }
        }
    }
    files
}

fn identifiers<'a>(values: impl Iterator<Item = &'a str>, limit: usize) -> Vec<&'a str> {
    let mut seen = BTreeSet::new();
    values
        .filter(|s| s.chars().count() >= 4 && seen.insert(*s))
        .take(limit)
        .collect()
}

fn select_symbols(
    symbols: &[String],
    files: &BTreeMap<String, String>,
    allow_common: bool,
) -> Vec<(Regex, usize)> {
    let terms = identifiers(
        symbols
            .iter()
            .filter_map(|s| {
                let s = s.trim().trim_matches('`');
                s.strip_suffix("()").unwrap_or(s).rsplit(['.', ':']).next()
            })
            .filter(|s| !s.starts_with("__") && s.len() <= 512),
        12,
    );
    let mut ranked = terms
        .into_iter()
        .filter_map(|s| {
            let re = Regex::new(&format!(r"\b{}\b", regex::escape(s))).ok()?;
            let df = files.values().filter(|text| re.is_match(text)).count();
            (df > 0).then_some((re, df))
        })
        .collect::<Vec<_>>();
    let max_df = (files.len() / 4).max(3);
    if allow_common && ranked.iter().all(|(_, df)| *df > max_df) {
        ranked.truncate(3);
    } else {
        ranked.retain(|(_, df)| *df <= max_df);
    }
    ranked
}

pub(super) fn rank(
    roots: &RootSet,
    symbols: &[String],
    edited: &[String],
    limit: usize,
) -> Vec<String> {
    let stems = identifiers(
        edited
            .iter()
            .filter_map(|f| Path::new(f).file_stem()?.to_str())
            .filter(|s| !matches!(*s, "__init__" | "utils" | "base" | "types" | "main")),
        6,
    );
    if limit == 0 || (symbols.is_empty() && stems.is_empty()) {
        return Vec::new();
    }
    let files = tests(roots);
    let terms = select_symbols(symbols, &files, stems.is_empty());
    let mut scored = Vec::new();
    for (path, text) in &files {
        let matched = terms
            .iter()
            .filter(|(pat, _)| pat.is_match(text))
            .collect::<Vec<_>>();
        let names = stems.iter().filter(|s| path.contains(**s)).count();
        let hits = matched
            .iter()
            .map(|(_, df)| (10 - 10 * df / files.len()).max(1))
            .sum::<usize>()
            + 3 * names;
        if hits == 0 {
            continue;
        }
        let before = scored.len();
        if extension(path) == ".py" {
            let lines = text.lines().collect::<Vec<_>>();
            for unit in outline_file(path, text)
                .functions
                .iter()
                .filter(|f| f.name().starts_with("test_"))
            {
                let body = lines[unit.start - 1..unit.end.min(lines.len())].join("\n");
                let score = 3 * matched
                    .iter()
                    .filter(|(pat, _)| pat.is_match(&body))
                    .count()
                    + 2 * names;
                if score > 0 {
                    scored.push((
                        Reverse(score * 10 + hits),
                        format!("{path}::{}", unit.name()),
                        path,
                    ));
                }
            }
        }
        if scored.len() == before {
            scored.push((Reverse(hits), path.clone(), path));
        }
    }
    scored.sort();
    let mut counts = BTreeMap::new();
    scored
        .into_iter()
        .filter_map(|(_, name, path)| {
            let count = counts.entry(path).or_insert(0);
            *count += 1;
            (*count <= 3).then_some(name)
        })
        .take(limit)
        .collect()
}
