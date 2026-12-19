#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct RootAlias(String);

impl RootAlias {
    /// # Errors
    /// Rejects invalid root alias values.
    pub fn new(value: impl AsRef<str>) -> eyre::Result<Self> {
        let s = value.as_ref();
        eyre::ensure!(
            !s.is_empty()
                && !matches!(s, "." | "..")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)),
            "invalid RootAlias: {s:?}"
        );
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn from_dir_name(root: &super::RootDir) -> Self {
        let name = root
            .as_path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let slug: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        Self::new(&slug).unwrap_or_else(|_| Self("root".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_slugs() {
        for s in ["", ".", "..", "bad/alias", "a b"] {
            let _ = RootAlias::new(s).unwrap_err();
        }
    }
}
