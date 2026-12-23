use super::NON_RETRYABLE_STATUS;
use super::strict_schema::field;
use super::strict_schema::string;
use crate::credentials::CredentialError;
use crate::packer::redact_secrets;
use facet_value::Value;
use std::error::Error;
use std::fmt;
use std::io;
use teamy_cancellation::CancellationError;

pub enum SubqError {
    Config(String),
    Auth(CredentialError),
    Http {
        status: u16,
        body: String,
        attempts: usize,
        retry_after_s: Option<f64>,
    },
    Deadline {
        deadline_s: f64,
        elapsed_s: f64,
        received_headers: bool,
        reasoning_chars: usize,
        content_chars: usize,
        ttft_s: Option<f64>,
    },
    StreamIncomplete,
    Truncated,
    Parse(String),
    Transport(reqwest::Error),
    Cancelled,
    Io(io::Error),
}

impl SubqError {
    pub(super) fn retry_after_s(&self) -> f64 {
        match self {
            Self::Http {
                status: 429 | 503,
                retry_after_s: Some(seconds),
                ..
            } => *seconds,
            _ => 0.0,
        }
    }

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
    /// Only split rejected shards when shrinking the request can address the error.
    #[must_use]
    pub fn is_size_limit_http(&self) -> bool {
        let body = match self {
            Self::Http { status: 413, .. } => return true,
            Self::Http {
                status: 400 | 422,
                body,
                ..
            } => body.to_ascii_lowercase(),
            _ => return false,
        };
        // A generic "invalid payload" can indicate a schema error on every shard.
        [
            "too large",
            "payload_too_large",
            "payload size",
            "payload exceeds",
            "payload limit",
            "context length",
            "context_length",
            "maximum context",
            "token limit",
            "too many tokens",
            "too many questions",
            "size limit",
            "length limit",
            "exceeds the maximum",
            "max_tokens",
        ]
        .iter()
        .any(|signal| body.contains(signal))
    }

    #[must_use]
    pub fn is_fatal_snap_http(&self) -> bool {
        self.is_non_retryable() && !self.is_size_limit_http()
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

fn http_preview(body: &str) -> String {
    let json = facet_json::from_str::<Value>(body).ok();
    let message = json.as_ref().and_then(|value| {
        [
            field(value, "error").and_then(|error| field(error, "message")),
            field(value, "detail"),
            field(value, "message"),
        ]
        .into_iter()
        .flatten()
        .filter_map(string)
        .find(|message| !message.trim().is_empty())
    });
    // Redact before shortening so even a credential crossing the cutoff is masked.
    let (clean, _) = redact_secrets(message.unwrap_or(body));
    clean
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|s| !s.is_empty())
        .flat_map(|word| std::iter::once(' ').chain(word.chars()))
        .skip(1)
        .take(240)
        .collect()
}

impl fmt::Debug for SubqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http {
                status,
                body,
                attempts,
                retry_after_s,
            } => f
                .debug_struct("Http")
                .field("status", status)
                .field("attempts", attempts)
                .field("retry_after_s", retry_after_s)
                .field("body_bytes", &body.len())
                .field("preview", &http_preview(body))
                .finish(),
            _ => fmt::Display::fmt(self, f),
        }
    }
}

impl fmt::Display for SubqError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(msg) => write!(f, "Invalid SubQ configuration: {msg}"),
            Self::Auth(err) => err.fmt(f),
            Self::Http {
                status,
                attempts,
                body,
                ..
            } => {
                write!(f, "SubQ HTTP {status} after {attempts} attempt(s)")?;
                let preview = http_preview(body);
                if !preview.is_empty() {
                    write!(f, ": {preview}")?;
                }
                Ok(())
            }
            Self::Deadline {
                deadline_s,
                elapsed_s,
                received_headers,
                reasoning_chars,
                content_chars,
                ttft_s,
            } => {
                if !received_headers {
                    write!(
                        f,
                        "Savant did not return HTTP headers within {deadline_s:.1}s (elapsed {elapsed_s:.1}s)"
                    )
                } else if *reasoning_chars > 0 || *content_chars > 0 {
                    if let Some(ttft) = ttft_s {
                        write!(
                            f,
                            "Savant stream stalled for {deadline_s:.1}s after {elapsed_s:.1}s (ttft {ttft:.1}s, reasoning_chars={reasoning_chars}, content_chars={content_chars})"
                        )
                    } else {
                        write!(
                            f,
                            "Savant stream stalled for {deadline_s:.1}s after {elapsed_s:.1}s (reasoning_chars={reasoning_chars}, content_chars={content_chars})"
                        )
                    }
                } else {
                    write!(
                        f,
                        "Savant opened stream without sending tokens within {deadline_s:.1}s (elapsed {elapsed_s:.1}s)"
                    )
                }
            }
            Self::StreamIncomplete => f.write_str("Savant SSE stream ended before [DONE]"),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn http_error(body: &str) -> SubqError {
        SubqError::Http {
            status: 422,
            body: body.to_owned(),
            attempts: 1,
            retry_after_s: None,
        }
    }

    #[test]
    fn diagnostics_prefer_structured_messages_and_stay_on_one_line() {
        for body in [
            r#"{"error":{"message":"invalid\n model"},"detail":"ignored","request":"private input"}"#,
            r#"{"detail":"invalid model","message":"ignored"}"#,
            r#"{"message":"invalid model"}"#,
            "  invalid\r\n\tmodel  ",
        ] {
            let error = http_error(body);
            assert_eq!(
                error.to_string(),
                "SubQ HTTP 422 after 1 attempt(s): invalid model"
            );
            assert!(!format!("{error:?}").contains("private input"));
        }
        assert_eq!(
            http_error("").to_string(),
            "SubQ HTTP 422 after 1 attempt(s)"
        );
    }

    #[test]
    fn diagnostics_redact_before_bounding_large_unicode_bodies() {
        let key = "sk-subq-abcdefghijklmnop";
        let body = format!(
            "bad {key} {} {key} {}",
            "界".repeat(203),
            "z".repeat(1_000_000)
        );
        let error = http_error(&body);
        let debug = format!("{error:?}");
        assert!(debug.contains(&format!("body_bytes: {}", body.len())));
        for text in [debug, error.to_string()] {
            assert!(text.contains("[REDACTED:subq_api_key]"));
            assert!(!text.contains("sk-subq"));
            assert!(text.chars().count() < 400);
        }
    }
}
