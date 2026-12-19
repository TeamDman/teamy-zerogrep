use super::CredentialCacheMode;
use super::CredentialProviderKind;
use facet::Facet;

#[derive(Debug, Default, Clone, Facet, PartialEq, Eq)]
#[facet(deny_unknown_fields)]
pub struct CredentialConfig {
    pub provider: CredentialProviderKind,
    pub cache_mode: CredentialCacheMode,
    pub broker_account: Option<String>,
    pub broker_secret_ref: Option<String>,
    #[facet(default)]
    pub broker_executable: Option<String>,
}
