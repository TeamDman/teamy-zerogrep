#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelativePosixPath(String);

impl RelativePosixPath {
    /// # Errors
    /// Rejects absolute paths, traversal and empty paths.
    pub fn new(input: &str) -> eyre::Result<Self> {
        let normalized = input.replace('\\', "/");
        let path = normalized.trim_start_matches("./");
        let mut parts = Vec::new();
        eyre::ensure!(!path.starts_with('/'), "absolute path");
        for part in path.split('/') {
            if matches!(part, "" | ".") {
                continue;
            }
            eyre::ensure!(
                part != ".." && !matches!(part.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', ..]),
                "invalid relative path component"
            );
            parts.push(part);
        }
        eyre::ensure!(!parts.is_empty(), "empty relative path");
        Ok(Self(parts.join("/")))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[test]
fn normalizes_separators_and_rejects_escape() -> eyre::Result<()> {
    for path in ["", "./", "../x", "a/..", "/x", r"\x", "C:x", "./C:/x"] {
        let _ = RelativePosixPath::new(path).unwrap_err();
    }
    assert_eq!(RelativePosixPath::new(r".\a\b")?.as_str(), "a/b");
    Ok(())
}
