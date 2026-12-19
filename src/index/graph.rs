//! On-demand dependency expansion from a small number of ranked search seeds.
use super::lexical::frequency;
use super::lexical::python_modules;
use super::terms;
use crate::packer::Files;
use crate::packer::extension;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Path;

type Scores<'a> = BTreeMap<&'a str, (f64, Vec<String>)>;

fn award<'a>(scores: &mut Scores<'a>, path: &'a str, amount: f64, reason: String) {
    let (score, reasons) = scores.entry(path).or_default();
    *score += amount;
    if reasons.len() < 2 {
        reasons.push(reason);
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn filename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn join(dir: &str, rel: &str) -> String {
    let mut parts: Vec<_> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for part in rel.split('/') {
        match part {
            "." | "" => (),
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

fn tail(path: &str) -> &str {
    path.rmatch_indices('/')
        .nth(1)
        .map_or(path, |(i, _)| &path[i + 1..])
}

fn head(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(i, _)| &text[..i])
}

fn source_root(path: &str) -> &str {
    path.split_once('/').map_or("", |(root, _)| root)
}

fn module_stem(path: &str) -> &str {
    if matches!(filename(path), "__init__.py" | "mod.rs") {
        filename(parent(path))
    } else {
        Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    }
}

#[derive(Debug)]
pub struct DependencyGraph<'a> {
    files: &'a Files,
    outlines: &'a Files,
    modules: BTreeMap<String, BTreeSet<&'a str>>,
    tails: BTreeMap<&'a str, Vec<&'a str>>,
    go_packages: BTreeMap<&'a str, Vec<&'a str>>,
    types: BTreeMap<&'a str, BTreeSet<&'a str>>,
}

impl<'a> DependencyGraph<'a> {
    #[must_use]
    pub fn new(files: &'a Files, outlines: &'a Files) -> Self {
        let mut graph = Self {
            files,
            outlines,
            modules: BTreeMap::new(),
            tails: BTreeMap::new(),
            go_packages: BTreeMap::new(),
            types: BTreeMap::new(),
        };
        for path in files.keys() {
            for module in python_modules(path) {
                graph.modules.entry(module).or_default().insert(path);
            }
            let stem = path.rsplit_once('.').map_or(path.as_str(), |(p, _)| p);
            if Path::new(path)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("go"))
                && !stem.ends_with("_test")
            {
                let package = tail(parent(path));
                graph.go_packages.entry(package).or_default().push(path);
                if package.contains('/') {
                    graph
                        .go_packages
                        .entry(filename(package))
                        .or_default()
                        .push(path);
                }
            }
            let stem = stem.strip_suffix("/mod").unwrap_or(stem);
            let mut start = stem.len();
            for _ in 0..3 {
                let i = stem[..start].rfind('/').map_or(0, |i| i + 1);
                graph.tails.entry(&stem[i..]).or_default().push(path);
                if i == 0 {
                    break;
                }
                start = i - 1;
            }
            if let Some(outline) = outlines.get(path) {
                for caps in pattern!(r"\b(?:class|interface|struct|trait|enum)\s+([A-Za-z_]\w{2,})")
                    .captures_iter(outline)
                {
                    let (_, [name]) = caps.extract();
                    graph.types.entry(name).or_default().insert(path);
                }
            }
        }
        graph
    }

    fn existing(&self, path: &str) -> Option<&'a str> {
        self.files.get_key_value(path).map(|(p, _)| p.as_str())
    }

    fn tail_hits(&self, name: &str, ext: &str) -> Vec<&'a str> {
        let candidates = self
            .tails
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|path| path.ends_with(ext))
            .take(3)
            .collect::<Vec<_>>();
        if candidates.len() <= 2 {
            candidates
        } else {
            vec![]
        }
    }

    fn python_import(&self, src: &str, spec: &str, out: &mut BTreeSet<&'a str>) {
        if let Some(paths) = self.modules.get(spec) {
            let same_root = |p: &&str| source_root(p) == source_root(src);
            if paths.iter().any(same_root) {
                out.extend(paths.iter().filter(|p| same_root(p)));
            } else {
                out.extend(paths);
            }
        }
    }

    fn python_edges(
        &self,
        path: &str,
        text: &str,
        out: &mut BTreeSet<&'a str>,
        bases: &mut BTreeSet<String>,
    ) {
        let import = pattern!(r"(?m)^[\t ]*(?:from\s+([\w.]+)\s+)?import\s+(\([^)]+\)|[^\n#;]+)");
        for m in import.captures_iter(text) {
            let mut module = String::new();
            if let Some(from) = m.get(1) {
                let name = from.as_str();
                let tail = name.trim_start_matches('.');
                let level = name.len() - tail.len();
                if level > 0 {
                    let mut dir = parent(path);
                    for _ in 1..level {
                        dir = parent(dir);
                    }
                    module = join(dir, &tail.replace('.', "/")).replace('/', ".");
                } else {
                    module.push_str(name);
                }
                self.python_import(path, &module, out);
                if !module.is_empty() {
                    module.push('.');
                }
            }
            for part in m[2].trim_matches(['(', ')']).split(',') {
                if let Some(name) = part.split_whitespace().next() {
                    self.python_import(path, &format!("{module}{name}"), out);
                }
            }
        }
        for m in pattern!(r"\bclass\s+\w+\s*\(([^)]*)\)").captures_iter(text) {
            for base in m[1].split(',') {
                if let Some(name) = base
                    .split('[')
                    .next()
                    .and_then(|b| b.trim().rsplit('.').next())
                {
                    bases.insert(name.into());
                }
            }
        }
    }

    fn rust_edges(&self, path: &str, text: &str, out: &mut BTreeSet<&'a str>) {
        let dir = parent(path);
        let module = if matches!(filename(path), "main.rs" | "lib.rs" | "mod.rs") {
            dir
        } else {
            path.trim_end_matches(".rs")
        };
        let find = |base: &str| {
            self.existing(&format!("{base}.rs"))
                .or_else(|| self.existing(&format!("{base}/mod.rs")))
        };
        for m in pattern!(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z_]\w*)\s*;")
            .captures_iter(text)
        {
            out.extend(find(&join(module, &m[1])).or_else(|| find(&join(dir, &m[1]))));
        }
        let crate_dir = path.rfind("src/").map_or(dir, |i| &path[..i + 3]);
        for m in
            pattern!(r"\buse\s+(crate|super|self)::([A-Za-z0-9_:]+|\{[^}]+\})").captures_iter(text)
        {
            let base = match &m[1] {
                "crate" => crate_dir,
                "super" => parent(module),
                _ => module,
            };
            for item in m[2].trim_matches(['{', '}']).split(',') {
                let spec = item.split_whitespace().next().unwrap_or_default();
                let name = spec.trim_end_matches(':').replace("::", "/");
                let mut candidate = name.as_str();
                while !candidate.is_empty() {
                    if let Some(hit) = find(&join(base, candidate)) {
                        out.insert(hit);
                        break;
                    }
                    let hits = self.tail_hits(tail(candidate), ".rs");
                    if !hits.is_empty() {
                        out.extend(hits);
                        break;
                    }
                    candidate = parent(candidate);
                }
            }
        }
    }

    fn imports(&self, path: &str, text: &str, bases: &mut BTreeSet<String>) -> BTreeSet<&'a str> {
        let mut out = BTreeSet::new();
        let dir = parent(path);
        let ext = extension(path);
        match ext.as_str() {
            ".py" | ".pyi" => self.python_edges(path, text, &mut out, bases),
            ".rs" => self.rust_edges(path, text, &mut out),
            ".js" | ".jsx" | ".ts" | ".tsx" | ".mjs" | ".cjs" | ".mts" | ".cts" => {
                self.js_edges(dir, text, &mut out);
            }
            ".go" => {
                for m in pattern!(r#""([A-Za-z0-9_.\-/]+)""#).captures_iter(head(text, 4000)) {
                    if let Some(hits) = self.go_packages.get(tail(&m[1])).filter(|p| p.len() <= 6) {
                        out.extend(hits);
                    }
                }
            }
            ".c" | ".h" | ".cc" | ".cpp" | ".cxx" | ".hpp" | ".hh" | ".hxx" => {
                for m in
                    pattern!(r#"(?m)^\s*#\s*include\s+"([^"]+)""#).captures_iter(head(text, 8000))
                {
                    let spec = &m[1];
                    out.extend(
                        self.existing(&join(dir, spec))
                            .or_else(|| self.existing(spec))
                            .or_else(|| self.existing(&join(source_root(path), spec))),
                    );
                }
            }
            ".java" => {
                for m in pattern!(r"(?m)^\s*import\s+(static\s+)?([A-Za-z_][\w.]*\*?)\s*;")
                    .captures_iter(head(text, 6000))
                {
                    let name = m[2].replace('.', "/");
                    let owner = if m.get(1).is_some() {
                        parent(&name)
                    } else {
                        &name
                    };
                    out.extend(self.tail_hits(tail(owner), ".java"));
                }
            }
            ".rb" => {
                for m in pattern!(r#"(?m)^\s*require_relative\s+['"]([^'"]+)['"]"#)
                    .captures_iter(head(text, 4000))
                {
                    out.extend(
                        self.existing(&join(dir, &format!("{}.rb", m[1].trim_end_matches(".rb")))),
                    );
                }
            }
            ".php" => {
                for m in pattern!(r"(?m)^\s*use\s+([A-Za-z_][A-Za-z0-9_\\]*)")
                    .captures_iter(head(text, 4000))
                {
                    out.extend(self.tail_hits(filename(&m[1].replace('\\', "/")), ".php"));
                }
            }
            _ => (),
        }
        if matches!(
            ext.as_str(),
            ".js" | ".jsx" | ".ts" | ".tsx" | ".mjs" | ".cjs" | ".mts" | ".cts" | ".java"
        ) {
            for m in pattern!(r"\b(?:extends|implements)\s+([A-Za-z_$][\w$]*)").captures_iter(text)
            {
                bases.insert(m[1].into());
            }
        }
        out
    }

    fn js_edges(&self, dir: &str, text: &str, out: &mut BTreeSet<&'a str>) {
        let js = pattern!(
            r#"(?:\b(?:import|export)\s+(?:[^'";]*?\sfrom\s+)?|\brequire\(\s*)['"](\.[^'"]+)['"]"#
        );
        for m in js.captures_iter(text) {
            let norm = join(dir, &m[1]);
            let stem = [".js", ".mjs", ".cjs"]
                .iter()
                .find_map(|ext| norm.strip_suffix(ext))
                .unwrap_or(&norm);
            let extensions = [
                "",
                ".ts",
                ".tsx",
                ".js",
                ".jsx",
                ".mts",
                ".cts",
                ".mjs",
                ".cjs",
                "/index.ts",
                "/index.tsx",
                "/index.js",
                "/index.jsx",
            ];
            out.extend(
                extensions
                    .iter()
                    .find_map(|ext| self.existing(&format!("{stem}{ext}"))),
            );
        }
    }

    fn reverse_imports(
        &self,
        active: &[&str],
        seeds: &BTreeSet<&str>,
        task: &str,
        scores: &mut Scores<'a>,
    ) {
        let task: BTreeSet<_> = terms(task).into_iter().collect();
        let mut modules = Vec::new();
        let mut dirs = BTreeSet::new();
        for &seed in active.iter().take(6) {
            dirs.insert(parent(seed));
            let stem = module_stem(seed);
            if stem.len() >= 4 {
                modules.push((seed, stem));
            }
        }
        if modules.is_empty() {
            return;
        }
        for (path, outline) in self.outlines {
            if seeds.contains(path.as_str()) || !self.files.contains_key(path) {
                continue;
            }
            let imports = head(outline, 800);
            if !["import", "from", "require", "use ", "mod "]
                .iter()
                .any(|s| imports.contains(s))
            {
                continue;
            }
            let hits: Vec<_> = modules
                .iter()
                .filter(|(_, stem)| {
                    imports.match_indices(stem).any(|(i, _)| {
                        let boundary = |ch: char| !ch.is_ascii_alphanumeric() && ch != '_';
                        imports[..i].chars().next_back().is_none_or(boundary)
                            && imports[i + stem.len()..]
                                .chars()
                                .next()
                                .is_none_or(boundary)
                    })
                })
                .collect();
            let Some((first, _)) = hits.first() else {
                continue;
            };
            let score = if task.is_empty() {
                let package = if dirs.contains(parent(path)) {
                    1.5
                } else {
                    1.0
                };
                let lower = format!("/{path}").to_lowercase();
                let test = ["/test/", "/tests/", "/__tests__/", "_test.", ".spec."]
                    .iter()
                    .any(|s| lower.contains(s));
                1.4 * frequency(hits.len()) * package * if test { 0.6 } else { 1.0 }
            } else {
                let context: BTreeSet<_> = terms(&format!("{path} {}", head(outline, 1000)))
                    .into_iter()
                    .collect();
                let overlap = task.intersection(&context).take(4).count();
                if overlap == 0 {
                    continue;
                }
                1.5 * frequency(hits.len()) * (1.0 + 0.5 * frequency(overlap))
            };
            award(scores, path, score, format!("imports:{}", filename(first)));
        }
    }

    #[must_use]
    pub fn expand(
        &self,
        seeds: &[String],
        task: &str,
        limit: usize,
        top_seeds: usize,
    ) -> Vec<(String, f64, String)> {
        let active: Vec<_> = seeds
            .iter()
            .take(top_seeds)
            .filter_map(|s| self.existing(s))
            .collect();
        if active.is_empty() {
            return vec![];
        }
        let seeds = seeds.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let mut scores = Scores::new();
        let mut counts = BTreeMap::new();
        let mut bases = BTreeSet::new();
        for (rank, &seed) in active.iter().enumerate() {
            let weight = 1.0 / (1.0 + 0.25 * frequency(rank));
            for path in self.imports(seed, &self.files[seed], &mut bases) {
                if seeds.contains(path) {
                    continue;
                }
                *counts.entry(path).or_insert(0) += 1;
                let package = if parent(path) == parent(seed) {
                    1.4
                } else {
                    1.0
                };
                let init = if path.ends_with("/__init__.py") {
                    1.3
                } else {
                    1.0
                };
                award(
                    &mut scores,
                    path,
                    2.2 * weight * package * init,
                    format!("imported_by:{}", filename(seed)),
                );
            }
        }
        for (path, count) in counts {
            if count >= 2 {
                scores.entry(path).or_default().0 += 2.0 * frequency(count);
            }
        }
        for base in bases {
            if let Some(owners) = self
                .types
                .get(base.as_str())
                .filter(|paths| paths.len() <= 3)
            {
                for &owner in owners {
                    if !seeds.contains(owner) {
                        award(&mut scores, owner, 4.0, format!("base_class:{base}"));
                    }
                }
            }
        }
        self.reverse_imports(&active, &seeds, task, &mut scores);
        let mut ranked: Vec<_> = scores
            .into_iter()
            .map(|(path, (score, reasons))| (path, score, reasons))
            .collect();
        ranked.sort_unstable_by(|(p, x, _), (q, y, _)| y.total_cmp(x).then(p.cmp(q)));
        ranked
            .into_iter()
            .take(limit)
            .map(|(path, score, reasons)| {
                (
                    path.into(),
                    (score * 1000.0).round() / 1000.0,
                    reasons.join(","),
                )
            })
            .collect()
    }
}

