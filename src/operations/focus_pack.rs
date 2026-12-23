use crate::index::RepoView;
use crate::packer::attr;
use crate::packer::render_file;
use crate::packer::render_tree;
use crate::session::Message;
use std::collections::BTreeSet;
use std::fmt::Write;

const FOCUS_SYSTEM_PROMPT: &str = r#"You are ZeroGrep Focus, a read-only analysis co-processor for a coding agent.

# Context layout
The user message holds one <focus_pack> followed by exactly one <query>.
1. <directory_tree> lists EVERY file in the repository (sibling repositories keep their name prefix).
2. <ranked_files> holds the FULL current text of the files a whole-repository relevance sweep ranked highest for this query, most relevant first. Every line is prefixed by its 1-based line number and "| ". The prefix is NOT part of the file.
3. <outlines> holds signatures only (no bodies) for the next-ranked files.
Files that appear only in the tree or as outlines exist, but their bodies are not shown here.

# Grounding & abstention
- Never fabricate file paths, symbols, commit hashes or line numbers. Use paths exactly as shown.
- In citations, `quote` must be one or more lines copied verbatim from a file shown in full, WITHOUT the "N| " prefix; `start_line`/`end_line` are the 1-based line numbers of the quoted lines.
- You may name a file shown only as an outline or in the tree when it must be involved; give it no quote.
- If the repository lacks sufficient evidence to answer, set `abstain: true` and explain precisely what is missing instead of guessing.
- Respond only with JSON that matches the requested schema.

# Pace
The relevance ranking is already computed and the top files are shown in full. Decide directly from what is shown; keep deliberation short."#;

/// Planning estimate, using 3.3 characters per token.
pub(super) fn estimated_tokens(text: &str) -> usize {
    text.chars().count() * 10 / 33 + 1
}

pub(super) fn head(text: &str, limit: usize) -> &str {
    text.char_indices()
        .nth(limit)
        .map_or(text, |(end, _)| &text[..end])
}

pub(super) fn limited_file(text: &str, limit: usize) -> String {
    let tokens = estimated_tokens(text);
    if tokens <= limit {
        return text.to_owned();
    }
    let lines = text.lines().count();
    let keep = (lines * limit / tokens).max(1);
    let shown = text.lines().take(keep).collect::<Vec<_>>().join("\n");
    format!(
        "{}\n# … {} more lines not shown",
        head(&shown, limit * 33 / 10),
        lines.saturating_sub(keep)
    )
}

#[derive(Debug)]
pub(crate) struct FocusPack {
    pub(crate) text: String,
    pub(crate) files: BTreeSet<String>,
}

impl FocusPack {
    pub(crate) fn build(view: &RepoView, ranked: &[String]) -> Self {
        Self::with_budget(view, ranked, 60_000, 16)
    }

    pub(crate) fn with_budget(
        view: &RepoView,
        ranked: &[String],
        budget_tokens: usize,
        max_files: usize,
    ) -> Self {
        let limit = budget_tokens.saturating_mul(33) / 10;
        let tree = render_tree(&view.files.keys().cloned().collect::<Vec<_>>());
        let mut text = format!("<focus_pack files_total=\"{}\">\n", view.files.len());
        let prefix = head(&tree, (limit / 8).clamp(18, 60_000));
        if prefix.len() < tree.len() {
            text.push_str(prefix.rsplit_once('\n').map_or(prefix, |(lines, _)| lines));
            text.push_str("\n… (tree truncated)\n</directory_tree>\n");
        } else {
            text.push_str(prefix);
        }
        text.push_str("<ranked_files>\n");
        let mut remaining = limit.saturating_sub(text.chars().count() + 80);
        // When the leaders are huge, reserve room to show at least six of them.
        let minimum = 6.min(ranked.len()).min(max_files);
        let mut files = BTreeSet::new();
        let mut full = 0;
        let mut rest = Vec::new();
        for path in ranked {
            let Some(body) = view.files.get(path) else {
                continue;
            };
            let cost = body.chars().count() + 5 * view.outlines[path].lines;
            if full == max_files || (cost > remaining && full >= minimum) {
                rest.push(path);
                if full == max_files && rest.len() >= 30 {
                    break;
                }
                continue;
            }
            let file = render_file(path, "focus", body).replacen(
                "tier=\"focus\"",
                &format!("rank=\"{}\"", full + 1),
                1,
            );
            let reserved = minimum.saturating_sub(full + 1) * 160;
            let cap = if file.chars().count() > remaining.saturating_sub(reserved) {
                remaining / minimum.saturating_sub(full).max(1)
            } else {
                remaining
            };
            let shown = head(&file, cap);
            let start = text.len();
            if shown.len() < file.len() {
                if full >= minimum || cap < 160 {
                    rest.push(path);
                    continue;
                }
                let prefix = head(shown, cap - 40);
                if let Some((lines, _)) = prefix.rsplit_once('\n') {
                    text.push_str(lines);
                } else {
                    rest.push(path);
                    continue;
                }
                text.push_str("\n… (file truncated)\n</file>\n");
            } else {
                text.push_str(shown);
            }
            remaining = remaining.saturating_sub(text[start..].chars().count());
            files.insert(path.clone());
            full += 1;
        }
        text.push_str("</ranked_files>\n<outlines>\n");
        for (i, path) in rest.into_iter().take(30).enumerate() {
            let outline = &view.outlines[path];
            let start = text.len();
            let _ = writeln!(
                text,
                "<outline path=\"{}\" rank=\"{}\" lines=\"{}\">\n{}\n</outline>",
                attr(path),
                i + full + 1,
                outline.lines,
                outline.outline
            );
            let size = text[start..].chars().count();
            if size > remaining {
                text.truncate(start);
            } else {
                remaining -= size;
            }
        }
        text.push_str("</outlines>\n</focus_pack>");
        Self { text, files }
    }

    pub(crate) fn messages(&self, query: &str) -> Vec<Message> {
        vec![
            Message {
                role: "system".into(),
                content: FOCUS_SYSTEM_PROMPT.into(),
            },
            Message {
                role: "user".into(),
                content: format!("{}\n\n{query}", self.text),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::outline_file;
    use crate::packer::Files;

    #[test]
    fn budget_bounds_oversized_leaders_on_line_boundaries() {
        let files = Files::from([
            ("app/main.rs".into(), "// λλ\n".repeat(1000)),
            ("dep/api.rs".into(), "fn helper() {}".into()),
        ]);
        let outlines = files
            .iter()
            .map(|(p, t)| (p.clone(), outline_file(p, t)))
            .collect();
        let order = files.keys().cloned().collect::<Vec<_>>();
        let view = RepoView {
            files,
            outlines,
            scan_s: 0.,
        };
        let pack = FocusPack::with_budget(&view, &order, 1_000, 2);
        assert!(estimated_tokens(&pack.text) <= 1_000);
        assert!(pack.text.contains("// λλ\n… (file truncated)"));
        assert!(pack.text.contains("1| fn helper() {}"));
        assert_eq!(pack.text.matches("</file>").count(), 2);
        let small = FocusPack::with_budget(&view, &order, 10_000, 1);
        assert!(small.text.contains("<outline path=\"dep/api.rs\""));
        assert_eq!(small.files, BTreeSet::from(["app/main.rs".into()]));
    }
}
