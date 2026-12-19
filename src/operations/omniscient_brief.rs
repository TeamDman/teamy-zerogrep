use super::CallUsage;
use super::VerifiedFinding;
use crate::verify::Adjudication;
use crate::verify::CitationStatus;
use crate::verify::GroundingStats;
use crate::verify::LocalMatch;
use crate::verify::RouteInfo;
use crate::verify::VerifiedCitation;
use facet::Facet;
use facet_value::Value;
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone, Default, Facet)]
pub struct OmniscientBrief {
    pub primitive: String,
    pub task: String,
    pub abstained: bool,
    pub abstain_reason: String,
    pub summary: String,
    pub risk_level: Option<String>,
    pub verdict: Option<String>,
    pub findings: Vec<VerifiedFinding>,
    pub plan_steps: Vec<String>,
    pub related_tests: Vec<String>,
    pub quarantined: Vec<VerifiedCitation>,
    pub grounding: GroundingStats,
    pub adjudication: Adjudication,
    pub route: Option<RouteInfo>,
    pub usage: CallUsage,
    pub cache: BTreeMap<String, Value>,
    pub local_matches: Vec<LocalMatch>,
}

impl OmniscientBrief {
    pub fn citations(&self) -> impl Iterator<Item = &VerifiedCitation> {
        self.findings.iter().flat_map(|f| &f.citations)
    }

    #[must_use]
    pub fn to_markdown(&self, max_chars: usize) -> String {
        let mut text = format!("## ZeroGrep · {}\n", self.primitive);
        if let Some(route) = &self.route {
            let _ = write!(text, "_route: {}", route.route);
            if let Some(conf) = route.confidence {
                let _ = write!(text, " (p={conf:.2})");
            }
            text.push_str("_\n");
        }
        if self.abstained {
            let _ = writeln!(text, "**ABSTAINED** - {}", self.abstain_reason);
        }
        if !self.summary.is_empty() {
            let _ = writeln!(text, "{}", self.summary);
        }
        if let Some(risk) = &self.risk_level {
            let _ = writeln!(text, "**Risk level:** {risk}");
        }
        if let Some(verdict) = &self.verdict {
            let _ = writeln!(text, "**Verdict:** {verdict}");
        }
        if self.local_matches.is_empty() {
            for (i, finding) in self.findings.iter().enumerate() {
                render_finding(&mut text, i + 1, finding);
            }
            if !self.plan_steps.is_empty() {
                text.push_str("\n### Plan\n");
                for (i, step) in self.plan_steps.iter().enumerate() {
                    let _ = writeln!(text, "{}. {step}", i + 1);
                }
            }
            if !self.related_tests.is_empty() {
                text.push_str("\n### Existing tests to run\n");
                for t in &self.related_tests {
                    let _ = writeln!(text, "- `{t}`");
                }
            }
            let g = &self.grounding;
            let gate = if self.adjudication.adjudicated {
                "Snap-adjudicated"
            } else {
                "not adjudicated"
            };
            let _ = write!(
                text,
                "\n_Gate 1: {} exact, {} re-anchored, {} ungrounded citations stripped · Gate 2: {gate} · cache hit {:.1}% · ${:.4}_",
                g.exact, g.shifted, g.stripped, self.usage.cache_hit_pct, self.usage.cost_usd
            );
        } else {
            text.push_str("### Local matches\n");
            for m in self.local_matches.iter().take(40) {
                let _ = writeln!(
                    text,
                    "- `{}:{}` {}",
                    m.path,
                    m.line,
                    m.text.chars().take(160).collect::<String>()
                );
            }
        }
        if text.chars().count() > max_chars {
            let mark = "\n…[truncated]";
            text = text
                .chars()
                .take(max_chars.saturating_sub(mark.chars().count()))
                .chain(mark.chars().take(max_chars))
                .collect();
        }
        text
    }
}

fn render_finding(text: &mut String, index: usize, f: &VerifiedFinding) {
    let mut tags = vec![f.kind.clone()];
    tags.extend(f.status.clone());
    if let Some(severity) = &f.severity {
        tags.push(format!("severity={severity}"));
    }
    if f.likely_breaks == Some(true) {
        tags.push("likely-breaks".into());
    }
    if let Some(rel) = f.relevance {
        tags.push(format!("rel={rel:.2}"));
    }
    let _ = writeln!(text, "\n### {index}. [{}] {}", tags.join(", "), f.claim);
    if let Some(rule) = &f.invariant {
        let _ = writeln!(text, "_Invariant:_ {rule}");
    }
    if !f.detail.is_empty() {
        let _ = writeln!(text, "{}", f.detail);
    }
    if !f.commits.is_empty() {
        let _ = writeln!(text, "Commits: {}", f.commits.join(", "));
    }
    for c in &f.citations {
        let _ = write!(text, "- `{}:{}-{}`", c.file, c.start_line, c.end_line);
        if !c.symbol.is_empty() {
            let _ = write!(text, " `{}`", c.symbol);
        }
        if c.status == CitationStatus::Shifted {
            let _ = write!(text, " (shifted from {})", c.original_start);
        }
        let _ = writeln!(text, " - {}", c.why);
        if let Some(snippet) = &c.snippet {
            let _ = writeln!(text, "```\n{snippet}\n```");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markdown_caps_characters_without_splitting_unicode() {
        let brief = OmniscientBrief {
            summary: "Ω".repeat(200),
            ..Default::default()
        };
        for n in [0, 1, 12, 100] {
            assert_eq!(brief.to_markdown(n).chars().count(), n);
        }
        assert!(brief.to_markdown(100).ends_with("[truncated]"));
    }
}
