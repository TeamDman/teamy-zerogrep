use facet::Facet;

/// Structured category for errors returned by the local `teamy-zerogrep` daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonErrorKind {
    Unauthorized,
    ProtocolMismatch,
    NotLoggedIn,
    LeaseExpired,
    BrokerDenied,
    BrokerUnavailable,
    Cancelled,
    ShuttingDown,
    InvalidRequest,
    OperationFailed,
}
