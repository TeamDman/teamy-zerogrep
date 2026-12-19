#[derive(facet::Facet, Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[facet(transparent)]
pub struct SnapshotSha256(String);

impl SnapshotSha256 {
    /// # Errors
    /// Rejects invalid snapshot sha256 values.
    pub fn new(value: impl AsRef<str>) -> eyre::Result<Self> {
        let s = value.as_ref();
        eyre::ensure!(
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid SnapshotSha256"
        );
        Ok(Self(s.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn of_bytes(bytes: &[u8]) -> Self {
        use sha2::Digest;
        use sha2::Sha256;
        Self(format!("{:x}", Sha256::digest(bytes)))
    }
}

#[test]
fn rejects_uppercase_hex() {
    let _ = SnapshotSha256::new("A".repeat(64)).unwrap_err();
}
