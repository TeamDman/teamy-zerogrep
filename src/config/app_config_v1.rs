use super::CredentialConfig;
use crate::domain::TokenBudget;
use facet::Facet;

#[derive(Debug, Clone, Facet, PartialEq, Eq)]
#[facet(deny_unknown_fields)]
pub struct AppConfigV1 {
    pub schema_version: u32,
    pub subq_base_url: String,
    pub savant_model: String,
    pub snap_model: String,
    pub max_context_tokens: u32,
    pub request_timeout_secs: u64,
    pub max_input_tpm: u64,
    pub credential: CredentialConfig,
}

impl Default for AppConfigV1 {
    fn default() -> Self {
        Self {
            schema_version: 1,
            subq_base_url: "https://api.subq.ai/v1".into(),
            savant_model: "subq-savant-1.4".into(),
            snap_model: "subq-snap-1.3".into(),
            max_context_tokens: TokenBudget::default().get(),
            request_timeout_secs: 900,
            max_input_tpm: 4_200_000,
            credential: CredentialConfig::default(),
        }
    }
}
