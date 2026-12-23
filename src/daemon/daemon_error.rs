use super::DaemonErrorKind;
use crate::credentials::CredentialError;
use crate::subq::SubqError;
use facet::Facet;
use std::error::Error;
use std::fmt;
use teamy_cancellation::CancellationError;

/// Structured error returned across the local daemon IPC boundary.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonError {
    pub kind: DaemonErrorKind,
    pub message: String,
}

impl DaemonError {
    #[must_use]
    pub fn new(kind: DaemonErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Classify a domain/operation error while preserving actionable diagnostics.
    #[must_use]
    pub fn from_report(error: &eyre::Report) -> Self {
        if let Some(cancel) = error.downcast_ref::<CancellationError>() {
            return Self::new(DaemonErrorKind::Cancelled, cancel.to_string());
        }
        if let Some(subq) = error.downcast_ref::<SubqError>() {
            let kind = match subq {
                SubqError::Auth(CredentialError::NotLoggedIn) => DaemonErrorKind::NotLoggedIn,
                SubqError::Auth(CredentialError::LeaseExpired) => DaemonErrorKind::LeaseExpired,
                SubqError::Auth(CredentialError::BrokerDenied(_)) => DaemonErrorKind::BrokerDenied,
                SubqError::Auth(CredentialError::BrokerUnavailable(_)) => {
                    DaemonErrorKind::BrokerUnavailable
                }
                SubqError::Auth(CredentialError::Cancelled) | SubqError::Cancelled => {
                    DaemonErrorKind::Cancelled
                }
                _ => DaemonErrorKind::OperationFailed,
            };
            return Self::new(kind, error.to_string());
        }
        if let Some(cred) = error.downcast_ref::<CredentialError>() {
            let kind = match cred {
                CredentialError::NotLoggedIn => DaemonErrorKind::NotLoggedIn,
                CredentialError::LeaseExpired => DaemonErrorKind::LeaseExpired,
                CredentialError::BrokerDenied(_) => DaemonErrorKind::BrokerDenied,
                CredentialError::BrokerUnavailable(_) => DaemonErrorKind::BrokerUnavailable,
                CredentialError::Cancelled => DaemonErrorKind::Cancelled,
                _ => DaemonErrorKind::OperationFailed,
            };
            return Self::new(kind, error.to_string());
        }
        Self::new(DaemonErrorKind::OperationFailed, format!("{error:#}"))
    }
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for DaemonError {}
