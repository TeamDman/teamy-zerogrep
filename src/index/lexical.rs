//! BM25 over source text and explicit path and definition evidence for locate.
use crate::domain::CommandBudget;
use crate::packer::CODE_EXTS;
use crate::packer::Files;
use crate::packer::extension;
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::Duration;
use teamy_cancellation::CancellationScope;

const K1: f64 = 1.2;
const B: f64 = 0.75;
const PATH_WEIGHT: usize = 3;
const MAX_SYMBOL_FILES: usize = 5;

static STOP: LazyLock<BTreeSet<&str>> = LazyLock::new(|| {
    "a an and are as at be been but by can could did do does for from had has have how i if in into
    is it its may me my no not of on or our should so than that the their them then there these they
    this to was we were what when where which who why will with would you your self cls def class return
    import none true false pass else elif try except raise lambda yield assert"
        .split_whitespace()
        .collect()
});

fn words(text: &str) -> impl Iterator<Item = &str> {
    pattern!(r"[A-Za-z_][A-Za-z0-9_]*")
        .find_iter(text)
        .map(|m| m.as_str())
}

// Split at snake case, transitions into or out of numbers and camel-case boundaries.
// In an acronym such as HTTPClient, the last capital starts the next word.
fn parts(word: &str) -> impl Iterator<Item = &str> {
    let bytes = word.as_bytes();
    let boundaries = (1..bytes.len()).filter(move |&i| {
        let prev = bytes[i - 1];
        let curr = bytes[i];
        prev == b'_'
            || curr == b'_'
            || prev.is_ascii_digit() != curr.is_ascii_digit()
            || curr.is_ascii_uppercase()
                && (prev.is_ascii_lowercase()
                    || bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase))
    });
    let mut start = 0;
    boundaries.chain([word.len()]).map(move |end| {
        let part = &word[start..end];
        start = end;
        part
    })
}

fn each_term(text: &str, mut emit: impl FnMut(String)) {
    for word in words(text) {
        let lower = word.to_ascii_lowercase();
        if lower.len() < 2 || STOP.contains(lower.as_str()) {
            continue;
        }
        let split =
            word.contains('_') || word != lower && word.bytes().any(|b| b.is_ascii_lowercase());
        emit(lower);
        if split {
            for part in parts(word).filter(|p| p.len() > 2 && *p != word) {
                let part = part.to_ascii_lowercase();
                if !STOP.contains(part.as_str()) {
                    emit(part);
                }
            }
        }
    }
}

#[must_use]
pub fn terms(text: &str) -> Vec<String> {
    let mut result = Vec::new();
    each_term(text, |t| result.push(t));
    result
}

#[must_use]
pub fn term_counts(path: &str, text: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    each_term(text, |t| *counts.entry(t).or_default() += 1);
    each_term(path, |t| *counts.entry(t).or_default() += PATH_WEIGHT);
    counts
}

#[derive(Debug, Clone)]
pub struct LexicalIndex {
    counts: BTreeMap<String, BTreeMap<String, usize>>,
    lengths: BTreeMap<String, usize>,
    df: BTreeMap<String, usize>,
    avg_len: f64,
}

