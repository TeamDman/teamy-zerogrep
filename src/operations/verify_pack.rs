use super::focus_pack::head;
use super::working_diff::filter_supplied_diff;
use super::working_diff::hunk;
use super::working_diff::include;
use super::working_diff::paths;
use super::working_diff::unified_path;
use crate::domain::RootSet;
use crate::packer::MAX_FILE_BYTES;
use crate::packer::T3;
use crate::packer::attr;
use crate::packer::classify;
use crate::packer::redact_secrets;
use crate::packer::render_file;
use crate::verify::GroundingVerifier;
use regex::Regex;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::fs;
use std::sync::LazyLock;
use teamy_cancellation::CancellationScope;

const MAX_CHARS: usize = 180_000;
const MAX_DIFF_CHARS: usize = 40_000;
const END: &str = "</focus_pack>\n";

#[derive(Debug)]
pub(super) struct VerifyPack {
    pub text: String,
    pub tests: Vec<String>,
    pub verifier: GroundingVerifier,
    pub warnings: Vec<String>,
}

type Hunks = BTreeMap<String, Vec<(usize, usize)>>;

fn edits(diff: &str) -> (Vec<String>, Hunks) {
    let mut order = Vec::new();
    let mut hunks = Hunks::new();
    let mut current = None;
    for line in diff.lines() {
        if line.starts_with("diff --git ") || line.starts_with("+++ ") {
            current = paths(line)
                .map(|(_, to)| to)
                .or_else(|| line.strip_prefix("+++ ").map(unified_path))
                .filter(|s| include(s) && *s != "/dev/null");
            if let Some(path) = current
                && !hunks.contains_key(path)
            {
                order.push(path.to_owned());
                hunks.insert(path.to_owned(), vec![]);
            }
        } else if let Some(path) = current
            && let Some((_, start, count)) = hunk(line)
            && let Some(spans) = hunks.get_mut(path)
        {
            spans.push((
                start.saturating_sub(120).max(1),
                start.saturating_add(count.max(1)).saturating_add(120),
            ));
        }
    }
    (order, hunks)
}

fn sliced(path: &str, text: &str, spans: &[(usize, usize)]) -> String {
    let lines = text.lines().collect::<Vec<_>>();
    let n = lines.len();
    let mut merged: Vec<(usize, usize)> = vec![];
    let mut sorted = spans.to_vec();
    sorted.sort_unstable();
    for (start, end) in sorted {
        if start > n {
            continue;
        }
        let end = end.min(n);
        if let Some(last) = merged.last_mut()
            && start <= last.1 + 10
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    let mut out = format!(
        "<file path=\"{}\" tier=\"focus\" lines=\"{n}\" sliced=\"around_diff\">\n",
        attr(path)
    );
    for (start, end) in merged {
        let _ = writeln!(out, "# --- lines {start}-{end} of {n} ---");
        for i in start..=end {
            let _ = writeln!(out, "{i}| {}", lines[i - 1]);
        }
    }
    out.push_str("</file>\n");
    out
}

fn render(
    verifier: &GroundingVerifier,
    path: &str,
    hunks: &Hunks,
    remaining: usize,
) -> Option<(String, String)> {
    let (resolved, label) = verifier.resolve(path)?;
    if !include(&label) || resolved.metadata().ok()?.len() > MAX_FILE_BYTES as u64 {
        return None;
    }
    let raw = fs::read_to_string(resolved).ok()?;
    if raw.contains('\0') {
        return None;
    }
    let text = redact_secrets(&raw).0;
    let mut rendered = render_file(&label, "focus", &text);
    if rendered.chars().count() > remaining {
        let spans = hunks.get(path)?;
        if !spans.is_empty() {
            rendered = sliced(&label, &text, spans);
        }
        if rendered.chars().count() > remaining {
            let cut = rendered
                .chars()
                .take(remaining.saturating_sub(8))
                .collect::<String>();
            let (body, _) = cut.rsplit_once('\n')?;
            rendered = format!("{body}\n</file>\n");
        }
    }
    Some((label, rendered))
}

impl VerifyPack {
    pub(super) fn build(
        roots: RootSet,
        diff: &str,
        mut warnings: Vec<String>,
        c: &CancellationScope,
    ) -> eyre::Result<Self> {
        static DEFINITION: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?m)^(?:\+.*?|@@ .*? @@\s*(?:async\s+)?)\b(?:def|class|fn|func|function)\s+([A-Za-z_]\w*)").expect("symbol expression")
        });
        c.bail_if_cancelled()?;
        let (diff, omitted) = filter_supplied_diff(diff, &roots);
        if !omitted.is_empty() {
            warnings.push(format!(
                "Filtered {} excluded or unrecognized file sections",
                omitted.len()
            ));
        }
        let verifier = GroundingVerifier::new(roots);
        let (files, hunks) = edits(&diff);
        let symbols = DEFINITION
            .captures_iter(&diff)
            .map(|m| m[1].to_owned())
            .collect::<Vec<_>>();
        let source = files
            .into_iter()
            .filter(|f| classify(f) != T3)
            .collect::<Vec<_>>();
        let tests = verifier.related_tests(&symbols, &source, 10, c)?;
        let mut paths = source;
        let mut added = 0;
        for test in &tests {
            let path = test.split("::").next().unwrap_or_default();
            if !paths.iter().any(|s| s == path) {
                paths.push(path.into());
                added += 1;
                if added == 3 {
                    break;
                }
            }
        }
        let safe = head(&diff, MAX_DIFF_CHARS);
        if safe.len() < diff.len() {
            warnings.push(format!(
                "Unified diff truncated to {MAX_DIFF_CHARS} characters"
            ));
        }
        let mut text = format!(
            "<focus_pack mode=\"verify_change\">\n<unified_diff>\n{safe}\n</unified_diff>\n"
        );
        if !warnings.is_empty() {
            let disclosure = attr(&redact_secrets(&warnings.join("\n")).0);
            writeln!(
                text,
                "<coverage_warnings>\n{disclosure}\n</coverage_warnings>"
            )?;
        }
        let mut remaining = MAX_CHARS.saturating_sub(text.chars().count() + END.len());
        let mut allowed = BTreeSet::new();
        for path in paths {
            c.bail_if_cancelled()?;
            if remaining < 2_000 {
                break;
            }
            if let Some((label, file)) = render(&verifier, &path, &hunks, remaining) {
                allowed.insert(label);
                remaining = remaining.saturating_sub(file.chars().count());
                text.push_str(&file);
            }
        }
        text.push_str(END);
        Ok(Self {
            text,
            tests,
            verifier: verifier.with_allowed_files(allowed),
            warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slices_keep_real_numbers_merge_nearby_hunks_and_handle_unicode() {
        let diff = "diff --git a/core.rs b/core.rs\n@@ -350 +350 @@\n@@ -360 +360,2 @@";
        let (_, hunks) = edits(diff);
        let text = sliced("core.rs", &"é\n".repeat(700), &hunks["core.rs"]);
        assert!(text.contains("230| é"));
        assert!(text.contains("482| é"));
        assert_eq!(text.matches("350| é").count(), 1);
        assert!(!text.contains("229| é"));
    }
}
