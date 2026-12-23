use super::Citation;
use super::CitationStatus;
use super::GroundingResult;
use super::VerifiedCitation;
use super::grounding_file::GroundingFile;
use super::related_tests;
use crate::domain::NamedRoot;
use crate::domain::RootDir;
use crate::domain::RootSet;
use crate::domain::canonical_within;
use crate::packer::globs;
use crate::packer::skip_reason;
use globset::GlobSet;
use ignore::gitignore::GitignoreBuilder;
use regex::Regex;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;
use teamy_cancellation::CancellationScope;

/// A verifier shares its hydration budget across the findings of one answer.
#[derive(Debug)]
pub struct GroundingVerifier {
    roots: RootSet,
    excludes: BTreeMap<RootDir, GlobSet>,
    allowed_files: Option<BTreeSet<String>>,
    pub shift_window: usize,
    pub context_lines: usize,
    pub max_snippet_tokens: usize,
    pub max_snippet_lines: usize,
    seen_spans: BTreeSet<(String, usize, usize)>,
    used_chars: usize,
}

// Match each component from the repository down. A negation inside an
// ignored directory cannot make its children visible to the scanner.
fn ignored(base: &Path, path: &Path) -> eyre::Result<bool> {
    let mut dirs = Vec::new();
    for dir in path.ancestors().skip(1) {
        dirs.push(dir);
        // A nested checkout may itself be excluded by the selected root.
        if base.starts_with(dir) && dir.join(".git").try_exists()? {
            break;
        }
    }
    let mut matchers = Vec::new();
    while let Some(dir) = dirs.pop() {
        let file = dir.join(".gitignore");
        if file.try_exists()? {
            let mut builder = GitignoreBuilder::new(dir);
            if let Some(error) = builder.add(file) {
                return Err(error.into());
            }
            matchers.push(builder.build()?);
        }
        let child = dirs.last().copied().unwrap_or(path);
        for matcher in matchers.iter().rev() {
            let matched = matcher.matched(child.strip_prefix(matcher.path())?, child != path);
            if matched.is_ignore() {
                return Ok(true);
            }
            if matched.is_whitelist() {
                break;
            }
        }
    }
    Ok(false)
}

fn eligible(base: &Path, rel: &str, exclude: &GlobSet) -> bool {
    if skip_reason(rel).is_some() || exclude.is_match(rel) {
        return false;
    }
    match ignored(base, &base.join(rel)) {
        Ok(ignored) => !ignored,
        Err(error) => {
            tracing::warn!(%error, rel, "cannot verify ignore rules, rejecting file");
            false
        }
    }
}

pub(super) fn within(root: &NamedRoot, rel: &str, exclude: &GlobSet) -> Option<PathBuf> {
    let path = Path::new(rel);
    let base = root.path.as_path();
    if !base.is_absolute()
        || rel.contains(':')
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let candidate = canonical_within(base, &base.join(path))?;
    let resolved = candidate
        .strip_prefix(fs::canonicalize(base).ok()?)
        .ok()?
        .to_str()?
        .replace('\\', "/");
    (candidate.is_file()
        && eligible(base, rel, exclude)
        && (rel == resolved || eligible(base, &resolved, exclude)))
    .then_some(candidate)
}

impl GroundingVerifier {
    #[must_use]
    pub fn new(roots: RootSet) -> Self {
        let mut excludes = BTreeMap::new();
        for root in roots.as_slice() {
            match globs(&root.exclude_globs) {
                Ok(set) => {
                    excludes.insert(root.path.clone(), set);
                }
                Err(error) => {
                    tracing::warn!(%error, root = %root.path.as_path().display(), "invalid exclusions, rejecting files from root");
                }
            }
        }
        Self {
            roots,
            excludes,
            allowed_files: None,
            shift_window: 25,
            context_lines: 20,
            max_snippet_tokens: 6_000,
            max_snippet_lines: 120,
            seen_spans: BTreeSet::new(),
            used_chars: 0,
        }
    }

    #[must_use]
    pub fn with_allowed_files(mut self, files: BTreeSet<String>) -> Self {
        self.allowed_files = Some(files);
        self
    }

