use super::NON_RETRYABLE_STATUS;
use crate::credentials::CredentialError;
use std::error::Error;
use std::fmt;
use std::io;
use teamy_cancellation::CancellationError;

#[derive(Debug)]
pub enum SubqError {
    Config(String),
    Auth(CredentialError),
    Http {
        status: u16,
        body: String,
        attempts: usize,
    },
    Deadline,
    Truncated,
    Parse(String),
    Transport(reqwest::Error),
    Cancelled,
    Io(io::Error),
}

impl SubqError {
    #[must_use]
    pub fn is_concurrent_input_limit(&self) -> bool {
        matches!(self, Self::Http { status: 429, body, .. }
            if body.to_ascii_lowercase().contains("concurrent input tokens"))
    }
    #[must_use]
    pub fn is_model_busy_limit(&self) -> bool {
        let Self::Http {
            status: 429, body, ..
        } = self
        else {
            return false;
        };
        let body = body.to_ascii_lowercase();
        [
            "model_rejected_request",
            "too many concurrent",
            "concurrency limit",
            "concurrent request",
            "model is busy",
            "model busy",
        ]
        .iter()
        .any(|term| body.contains(term))
    }
    #[must_use]
    pub fn is_non_retryable(&self) -> bool {
        match self {
            Self::Http { status, .. } => NON_RETRYABLE_STATUS.contains(status),
            Self::Transport(err) => err.is_builder(),
            Self::Config(_) | Self::Auth(_) | Self::Cancelled | Self::Io(_) => true,
            _ => false,
        }
    }
}
impl fmt::Display for SubqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "Invalid SubQ configuration: {msg}"),
            Self::Auth(err) => err.fmt(f),
            Self::Http {
                status, attempts, ..
            } => write!(f, "SubQ HTTP {status} after {attempts} attempt(s)"),
            Self::Deadline => f.write_str("Savant did not start answering before the deadline"),
            Self::Truncated => f.write_str("Savant returned empty or truncated output"),
            Self::Parse(msg) => write!(f, "Invalid SubQ response: {msg}"),
            Self::Transport(err) => err.fmt(f),
            Self::Cancelled => f.write_str("SubQ request cancelled"),
            Self::Io(err) => err.fmt(f),
        }
    }
}
impl Error for SubqError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Auth(e) => Some(e),
            Self::Transport(e) => Some(e),
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}
impl From<io::Error> for SubqError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<CredentialError> for SubqError {
    fn from(e: CredentialError) -> Self {
        Self::Auth(e)
    }
}
impl From<reqwest::Error> for SubqError {
    fn from(e: reqwest::Error) -> Self {
        Self::Transport(e.without_url())
    }
}
impl From<CancellationError> for SubqError {
    fn from(_: CancellationError) -> Self {
        Self::Cancelled
    }
}
