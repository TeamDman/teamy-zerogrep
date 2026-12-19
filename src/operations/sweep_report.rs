use super::SweepUsage;
use super::SweptFunction;
use facet::Facet;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;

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
    #[must_use]
    pub fn keys(&self) -> BTreeSet<String> {
        self.flagged
            .iter()
            .chain(&self.near)
            .map(SweptFunction::key)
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
            if listed.contains(&v.key()) {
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
        let near = self
            .near
            .iter()
            .filter(|v| !listed.contains(&v.key()))
            .collect::<Vec<_>>();
        if !near.is_empty() {
            out.push_str("\n## Near misses (0.20 to below 0.50)\n\n");
            for v in near.iter().take(40) {
                render(&mut out, v);
            }
            if near.len() > 40 {
                let _ = writeln!(out, "- … and {} more near misses", near.len() - 40);
            }
        }
        out
    }
}
