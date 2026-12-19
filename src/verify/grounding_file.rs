use super::CitationStatus;
use super::VerifiedCitation;
use crate::index::FunctionUnit;
use crate::index::outline_file;
use crate::packer::MAX_FILE_BYTES;
use crate::packer::extension;
use crate::packer::normalize_text;
use crate::packer::redact_secrets;
use regex::Regex;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

/// One redacted disk read backs both verification and snippet hydration.
#[derive(Debug)]
pub(super) struct GroundingFile {
    lines: Vec<String>,
    normalized: Vec<String>,
    units: Vec<FunctionUnit>,
    exact_spans: bool,
}

fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn quote_lines(text: &str) -> Vec<String> {
    static PREFIX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*\d+\s*\|\s?").expect("line prefix regex"));
    text.lines()
        .map(|s| normalize(&PREFIX.replace(s, "")))
        .filter(|s| !matches!(s.as_str(), "" | "..." | "…"))
        .collect()
}

fn qualified_name(symbol: &str, name: &str) -> bool {
    name == symbol
        || (name.contains('.')
            && symbol
                .strip_suffix(name)
                .is_some_and(|prefix| prefix.ends_with('.')))
        || name
            .strip_suffix(symbol)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

impl GroundingFile {
    pub fn read_redacted(path: &Path) -> Option<String> {
        if path.metadata().ok()?.len() > MAX_FILE_BYTES as u64 {
            return None;
        }
        let raw = fs::read_to_string(path).ok()?;
        if raw.contains('\0') || raw.len() > MAX_FILE_BYTES {
            return None;
        }
        Some(redact_secrets(&normalize_text(&raw)).0)
    }

    pub fn read(path: &Path, snapshot: &str) -> Option<Self> {
        let text = Self::read_redacted(path)?;
        let outline = outline_file(snapshot, &text);
        Some(Self {
            lines: text.lines().map(str::to_owned).collect(),
            normalized: text.lines().map(normalize).collect(),
            exact_spans: outline.has_exact_spans(),
            units: outline.functions,
        })
    }

    // First and last lines may be partial, interior lines must match in full.
    fn quote_at(&self, index: usize, quote: &[String]) -> Option<(usize, usize)> {
        if !self.normalized.get(index)?.contains(quote.first()?) {
            return None;
        }
        let mut end = index + 1;
        for (j, q) in quote.iter().enumerate().skip(1) {
            while self.normalized.get(end)?.is_empty() {
                end += 1;
            }
            let line = self.normalized.get(end)?;
            if line != q && (j + 1 < quote.len() || !line.contains(q)) {
                return None;
            }
            end += 1;
        }
        Some((index + 1, end))
    }

    fn find_quote(&self, quote: &[String], start: usize, end: usize) -> Option<(usize, usize)> {
        (start.saturating_sub(1)..end.min(self.lines.len())).find_map(|i| self.quote_at(i, quote))
    }

    fn unique_quote(&self, quote: &[String]) -> Option<(usize, usize)> {
        let mut hits = (0..self.lines.len()).filter_map(|i| self.quote_at(i, quote));
        let hit = hits.next()?;
        hits.next().is_none().then_some(hit)
    }

    fn symbol_span(&self, path: &str, symbol: &str) -> Option<(usize, usize)> {
        let python = matches!(extension(path).as_str(), ".py" | ".pyi");
        let leaf = symbol.rsplit(['.', ':']).next()?;
        if leaf.is_empty() || leaf.len() > 512 {
            return None;
        }
        let mut candidates = self
            .units
            .iter()
            .filter(|unit| unit.name() == leaf)
            .peekable();
        if let Some(first) = candidates.peek() {
            // A regex outline can run all the way up to the next definition.
            if !self.exact_spans {
                return Some((first.start, first.start));
            }
            let dotted = symbol.replace("::", ".");
            let stem = Path::new(path).file_stem().and_then(|s| s.to_str());
            let module_prefix = dotted.rsplit('.').nth(1) == stem;
            let unit = candidates
                .filter(|u| {
                    qualified_name(&dotted, &u.qualname) || (module_prefix && u.qualname == leaf)
                })
                .min_by_key(|u| u.qualname != dotted)?;
            return Some((unit.start, unit.end));
        }
        let escaped = regex::escape(leaf);
        let definition = if python {
            if symbol.contains('.') {
                return None;
            }
            format!(
                r"^\s*(?:class\s+{escaped}\b|{escaped}\b\s*(?::[^=]+)?=[^=]|(?:from\s+[\w.]+\s+)?import\s+.*\b{escaped}\b)"
            )
        } else {
            format!(
                r"\b(?:def|class|function|func|fn|const|let|var|type|interface|struct|enum)\s+{escaped}\b"
            )
        };
        let definition = Regex::new(&definition).ok()?;
        if let Some(index) = self.lines.iter().position(|s| definition.is_match(s)) {
            return Some((index + 1, index + 1));
        }
        if python {
            return None;
        }
        let word = Regex::new(&format!(r"\b{escaped}\b")).ok()?;
        self.lines
            .iter()
            .position(|line| {
                let line = line.trim_start();
                !["#", "//", "/*", "*"].iter().any(|p| line.starts_with(p)) && word.is_match(line)
            })
            .map(|i| (i + 1, i + 1))
    }

    pub fn verify(&self, citation: &mut VerifiedCitation, window: usize) {
        let n = self.lines.len();
        let mut start = citation.start_line.max(1);
        let mut end = if citation.end_line == 0 {
            start
        } else {
            citation.end_line
        };
        if end < start {
            std::mem::swap(&mut start, &mut end);
        }
        let quoted = quote_lines(&citation.quote);
        let length = quoted.join(" ").chars().count();
        let symbol = citation.symbol.trim().trim_matches('`');
        let symbol = symbol.strip_suffix("()").unwrap_or(symbol);
        let span = (!symbol.is_empty())
            .then(|| self.symbol_span(&citation.file, symbol))
            .flatten();
        if !symbol.is_empty() && span.is_none() {
            citation.reason = format!("symbol {symbol:?} not found in file");
            return;
        }
        if length >= 4 {
            if let Some((_, last)) = self.find_quote(&quoted, start, end) {
                citation.status = CitationStatus::Exact;
                end = end.max(last).min(n);
            } else {
                let nearby = self.find_quote(
                    &quoted,
                    start.saturating_sub(window),
                    end.saturating_add(window),
                );
                let hit =
                    nearby.or_else(|| (length >= 12).then(|| self.unique_quote(&quoted)).flatten());
                let Some((lo, hi)) = hit else {
                    citation.reason = "quote not found on disk".into();
                    return;
                };
                citation.status = CitationStatus::Shifted;
                end = hi.max(n.min(lo + (end - start).min(60)));
                start = lo;
            }
            citation.evidence = "quote".into();
        } else if let Some((lo, hi)) = span {
            if start <= hi && lo <= end {
                citation.status = CitationStatus::Exact;
                // Keep the cited lines as the anchor when the enclosing body
                // is too large to hydrate in full.
                if self.exact_spans {
                    start = start.max(lo);
                    end = end.min(hi);
                } else {
                    end = end.min(n);
                }
            } else {
                citation.status = CitationStatus::Shifted;
                start = lo;
                end = hi.min(lo + 60).min(n);
            }
            citation.evidence = "symbol".into();
        } else if start <= n {
            citation.status = CitationStatus::Shifted;
            end = end.min(n);
            citation.evidence = "range_only".into();
            citation.reason = "line range in bounds; no quote or symbol provided".into();
        } else {
            citation.reason = "line range outside file and no quote/symbol to re-anchor".into();
            return;
        }
        citation.start_line = start;
        citation.end_line = end;
    }

    pub fn bounds(
        &self,
        v: &VerifiedCitation,
        context: usize,
        limit: usize,
    ) -> Option<(usize, usize)> {
        let n = self.lines.len();
        if limit == 0 || v.start_line == 0 || v.start_line > n || v.end_line < v.start_line {
            return None;
        }
        let end = v.end_line.min(n);
        let mut lo = v.start_line.saturating_sub(context).max(1);
        let mut hi = end.saturating_add(context).min(n);
        if self.exact_spans
            && let Some(unit) = self
                .units
                .iter()
                .filter(|u| u.kind != "type" && u.first <= v.start_line && end <= u.end)
                .min_by_key(|u| u.end - u.first)
        {
            lo = unit.first;
            hi = unit.end;
        }
        if hi - lo + 1 > limit {
            let padding = limit.saturating_sub(end - v.start_line + 1) / 2;
            lo = v
                .start_line
                .saturating_sub(padding)
                .max(lo)
                .min(hi - limit + 1);
            hi = lo + limit - 1;
        }
        Some((lo, hi))
    }

    pub fn snippet(&self, lo: usize, hi: usize) -> String {
        let width = hi.to_string().len();
        (lo..=hi)
            .map(|i| format!("{i:>width$}| {}", self.lines[i - 1]))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
