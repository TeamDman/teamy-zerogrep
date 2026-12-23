use super::CredentialError;
use super::SubqApiKey;
use crate::config::CredentialProviderKind;
use reqwest::Url;
use std::time::Instant;

#[derive(Debug)]
pub struct LeasedApiKey {
    pub key: SubqApiKey,
    pub provider: CredentialProviderKind,
    pub destination: Option<String>,
    pub expires_at_unix_ms: Option<u64>,
    pub monotonic_deadline: Option<Instant>,
    pub lease_id: Option<String>,
}

impl LeasedApiKey {
    #[must_use]
    pub fn is_expired(&self, now_unix_ms: u64) -> bool {
        self.expires_at_unix_ms
            .is_some_and(|deadline| now_unix_ms >= deadline)
            || self
                .monotonic_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    pub(super) fn check_destination(&self, requested: &str) -> Result<(), CredentialError> {
        if let Some(authorized) = &self.destination
            && !Self::matches_destination(authorized, requested)
        {
            return Err(CredentialError::DestinationMismatch {
                authorized: authorized.clone(),
                requested: requested.to_owned(),
            });
        }
        Ok(())
    }

    fn matches_destination(authorized: &str, requested: &str) -> bool {
        let (Ok(base), Ok(url)) = (Url::parse(authorized), Url::parse(requested)) else {
            return false;
        };
        // URL parsing normalizes dot segments. Match a whole path component at the boundary.
        let prefix = base.path().trim_end_matches('/');
        base.scheme() == url.scheme()
            && base.host().is_some()
            && base.host() == url.host()
            && base.port_or_known_default() == url.port_or_known_default()
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .path()
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    }
}
