use super::DaemonError;
use super::DaemonLogEvent;
use super::DaemonReply;
use facet::Facet;

/// Frame sent from the daemon back to the invoking local client.
#[derive(Debug, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonServerFrame {
    Log(DaemonLogEvent),
    Ok(Box<DaemonReply>),
    Err(DaemonError),
}
