use crate::config::CredentialProviderKind;
use crate::session::SessionStatus;
use std::collections::BTreeMap;

#[derive(Debug, facet::Facet)]
pub struct DoctorReport {
    pub tools: BTreeMap<String, bool>,
    pub config_valid: bool,
    pub provider: CredentialProviderKind,
    pub provider_ready: bool,
    pub languages: BTreeMap<String, usize>,
    pub tiers: BTreeMap<String, usize>,
    pub estimated_tokens: usize,
    pub session: Option<SessionStatus>,
}
