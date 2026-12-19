use super::focus_pack::head;
use crate::index::FunctionUnit;
use crate::index::terms;
use facet::Facet;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Facet)]
pub struct LocatedSymbol {
    pub symbol: String,
    pub start: usize,
    pub end: usize,
    pub signature: String,
    pub score: Option<f64>,
    pub snippet: Option<String>,
}

fn signature(lines: &[&str]) -> String {
    let mut parts = Vec::new();
    for (i, line) in lines.iter().take(4).enumerate() {
        let chunk = line.trim();
        if chunk.is_empty() {
            break;
        }
        parts.extend(chunk.split_whitespace());
        if chunk.ends_with([':', '{']) || (i > 0 && chunk.contains(')')) {
            break;
        }
    }
    let text = parts.join(" ");
    if text.chars().count() <= 120 {
        text
    } else {
        format!("{}...", head(&text, 117))
    }
}

impl LocatedSymbol {
    pub(super) fn query_terms(task: &str) -> BTreeSet<String> {
        terms(task)
            .into_iter()
            .filter(|t| {
                t.len() >= 3
                    && !matches!(
                        t.as_str(),
                        "must"
                            | "use"
                            | "using"
                            | "fix"
                            | "add"
                            | "update"
                            | "change"
                            | "file"
                            | "files"
                            | "code"
                    )
            })
            .collect()
    }

    pub(super) fn from_unit(
        unit: &FunctionUnit,
        lines: &[&str],
        query: &BTreeSet<String>,
        hydrate: bool,
    ) -> (usize, Self) {
        let lines = lines
            .get(unit.start.saturating_sub(1)..unit.end.min(lines.len()))
            .unwrap_or_default();
        let signature = signature(lines);
        let hits = |text: &str| {
            let words = terms(text).into_iter().collect::<BTreeSet<_>>();
            query.intersection(&words).count()
        };
        let limit = if hydrate { 46 } else { 36 };
        let score = 3 * hits(&unit.qualname)
            + 2 * hits(&signature)
            + hits(&lines[..limit.min(lines.len())].join("\n"));
        (
            score,
            Self {
                symbol: unit.qualname.clone(),
                start: unit.start,
                end: unit.end,
                signature,
                score: None,
                snippet: None,
            },
        )
    }
}