/// Ranked forward imports, base classes and reverse importers. Seeds are excluded.
#[must_use]
pub fn expand_graph_neighbors(
    seeds: &[String],
    files: &Files,
    outlines: &Files,
    task: &str,
    limit: usize,
    top_seeds: usize,
) -> Vec<(String, f64, String)> {
    if limit == 0 || !seeds.iter().take(top_seeds).any(|s| files.contains_key(s)) {
        return vec![];
    }
    DependencyGraph::new(files, outlines).expand(seeds, task, limit, top_seeds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::outline_file;

    fn graph_fixture(rows: &[(&str, &str)]) -> (Files, Files) {
        let files = rows.iter().map(|&(p, t)| (p.into(), t.into())).collect();
        let outlines = rows
            .iter()
            .map(|&(p, t)| (p.into(), outline_file(p, t).outline))
            .collect();
        (files, outlines)
    }

    #[test]
    fn expands_one_hop_across_roots_and_matches_whole_import_names() {
        let (files, outlines) = graph_fixture(&[
            ("app/src/lib.rs", "mod routing;\nuse crate::client::send;"),
            (
                "app/src/client.rs",
                "use crate::deeper::read;\npub fn send() {}",
            ),
            ("app/src/deeper.rs", "pub fn read() {}"),
            ("app/src/routing/mod.rs", "pub fn route() {}"),
            (
                "dep/pkg/core.py",
                "from .base import Base\nclass Worker(Base): pass",
            ),
            ("dep/pkg/base.py", "class Base: pass"),
            (
                "app/caller.py",
                "from pkg.core import Worker\ndef run_widget(): pass",
            ),
            ("app/other.py", "from pkg.coredump import Worker"),
            (
                "app/ui/page.ts",
                "import {get} from '../service.js';\nexport class Page extends Layout {}",
            ),
            ("app/service.ts", "export const get = () => 0;"),
            ("app/ui/layout.tsx", "export class Layout {}"),
            ("dep/routes.ts", "const page = require('../app/ui/page');"),
        ]);
        let seeds = ["app/src/lib.rs", "dep/pkg/core.py", "app/ui/page.ts"].map(String::from);
        let results = expand_graph_neighbors(&seeds, &files, &outlines, "", 20, 3);
        let found: BTreeMap<_, _> = results
            .iter()
            .map(|(p, _, reason)| (p.as_str(), reason.as_str()))
            .collect();
        assert_eq!(found["app/src/client.rs"], "imported_by:lib.rs");
        assert_eq!(found["app/src/routing/mod.rs"], "imported_by:lib.rs");
        assert_eq!(found["app/caller.py"], "imports:core.py");
        assert_eq!(
            found["dep/pkg/base.py"],
            "imported_by:core.py,base_class:Base"
        );
        assert_eq!(found["app/service.ts"], "imported_by:page.ts");
        assert_eq!(found["app/ui/layout.tsx"], "base_class:Layout");
        assert_eq!(found["dep/routes.ts"], "imports:page.ts");
        assert_eq!(found.len(), 7);
        let hits = expand_graph_neighbors(&seeds, &files, &outlines, "fix run_widget", 10, 2);
        assert!(hits.iter().any(|(p, _, _)| p == "app/caller.py"));
        assert!(!hits.iter().any(|(p, _, _)| p == "dep/routes.ts"));
    }

    #[test]
    fn rewards_shared_imports_but_only_expands_the_active_seeds() {
        let (files, outlines) = graph_fixture(&[
            ("app/left.py", "from . import helpers, single"),
            ("app/right.py", "from . import helpers"),
            ("app/helpers.py", ""),
            ("app/single.py", ""),
            ("app/test.py", "from .left import Run"),
            ("app/unrelated.py", "import leftpad"),
        ]);
        let seeds = ["app/left.py", "app/right.py"].map(String::from);
        let results = expand_graph_neighbors(&seeds, &files, &outlines, "", 1, 2);
        assert_eq!(
            results,
            vec![(
                "app/helpers.py".into(),
                9.544,
                "imported_by:left.py,imported_by:right.py".into()
            )]
        );
        let results = expand_graph_neighbors(&seeds, &files, &outlines, "", 10, 1);
        assert_eq!(
            results
                .iter()
                .map(|(path, _, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["app/helpers.py", "app/single.py", "app/test.py"]
        );
    }

    #[test]
    fn forward_imports_across_other_families() {
        for (source, text, expected) in [
            (
                "app/main.go",
                "import \"example.com/pkg/core\"",
                "dep/pkg/core/base.go",
            ),
            (
                "app/src/main.c",
                "#include \"../inc/file.h\"",
                "app/inc/file.h",
            ),
            (
                "app/Main.java",
                "import com.service.Foo;",
                "dep/com/service/Foo.java",
            ),
            (
                "app/Main.java",
                "import static com.service.Foo.get;",
                "dep/com/service/Foo.java",
            ),
            ("app/main.rb", "require_relative 'util'", "app/util.rb"),
            (
                "app/main.php",
                r"use Package\SomeClass;",
                "dep/SomeClass.php",
            ),
            (
                "app/src/pkg/service.rs",
                "use super::util::call;",
                "app/src/pkg/util.rs",
            ),
            (
                "app/src/pkg/mod.rs",
                "use self::util::call;",
                "app/src/pkg/util.rs",
            ),
            (
                "app/src/main.rs",
                "use crate::{service::request, util::call};",
                "app/src/util.rs",
            ),
            (
                "app/pkg/auth.py",
                "import api.config",
                "dep/src/api/config.py",
            ),
            (
                "app/ui.ts",
                "const x = require('./client');",
                "app/client/index.ts",
            ),
        ] {
            let (files, outlines) = graph_fixture(&[(source, text), (expected, "")]);
            let hits = expand_graph_neighbors(&[source.into()], &files, &outlines, "", 5, 1);
            assert_eq!(
                hits.first().map(|(p, _, _)| p.as_str()),
                Some(expected),
                "{source}"
            );
        }
    }
}
