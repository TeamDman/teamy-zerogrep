use super::DaemonRequestEnvelope;
use facet::Facet;

/// Frame sent from a local client to the daemon.
#[derive(Debug, Clone, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonClientFrame {
    Request(Box<DaemonRequestEnvelope>),
    Cancel { reason: String },
}
