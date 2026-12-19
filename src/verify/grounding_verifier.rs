use super::Citation;
use super::CitationStatus;
use super::GroundingResult;
use super::VerifiedCitation;
use super::grounding_file::GroundingFile;
use super::related_tests;
use crate::domain::NamedRoot;
use crate::domain::RootSet;
use crate::packer::skip_reason;
use regex::Regex;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

/// A verifier shares its hydration budget across the findings of one answer.
#[derive(Debug)]
pub struct GroundingVerifier {
    roots: RootSet,
    pub shift_window: usize,
    pub context_lines: usize,
    pub max_snippet_tokens: usize,
    pub max_snippet_lines: usize,
    seen_spans: BTreeSet<(String, usize, usize)>,
    used_chars: usize,
}

fn secret(path: &Path) -> bool {
    path.file_name()
        .and_then(|p| p.to_str())
        .is_none_or(|name| skip_reason(&name.to_ascii_lowercase()) == Some("secret_filename"))
}

pub(super) fn within(root: &NamedRoot, rel: &str) -> Option<PathBuf> {
    let path = Path::new(rel);
    let base = root.path.as_path();
    if !base.is_absolute()
        || rel.contains(':')
        || secret(path)
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let candidate = dunce::canonicalize(base.join(path)).ok()?;
    (candidate.starts_with(base) && !secret(&candidate) && candidate.is_file()).then_some(candidate)
}

impl GroundingVerifier {
    #[must_use]
    pub fn new(roots: RootSet) -> Self {
        Self {
            roots,
            shift_window: 25,
            context_lines: 20,
            max_snippet_tokens: 6_000,
            max_snippet_lines: 120,
            seen_spans: BTreeSet::new(),
            used_chars: 0,
        }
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
        let path = within(root, rest)?;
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
        } else {
            v.reason = "file unreadable or binary".into();
        }
        (v, file.as_ref())
    }

    #[must_use]
    pub fn snippet(&self, v: &VerifiedCitation) -> Option<String> {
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

    #[must_use]
    pub fn related_tests(
        &self,
        symbols: &[String],
        edited_files: &[String],
        limit: usize,
    ) -> Vec<String> {
        related_tests::rank(&self.roots, symbols, edited_files, limit)
    }
}
