#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModelId(String);

impl ModelId {
    /// # Errors
    /// Rejects invalid model id values.
    pub fn new(value: impl AsRef<str>) -> eyre::Result<Self> {
        let s = value.as_ref().trim();
        eyre::ensure!(
            !s.is_empty() && !matches!(s, "subq-savant-latest" | "subq-snap-latest"),
            "invalid ModelId"
        );
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[test]
fn rejects_blank_and_floating_models() {
    for s in [" ", "subq-savant-latest", " subq-snap-latest "] {
        let _ = ModelId::new(s).unwrap_err();
    }
}
