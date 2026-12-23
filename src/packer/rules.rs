pub const ALWAYS_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".venv",
    "venv",
    "dist",
    "build",
    "target",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".idea",
    ".vscode",
    ".bench_cache",
    ".zerogrep",
    "site-packages",
    ".eggs",
    ".next",
    ".turbo",
    ".cache",
    "coverage",
    "htmlcov",
];
pub const LOCKFILES: &[&str] = &[
    "package-lock.json",
    "uv.lock",
    "yarn.lock",
    "poetry.lock",
    "Cargo.lock",
    "pnpm-lock.yaml",
    "Pipfile.lock",
    "composer.lock",
    "Gemfile.lock",
    "go.sum",
    "pdm.lock",
    "bun.lockb",
    "npm-shrinkwrap.json",
    "flake.lock",
];
pub const SECRET_NAME_GLOBS: &[&str] = &[
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "id_rsa*",
    "id_dsa*",
    "id_ecdsa*",
    "id_ed25519*",
    "*.tfstate",
    "*.tfstate.*",
    ".npmrc",
    "kubeconfig",
    "*.kubeconfig",
    "*.p12",
    "*.pfx",
    ".pypirc",
    ".netrc",
    "*.keystore",
    "*.jks",
    "*.har",
];
pub const SECRET_NAME_ALLOW: &[&str] =
    &[".env.example", ".env.sample", ".env.template", ".env.dist"];
pub const BINARY_EXTS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".bmp", ".ico", ".webp", ".svgz", ".pdf", ".zip", ".gz",
    ".tgz", ".bz2", ".xz", ".7z", ".rar", ".jar", ".war", ".class", ".so", ".dylib", ".dll",
    ".exe", ".bin", ".o", ".a", ".pyc", ".pyo", ".whl", ".egg", ".woff", ".woff2", ".ttf", ".otf",
    ".eot", ".mp3", ".mp4", ".mov", ".avi", ".wav", ".flac", ".ogg", ".webm", ".sqlite", ".db",
    ".parquet", ".npy", ".npz", ".pkl", ".pt", ".onnx", ".h5", ".psd",
];
pub const DOC_EXTS: &[&str] = &[".md", ".rst", ".txt", ".adoc", ".markdown", ".mdx"];
pub const MANIFEST_NAMES: &[&str] = &[
    "pyproject.toml",
    "setup.py",
    "setup.cfg",
    "package.json",
    "Cargo.toml",
    "go.mod",
    "Makefile",
    "Dockerfile",
    "tox.ini",
    "noxfile.py",
    "mkdocs.yml",
    "mkdocs.yaml",
    "tsconfig.json",
    ".pre-commit-config.yaml",
    "pom.xml",
    "build.gradle",
    "Gemfile",
    "requirements.txt",
    "CMakeLists.txt",
    "justfile",
    "pdm.toml",
    "hatch.toml",
    "MANIFEST.in",
    "codecov.yml",
];
pub const TEST_DIRS: &[&str] = &["tests", "test", "__tests__", "spec", "specs"];
pub const CODE_EXTS: &[&str] = &[
    ".py", ".pyi", ".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs", ".mts", ".cts", ".go", ".rs",
    ".java", ".kt", ".scala", ".rb", ".php", ".c", ".h", ".cc", ".cpp", ".cxx", ".hh", ".hpp",
    ".hxx", ".cs", ".swift", ".m", ".sh", ".sql", ".lua", ".pyx", ".pxd", ".vue", ".svelte",
    ".astro", ".zig", ".ex", ".exs", ".erl", ".hs", ".sol", ".tf", ".tfvars", ".proto", ".graphql",
    ".gql",
];
pub const DATA_EXTS: &[&str] = &[
    ".json", ".jsonl", ".ndjson", ".csv", ".tsv", ".svg", ".geojson",
];
use globset::Glob;
use globset::GlobSet;
use globset::GlobSetBuilder;
use regex::Regex;
use std::path::Path;
use std::sync::LazyLock;

pub const T1: &str = "T1_MANIFEST_DOCS";
pub const T2: &str = "T2_SOURCE";
pub const T3: &str = "T3_TESTS";
pub const T4: &str = "T4_GIT_HISTORY";
pub const T5: &str = "T5_EXTRA_REPOS";
pub(crate) fn globs(patterns: impl IntoIterator<Item = impl AsRef<str>>) -> eyre::Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p.as_ref())?);
    }
    Ok(b.build()?)
}
pub(crate) fn extension(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .map_or_else(String::new, |s| format!(".{}", s.to_ascii_lowercase()))
}
pub(crate) fn skip_reason(path: &str) -> Option<&'static str> {
    static SECRETS: LazyLock<GlobSet> =
        LazyLock::new(|| globs(SECRET_NAME_GLOBS).expect("valid secret globs"));
    let mut parts = path.rsplit('/');
    let name = parts.next()?;
    let lower = name.to_ascii_lowercase();
    if parts.any(|p| ALWAYS_SKIP_DIRS.contains(&p.to_ascii_lowercase().as_str())) {
        Some("skip_dir")
    } else if LOCKFILES.iter().any(|l| l.eq_ignore_ascii_case(name)) {
        Some("lockfile")
    } else if !SECRET_NAME_ALLOW.contains(&lower.as_str()) && SECRETS.is_match(&lower) {
        Some("secret_filename")
    } else if BINARY_EXTS.contains(&extension(path).as_str()) {
        Some("binary_ext")
    } else if [".min.js", ".min.css", ".map"]
        .iter()
        .any(|s| lower.ends_with(s))
    {
        Some("minified")
    } else {
        None
    }
}

#[test]
fn skips_are_case_insensitive_and_http_archives_are_secrets() {
    for file in [".ENV.local", "id_RSA", "a/B.KEY", "trace.har", "trace.HAR"] {
        assert_eq!(skip_reason(file), Some("secret_filename"), "{file}");
    }
    assert_eq!(skip_reason(".ENV.Example"), None);
    assert_eq!(skip_reason(".GIT/config"), Some("skip_dir"));
    assert_eq!(skip_reason("cArGo.LOCK"), Some("lockfile"));
    assert_eq!(skip_reason("app.MIN.JS"), Some("minified"));
    assert_eq!(skip_reason("app.MaP"), Some("minified"));
}

#[must_use]
pub fn classify(path: &str) -> &'static str {
    static TEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(test_.*\.py|.*_test\.py|conftest\.py|.*_test\.go|.*\.(test|spec)\.[cm]?[jt]sx?|.*Test\.java|.*_spec\.rb)$").expect("valid test regex")
    });
    let mut parts = path.rsplit('/');
    let name = parts.next().unwrap_or_default();
    if TEST.is_match(name) || parts.any(|p| TEST_DIRS.contains(&p.to_lowercase().as_str())) {
        return T3;
    }
    let dir = path
        .split_once('/')
        .map_or(String::new(), |(d, _)| d.to_lowercase());
    let ext = extension(path);
    if MANIFEST_NAMES.contains(&name)
        || [
            "requirements",
            "README",
            "CHANGELOG",
            "CONTRIBUTING",
            "ARCHITECTURE",
            "SECURITY",
            "LICENSE",
        ]
        .iter()
        .any(|p| name.starts_with(p))
        || matches!(dir.as_str(), ".github" | ".circleci" | ".gitlab")
        || matches!(name, ".gitlab-ci.yml" | ".travis.yml")
        || DOC_EXTS.contains(&ext.as_str())
        || matches!(dir.as_str(), "doc" | "docs") && !CODE_EXTS.contains(&ext.as_str())
    {
        T1
    } else {
        T2
    }
}
