#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PromptCacheKey(String);

impl PromptCacheKey {
    #[must_use]
    pub fn from_prefix_sha(sha: &super::SnapshotSha256) -> Self {
        Self(format!("zg:{}", &sha.as_str()[..24]))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[test]
fn uses_first_24_hex_digits() {
    let sha = super::SnapshotSha256::of_bytes(b"abc");
    assert_eq!(
        PromptCacheKey::from_prefix_sha(&sha).as_str(),
        "zg:ba7816bf8f01cfea414140de"
    );
}
