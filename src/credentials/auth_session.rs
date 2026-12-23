use super::AuthStatusReport;
use super::LeasedApiKey;
use crate::config::CredentialCacheMode;

#[derive(Debug)]
pub(crate) struct AuthSession {
    pub lease: LeasedApiKey,
    pub mode: CredentialCacheMode,
}

impl AuthSession {
    pub fn expired(&self, now: u64) -> bool {
        self.mode == CredentialCacheMode::BrokerLease && self.lease.is_expired(now)
    }

    pub fn report(&self, now: u64) -> AuthStatusReport {
        let lease_valid = !self.lease.is_expired(now);
        let logged_in = self.mode == CredentialCacheMode::ProcessSession || lease_valid;
        AuthStatusReport {
            logged_in,
            provider: self.lease.provider,
            cache_mode: self.mode,
            lease_expires_unix_ms: self.lease.expires_at_unix_ms,
            lease_valid,
            note: if logged_in {
                "Credential held in memory only until logout or process exit."
            } else {
                "Lease expired. Run auth login again."
            }
            .into(),
        }
    }
}
