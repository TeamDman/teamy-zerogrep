use super::DaemonAuthPolicy;
use super::DaemonOperation;
use facet::Facet;
use std::fmt;

/// Authenticated request frame header sent by a local client to the daemon.
#[derive(Clone, Facet)]
pub struct DaemonRequestEnvelope {
    pub protocol_version: u32,
    pub auth_nonce: String,
    pub auth_policy: DaemonAuthPolicy,
    pub operation: DaemonOperation,
}

impl fmt::Debug for DaemonRequestEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonRequestEnvelope")
            .field("protocol_version", &self.protocol_version)
            .field("auth_nonce", &"[redacted]")
            .field("auth_policy", &self.auth_policy)
            .field("operation", &self.operation)
            .finish()
    }
}