pub(super) fn frequency(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

impl LexicalIndex {
    /// # Errors
    /// Stops on cancellation during tokenization or frequency aggregation.
    pub fn build(files: &Files, c: &CancellationScope) -> eyre::Result<Self> {
        c.bail_if_cancelled()?;
        let timer = CommandBudget::new("lexical index", Duration::from_secs(5));
        let counts = files
            .par_iter()
            .map(|(path, text)| {
                c.bail_if_cancelled()?;
                Ok((path.clone(), term_counts(path, text)))
            })
            .collect::<eyre::Result<BTreeMap<_, _>>>()?;
        let mut lengths = BTreeMap::new();
        let mut df = BTreeMap::new();
        for (path, counts) in &counts {
            c.bail_if_cancelled()?;
            lengths.insert(path.clone(), counts.values().sum::<usize>());
            for term in counts.keys() {
                *df.entry(term.clone()).or_default() += 1;
            }
        }
        let avg_len =
            lengths.values().map(|&n| frequency(n)).sum::<f64>() / frequency(lengths.len().max(1));
        c.bail_if_cancelled()?;
        timer.finish();
        Ok(Self {
            counts,
            lengths,
            df,
            avg_len,
        })
    }

    /// Rank positive matches in descending BM25 order with stable path tie-breaking.
    #[must_use]
    pub fn rank(&self, query: &str, limit: usize) -> Vec<(String, f64)> {
        let n = self.counts.len();
        let mut weights = BTreeMap::new();
        for term in terms(query) {
            if let Some(&df) = self.df.get(&term) {
                let idf = ((frequency(n - df) + 0.5) / (frequency(df) + 0.5)).ln_1p();
                weights.insert(term, idf);
            }
        }
        if limit == 0 || weights.is_empty() {
            return vec![];
        }
        let mut scores = Vec::new();
        for (path, counts) in &self.counts {
            let norm = K1 * (1.0 - B + B * frequency(self.lengths[path]) / self.avg_len);
            let score: f64 = weights
                .iter()
                .filter_map(|(term, idf)| {
                    let tf = frequency(*counts.get(term)?);
                    Some(idf * tf * (K1 + 1.0) / (tf + norm))
                })
                .sum();
            if score > 0.0 {
                scores.push((path.clone(), score));
            }
        }
        scores.sort_unstable_by(|(a, x), (b, y)| y.total_cmp(x).then(a.cmp(b)));
        scores.truncate(limit);
        scores
    }
}

pub(super) fn python_modules(path: &str) -> Vec<String> {
    let Some(module) = path
        .strip_suffix(".py")
        .or_else(|| path.strip_suffix(".pyi"))
    else {
        return Vec::new();
    };
    let module = module.strip_suffix("/__init__").unwrap_or(module);
    let mut names = vec![module.replace('/', ".")];
    // Accept imports with and without the root alias and src/lib directory.
    for tail in [Some(module), module.split_once('/').map(|(_, rest)| rest)]
        .into_iter()
        .flatten()
    {
        let name = tail
            .strip_prefix("src/")
            .or_else(|| tail.strip_prefix("lib/"))
            .unwrap_or(tail);
        if name != module {
            names.push(name.replace('/', "."));
        }
    }
    names
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// Repository paths, traceback suffixes, Python modules and unambiguous file names.
#[must_use]
pub fn mentioned_files(task: &str, paths: &[String]) -> Vec<String> {
    let task = task.replace('\\', "/");
    let mut by_name = BTreeMap::<_, Vec<_>>::new();
    let mut modules = BTreeMap::<_, BTreeSet<_>>::new();
    for path in paths {
        by_name
            .entry(file_name(path))
            .or_default()
            .push(path.as_str());
        for module in python_modules(path).into_iter().filter(|m| m.contains('.')) {
            modules.entry(module).or_default().insert(path.as_str());
        }
    }
    let mut found = BTreeMap::<&str, usize>::new();
    let mut hit = |path, pos| {
        let first = found.entry(path).or_insert(pos);
        *first = (*first).min(pos);
    };
    for m in pattern!(r"[\w.\-]+(?:/[\w.\-]+)+").find_iter(&task) {
        let raw = m.as_str().trim_end_matches('.');
        let relative = pattern!(r"^(?:\.\.?/)+").replace(raw, "");
        for token in [raw.trim_start_matches(['.', '/']), &relative] {
            for &path in by_name.get(file_name(token)).into_iter().flatten() {
                if token == path
                    || token.ends_with(&format!("/{path}"))
                    || path.ends_with(&format!("/{token}"))
                {
                    hit(path, m.start());
                }
            }
        }
    }
    for m in pattern!(r"[A-Za-z_]\w*(?:\.[A-Za-z_]\w*)+").find_iter(&task) {
        let mut name = m.as_str();
        while let Some((shorter, _)) = name.rsplit_once('.') {
            if let Some(paths) = modules.get(name) {
                for &path in paths {
                    hit(path, m.start());
                }
                break;
            }
            name = shorter;
        }
    }
    let mut resolved = Vec::new();
    for m in pattern!(r"[\w\-]+(?:\.[\w\-]+)*\.[A-Za-z][A-Za-z0-9]{0,7}\b").find_iter(&task) {
        let mut name = m.as_str();
        while let Some((_, tail)) = name.split_once('.') {
            if let Some([path]) = by_name.get(name).map(Vec::as_slice) {
                hit(*path, m.start());
                resolved.push(m.range());
                break;
            }
            name = tail;
        }
    }
    for m in pattern!(r"[\w\-]+\.[A-Za-z]{1,4}\b").find_iter(&task) {
        if !resolved
            .iter()
            .any(|span| span.start <= m.start() && m.end() <= span.end)
            && let Some([path]) = by_name.get(m.as_str()).map(Vec::as_slice)
        {
            hit(*path, m.start());
        }
    }
    let mut hits: Vec<_> = found.into_iter().collect();
    hits.sort_unstable_by_key(|&(path, pos)| (pos, path));
    hits.into_iter().map(|(path, _)| path.into()).collect()
}

#[must_use]
pub fn defined_names(path: &str, outline: &str) -> BTreeSet<String> {
    let suffix = extension(path);
    if !CODE_EXTS.contains(&suffix.as_str()) {
        return BTreeSet::new();
    }
    if matches!(suffix.as_str(), ".py" | ".pyi") {
        return pattern!(r"\b(?:def|class)\s+([A-Za-z_]\w*)")
            .captures_iter(outline)
            .map(|m| m[1].to_owned())
            .collect();
    }
    let keyed = pattern!(
        r"\b(?:class|func|fn|function|struct|enum|interface|type|trait|mod|module|object|protocol|extension|record|namespace|union|fun|def)\s+(?:\([^)]*\)\s*)?([A-Za-z_$][\w$]*)"
    );
    let bound = pattern!(r"\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*(?::[^=]+)?=");
    let called = pattern!(r"([A-Za-z_$~][\w$~]*)\s*(?:<[^<>()]*>)?\s*\(");
    let mut names = BTreeSet::new();
    for line in outline.lines().filter(|line| !line.starts_with("imports:")) {
        let mut matches = keyed
            .captures_iter(line)
            .chain(bound.captures_iter(line))
            .peekable();
        if matches.peek().is_some() {
            names.extend(matches.map(|m| m[1].to_owned()));
        } else if let Some(m) = called.captures(line) {
            names.insert(m[1].to_owned());
        }
    }
    names
}

/// Files defining the most distinctive named symbols come first.
#[must_use]
pub fn defining_files(task: &str, outlines: &BTreeMap<String, String>) -> Vec<String> {
    let wanted: BTreeSet<_> = words(task)
        .filter(|w| {
            w.len() >= 4
                && !STOP.contains(w.to_ascii_lowercase().as_str())
                && (w.trim_matches('_').contains('_') || w.bytes().any(|b| b.is_ascii_uppercase()))
        })
        .collect();
    if wanted.is_empty() {
        return vec![];
    }
    let mut owners = BTreeMap::<_, Vec<_>>::new();
    for (path, outline) in outlines {
        for name in defined_names(path, outline) {
            if wanted.contains(name.as_str()) {
                owners.entry(name).or_default().push(path);
            }
        }
    }
    let mut votes = BTreeMap::new();
    for paths in owners
        .values()
        .filter(|paths| paths.len() <= MAX_SYMBOL_FILES)
    {
        for &path in paths {
            *votes.entry(path).or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<_> = votes.into_iter().collect();
    ranked.sort_unstable_by_key(|&(path, count)| (Reverse(count), path));
    ranked.into_iter().map(|(path, _)| path.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamy_cancellation::CancellationToken;

    #[test]
    fn splits_names_and_ranks_body_hits_deterministically() -> eyre::Result<()> {
        assert_eq!(
            terms("the HTTPClient and open_socket"),
            [
                "httpclient",
                "http",
                "client",
                "open_socket",
                "open",
                "socket"
            ]
        );
        assert_eq!(term_counts("client.rs", "client")["client"], 4);
        let files = Files::from([
            ("a.rs".into(), "fn retry() {}".into()),
            ("b.rs".into(), "fn retry() {}".into()),
            (
                "timeout.rs".into(),
                "fn retry() { panic!(\"backoff exhausted\") }".into(),
            ),
        ]);
        CancellationToken::new().with_scope(|c| -> eyre::Result<()> {
            let index = LexicalIndex::build(&files, &c)?;
            assert_eq!(index.rank("backoff exhausted", 1)[0].0, "timeout.rs");
            assert_eq!(index.rank("retry", 2), index.rank("retry retry", 2));
            assert_eq!(index.rank("retry", 2)[0].0, "a.rs");
            assert_eq!(index.rank("nothing", 4), vec![]);
            Ok(())
        })
    }

    #[test]
    fn finds_paths_tracebacks_modules_and_unique_files_in_order() {
        let paths = [
            "app/src/pkg/client.py",
            "app/src/pkg/utils.py",
            "dep/pkg/client.py",
            "app/user.service.ts",
            "service.ts",
            "app/.github/workflows/ci.yml",
            "dep/ci.yml",
            "a.swift",
        ]
        .map(String::from);
        let task = r"File C:\work\app\src\pkg\client.py then pkg.utils.Class, .github/workflows/ci.yml and user.service.ts and a.swift";
        assert_eq!(
            mentioned_files(task, &paths),
            [
                "app/src/pkg/client.py",
                "app/src/pkg/utils.py",
                "app/.github/workflows/ci.yml",
                "app/user.service.ts",
                "a.swift"
            ]
        );
        assert_eq!(mentioned_files("client.py", &paths), Vec::<String>::new());
    }

    #[test]
    fn identifies_owners_across_languages_and_ignores_common_names() {
        let mut outlines = Files::from([
            (
                "api.go".into(),
                "func (s *Api) SendRequest(w string) {".into(),
            ),
            (
                "api.ts".into(),
                "export const useThing = () => {\n async loadUser(id) {".into(),
            ),
            (
                "cache.py".into(),
                "class Cache:\n    def evict_oldest(self):".into(),
            ),
        ]);
        for n in 0..6 {
            outlines.insert(format!("{n}.rs"), "pub fn init_cache() {".into());
        }
        assert_eq!(
            defining_files(
                "useThing loadUser evict_oldest init_cache SendRequest",
                &outlines
            ),
            ["api.ts", "api.go", "cache.py"]
        );
        assert_eq!(
            defined_names("a.cpp", "void Foo::barBaz(int x) const {"),
            BTreeSet::from(["barBaz".into()])
        );
        assert!(defined_names("guide.md", "## Call open_socket()").is_empty());
    }
}
