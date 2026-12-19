use super::SubqApiKey;
use crate::config::CredentialProviderKind;

#[derive(Debug)]
pub struct LeasedApiKey {
    pub key: SubqApiKey,
    pub provider: CredentialProviderKind,
    pub expires_at_unix_ms: Option<u64>,
    pub lease_id: Option<String>,
}

impl LeasedApiKey {
    #[must_use]
    pub fn is_expired(&self, now_unix_ms: u64) -> bool {
        self.expires_at_unix_ms
            .is_some_and(|deadline| now_unix_ms >= deadline)
    }
}
