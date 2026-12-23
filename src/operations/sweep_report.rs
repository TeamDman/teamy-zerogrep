use super::SweepUsage;
use super::SweptFunction;
use facet::Facet;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;

const NEAR_LIMIT: usize = 40;

#[derive(Debug, Clone, Default, Facet)]
pub struct SweepReport {
    pub rule: String,
    pub mode: String,
    pub flagged: Vec<SweptFunction>,
    pub near: Vec<SweptFunction>,
    pub functions_judged: usize,
    pub files_judged: usize,
    pub candidates: usize,
    pub snap: SweepUsage,
    pub confirm_calls: usize,
    pub confirm_tokens: usize,
    pub confirm_cost_usd: f64,
    pub confirm_errors: Vec<String>,
    pub cost_usd: f64,
    pub latency_s: f64,
}

fn render(out: &mut String, v: &SweptFunction) {
    let u = &v.unit;
    let _ = writeln!(
        out,
        "- `{}:{}` `{}` (lines {}-{}, score {:.2}) {}",
        u.file, u.start, u.qualname, u.start, u.end, v.score, v.evidence
    );
}

impl SweepReport {
    fn unlisted_near<'a>(
        &'a self,
        rule: &'a str,
        listed: &'a BTreeSet<String>,
    ) -> impl Iterator<Item = &'a SweptFunction> {
        self.near
            .iter()
            .filter(move |v| !listed.contains(&v.key_for_rule(rule)))
    }

    #[must_use]
    pub fn rendered_keys(&self, rule: &str, already_listed: &BTreeSet<String>) -> BTreeSet<String> {
        self.flagged
            .iter()
            .chain(self.unlisted_near(rule, already_listed).take(NEAR_LIMIT))
            .map(|v| v.key_for_rule(rule))
            .collect()
    }

    #[must_use]
    pub fn to_markdown(&self, rule: &str, listed: &BTreeSet<String>) -> String {
        let mut out = format!(
            "# ZeroGrep sweep ({})\n\n**Rule** {}\n\nJudged {} functions in {} files in {:.1}s for ${:.4}. {} candidates, {} reported.\n",
            self.mode,
            rule.trim().chars().take(400).collect::<String>(),
            self.functions_judged,
            self.files_judged,
            self.latency_s,
            self.cost_usd,
            self.candidates,
            self.flagged.len()
        );
        for error in self.snap.errors.iter().chain(&self.confirm_errors).take(5) {
            let _ = writeln!(out, "\n**Incomplete** {error}");
        }
        if self.flagged.is_empty() {
            out.push_str("\nNo function is flagged.\n");
        } else {
            out.push_str("\n## Flagged functions\n\n");
        }
        let mut again = BTreeMap::new();
        for v in &self.flagged {
            if listed.contains(&v.key_for_rule(rule)) {
                again
                    .entry(&v.unit.file)
                    .or_insert_with(Vec::new)
                    .push(format!("`{}` {}", v.unit.qualname, v.unit.start));
            } else {
                render(&mut out, v);
            }
        }
        if !again.is_empty() {
            out.push_str("\n## Flagged again\n\n");
            for (path, names) in again {
                let _ = writeln!(out, "- `{path}` {}", names.join(", "));
            }
        }
        let mut near = self.unlisted_near(rule, listed).peekable();
        if near.peek().is_some() {
            out.push_str("\n## Near misses (0.20 to below 0.50)\n\n");
            for v in near.by_ref().take(NEAR_LIMIT) {
                render(&mut out, v);
            }
            let remaining = near.count();
            if remaining > 0 {
                let _ = writeln!(out, "- … and {remaining} more near misses");
            }
        }
        out
    }
}
