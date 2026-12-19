use crate::config::CredentialCacheMode;
use crate::config::CredentialProviderKind;

#[derive(Debug)]
pub struct ConfigCredentialSetRequest {
    pub provider: Option<CredentialProviderKind>,
    pub cache_mode: Option<CredentialCacheMode>,
    pub broker_account: Option<String>,
    pub broker_secret_ref: Option<String>,
    pub broker_executable: Option<String>,
}