    // Select the literal file first. A rejected symlink must never be reinterpreted
    // as a different file by removing a Git prefix or choosing a later root.
    fn literal<'a>(&'a self, rel: &'a str) -> Option<(&'a NamedRoot, &'a str)> {
        let roots = self.roots.as_slice();
        let prefixed = roots.iter().filter_map(|root| {
            rel.strip_prefix(&root.snapshot_prefix)
                .map(|rest| (root, rest))
        });
        let unprefixed = roots
            .iter()
            .filter(|root| !root.snapshot_prefix.is_empty())
            .map(|root| (root, rel));
        prefixed.chain(unprefixed).find(|(root, rest)| {
            let base = root.path.as_path();
            base.is_absolute()
                && !rest.starts_with('/')
                && !rest.contains(':')
                && !rest.split('/').any(|s| s == "..")
                && base
                    .join(rest)
                    .symlink_metadata()
                    .is_ok_and(|meta| !meta.is_dir())
        })
    }

    /// Resolve a snapshot name to a contained disk path and its canonical snapshot label.
    #[must_use]
    pub fn resolve(&self, path: &str) -> Option<(PathBuf, String)> {
        static LINES: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r":\d+(-\d+)?$").expect("line suffix regex"));
        let path = path
            .trim()
            .trim_matches(['`', '\'', '"'])
            .replace('\\', "/");
        let rel = LINES.replace(&path, "");
        let rel = rel.trim_start_matches("./");
        let (root, rest) = self.literal(rel).or_else(|| {
            let stripped = rel.strip_prefix("a/").or_else(|| rel.strip_prefix("b/"))?;
            self.literal(stripped)
        })?;
        let path = within(root, rest, self.excludes.get(&root.path)?)?;
        Some((path, format!("{}{rest}", root.snapshot_prefix)))
    }

    #[must_use]
    pub fn verify(&self, citation: &Citation) -> VerifiedCitation {
        self.check(citation, &mut BTreeMap::new()).0
    }

    fn check<'a>(
        &self,
        citation: &Citation,
        files: &'a mut BTreeMap<PathBuf, Option<GroundingFile>>,
    ) -> (VerifiedCitation, Option<&'a GroundingFile>) {
        let mut v = VerifiedCitation::from(citation);
        let Some((path, canonical)) = self.resolve(&citation.file) else {
            v.reason = "file not found in working tree".into();
            return (v, None);
        };
        v.file.clone_from(&canonical);
        v.resolved_path = canonical;
        let file = files
            .entry(path)
            .or_insert_with_key(|p| GroundingFile::read(p, &v.file));
        if let Some(file) = file {
            file.verify(&mut v, self.shift_window);
            if v.evidence == "range_only"
                && self
                    .allowed_files
                    .as_ref()
                    .is_some_and(|allowed| !allowed.contains(&v.file))
            {
                v.status = CitationStatus::Ungrounded;
                v.reason = "range-only citation targets file outside packed context".into();
            }
        } else {
            v.reason = "file unreadable or binary".into();
        }
        (v, file.as_ref())
    }

    #[must_use]
    pub fn snippet(&self, v: &VerifiedCitation) -> Option<String> {
        if v.status == CitationStatus::Ungrounded {
            return None;
        }
        let (path, canonical) = self.resolve(&v.file)?;
        let file = GroundingFile::read(&path, &canonical)?;
        let (lo, hi) = file.bounds(v, self.context_lines, self.max_snippet_lines)?;
        Some(file.snippet(lo, hi))
    }

    fn hydrate(&mut self, file: &GroundingFile, v: &mut VerifiedCitation) {
        let Some((lo, hi)) = file.bounds(v, self.context_lines, self.max_snippet_lines) else {
            return;
        };
        let key = (v.file.clone(), lo, hi);
        let budget = self.max_snippet_tokens.saturating_mul(7) / 2;
        if self.used_chars >= budget || self.seen_spans.contains(&key) {
            return;
        }
        let snippet = file.snippet(lo, hi);
        let used = self.used_chars + snippet.chars().count();
        if used <= budget {
            self.seen_spans.insert(key);
            self.used_chars = used;
            v.snippet = Some(snippet);
        }
    }

    #[must_use]
    pub fn verify_all(&mut self, citations: &[Citation], hydrate: bool) -> GroundingResult {
        let mut result = GroundingResult::default();
        let mut files = BTreeMap::new();
        for citation in citations {
            result.stats.total_raw += 1;
            let (mut v, file) = self.check(citation, &mut files);
            if hydrate
                && v.status != CitationStatus::Ungrounded
                && let Some(file) = file
            {
                self.hydrate(file, &mut v);
            }
            match v.status {
                CitationStatus::Exact => result.stats.exact += 1,
                CitationStatus::Shifted => result.stats.shifted += 1,
                CitationStatus::Ungrounded => {
                    result.stats.stripped += 1;
                    result.stripped.push(v);
                    continue;
                }
            }
            result.verified.push(v);
        }
        result.stats.finalize();
        result
    }

    #[must_use]
    pub fn verify_commit(&self, reference: &str) -> Option<String> {
        let reference = reference.trim();
        if !(6..=40).contains(&reference.len())
            || !reference.bytes().all(|ch| ch.is_ascii_hexdigit())
        {
            return None;
        }
        self.roots.as_slice().iter().find_map(|root| {
            let base = root.path.as_path();
            if !base.is_absolute() || !base.join(".git").exists() {
                return None;
            }
            let output = Command::new("git")
                .current_dir(base)
                .args([
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{reference}^{{commit}}"),
                ])
                .output()
                .ok()?;
            let hash = String::from_utf8(output.stdout).ok()?;
            let hash = hash.trim();
            (output.status.success()
                && hash.len() == 40
                && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_owned())
        })
    }

    /// # Errors
    /// Reports cancellation and invalid root exclusions.
    pub fn related_tests(
        &self,
        symbols: &[String],
        edited_files: &[String],
        limit: usize,
        c: &CancellationScope,
    ) -> eyre::Result<Vec<String>> {
        related_tests::rank(&self.roots, symbols, edited_files, limit, c)
    }
}
