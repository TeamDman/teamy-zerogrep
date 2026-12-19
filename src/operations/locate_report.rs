use super::CallUsage;
use super::LocatedFile;
use super::SweepUsage;
use facet::Facet;
use std::collections::BTreeSet;
use std::fmt::Write;

#[derive(Debug, Clone, Default, Facet)]
pub struct LocateReport {
    pub task: String,
    pub files: Vec<LocatedFile>,
    pub candidates: Vec<(String, f64)>,
    pub mode: String,
    pub files_total: usize,
    pub snap: SweepUsage,
    pub savant: Option<CallUsage>,
    pub cost_usd: f64,
    pub latency_s: f64,
    pub error: Option<String>,
    pub related_tests: Vec<String>,
}

impl LocateReport {
    #[must_use]
    pub fn to_markdown(&self) -> String {
        let mut out = format!(
            "# ZeroGrep locate ({})\n\n**Task** {}\n\nSwept {} files in {:.1}s for ${:.4} ({} Snap questions).\n",
            self.mode,
            self.task.trim().chars().take(400).collect::<String>(),
            self.files_total,
            self.latency_s,
            self.cost_usd,
            self.snap.questions
        );
        for error in self.error.iter().chain(&self.snap.errors).take(5) {
            let _ = writeln!(out, "\n**Incomplete** {error}");
        }
        let mut chosen = BTreeSet::new();
        out.push_str("\n## Files to change\n\n");
        for f in &self.files {
            chosen.insert(&f.path);
            let _ = writeln!(
                out,
                "- `{}` - score {:.2} ({}) {}",
                f.path, f.score, f.source, f.why
            );
            for s in &f.symbols {
                let _ = writeln!(
                    out,
                    "  - `{}` (L{}-L{}) `{}`",
                    s.symbol, s.start, s.end, s.signature
                );
                if let Some(body) = &s.snippet {
                    let _ = writeln!(out, "\n```\n{body}\n```\n");
                }
            }
        }
        let rest = self
            .candidates
            .iter()
            .filter(|(p, _)| !chosen.contains(p))
            .take(8)
            .map(|(p, s)| format!("`{p}` {s:.2}"))
            .collect::<Vec<_>>();
        if !rest.is_empty() {
            let _ = writeln!(out, "\n## Next-ranked files\n\n{}", rest.join(", "));
        }
        if !self.related_tests.is_empty() {
            out.push_str("\n## Existing tests to run\n\n");
            for test in &self.related_tests {
                let _ = writeln!(out, "- `{test}`");
            }
        }
        out
    }
}
