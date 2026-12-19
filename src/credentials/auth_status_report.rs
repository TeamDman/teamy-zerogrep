use crate::config::CredentialCacheMode;
use crate::config::CredentialProviderKind;
use facet::Facet;

#[derive(Debug, Clone, Facet, PartialEq, Eq)]
pub struct AuthStatusReport {
    pub logged_in: bool,
    pub provider: CredentialProviderKind,
    pub cache_mode: CredentialCacheMode,
    pub lease_expires_unix_ms: Option<u64>,
    pub lease_valid: bool,
    pub note: String,
}

impl Default for AuthStatusReport {
    fn default() -> Self {
        Self {
            logged_in: false,
            provider: CredentialProviderKind::Env,
            cache_mode: CredentialCacheMode::ProcessSession,
            lease_expires_unix_ms: None,
            lease_valid: false,
            note: "No credential in this process. Run auth login or zerogrep_login.".into(),
        }
    }
}
