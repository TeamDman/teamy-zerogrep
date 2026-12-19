use super::Files;
use super::to_lines;
use std::collections::BTreeMap;
use std::fmt::Write;

pub(crate) fn attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

#[must_use]
pub fn render_file(path: &str, tier: &str, text: &str) -> String {
    let lines = to_lines(text);
    let mut out = format!(
        "<file path=\"{}\" tier=\"{}\" lines=\"{}\">\n",
        attr(path),
        attr(tier),
        lines.len()
    );
    for (i, line) in lines.iter().enumerate() {
        let _ = writeln!(out, "{}| {line}", i + 1);
    }
    out.push_str("</file>\n");
    out
}

#[must_use]
pub fn render_tree(paths: &[String]) -> String {
    let mut dirs = BTreeMap::new();
    for path in paths {
        let (d, n) = path.rsplit_once('/').unwrap_or((".", path));
        dirs.entry(d).or_insert_with(Vec::new).push(n);
    }
    let mut out = String::from("<directory_tree>\n");
    for (d, mut names) in dirs {
        names.sort_unstable();
        let _ = writeln!(out, "{d}/ ({}): {}", names.len(), names.join(", "));
    }
    out.push_str("</directory_tree>\n");
    out
}

#[must_use]
pub fn wrap_base_snapshot(body: &str, sha: &str) -> String {
    format!("<base_snapshot sha256=\"{sha}\">\n{body}</base_snapshot>")
}

#[must_use]
pub fn parse_snapshot_files(text: &str) -> Files {
    let mut files = Files::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if matches!(line, "<T4_GIT_HISTORY>" | "<repo_history>") {
            let end = if line == "<repo_history>" {
                "</repo_history>"
            } else {
                "</T4_GIT_HISTORY>"
            };
            lines.by_ref().take_while(|l| *l != end).for_each(drop);
            continue;
        }
        let Some((path, _)) = line
            .strip_prefix("<file path=\"")
            .and_then(|s| s.split_once("\" tier=\""))
        else {
            continue;
        };
        let path = path
            .replace("&quot;", "\"")
            .replace("&#x27;", "'")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        let content = lines
            .by_ref()
            .take_while(|l| *l != "</file>")
            .filter_map(|l| l.split_once("| ").map(|(_, s)| s))
            .collect::<Vec<_>>()
            .join("\n");
        files.insert(path, content);
    }
    files
}
