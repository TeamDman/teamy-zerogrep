use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredentialError {
    NotLoggedIn,
    EnvVarMissing,
    ProviderNotAvailable,
    IncompleteBrokerConfig(String),
    BrokerDenied(String),
    BrokerUnavailable(String),
    DestinationMismatch {
        authorized: String,
        requested: String,
    },
    LeaseExpired,
    InvalidKey,
    Cancelled,
}

impl std::error::Error for CredentialError {}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotLoggedIn => {
                f.write_str("Not logged in. Pass --login on this command to run auth login, or call zerogrep_login in the MCP session.")
            }
            Self::EnvVarMissing => f.write_str("Set SUBQ_API_KEY before running auth login."),
            Self::ProviderNotAvailable => {
                f.write_str("teamy-broker credential provider is supported on Windows only.")
            }
            Self::IncompleteBrokerConfig(detail) => {
                write!(f, "Incomplete teamy-broker configuration: {detail}")
            }
            Self::BrokerDenied(detail) if detail.is_empty() => {
                f.write_str("Broker denied access. Check the account and secret reference.")
            }
            Self::BrokerDenied(detail) => write!(f, "Broker denied access: {detail}"),
            Self::BrokerUnavailable(detail) if detail.is_empty() => {
                f.write_str("Broker unavailable. Check the broker service.")
            }
            Self::BrokerUnavailable(detail) => write!(f, "Broker unavailable: {detail}"),
            Self::DestinationMismatch { authorized, requested } => write!(
                f,
                "Acquired credential is bound to {authorized}, refusing request to {requested}. Restart or re-authenticate."
            ),
            Self::LeaseExpired => {
                f.write_str("Credential lease expired. Pass --login to run auth login again, or call zerogrep_login in the MCP session.")
            }
            Self::InvalidKey => f.write_str("Invalid API key. Supply a nonblank UTF-8 key."),
            Self::Cancelled => f.write_str("Credential acquisition cancelled."),
        }
    }
}
