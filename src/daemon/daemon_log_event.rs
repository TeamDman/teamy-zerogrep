use facet::Facet;

/// Structured diagnostic event emitted by the daemon for the invoking client's stderr log sink.
#[derive(Debug, Clone, PartialEq, Eq, Facet)]
pub struct DaemonLogEvent {
    pub level: String,
    pub target: String,
    pub message: String,
    pub timestamp_unix_ms: u64,
}

impl DaemonLogEvent {
    #[must_use]
    pub fn new(level: &str, target: &str, message: impl Into<String>) -> Self {
        Self {
            level: level.to_owned(),
            target: target.to_owned(),
            message: message.into(),
            timestamp_unix_ms: u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0),
        }
    }

    /// Replay this daemon diagnostic through the client's `tracing` subscriber.
    pub fn emit_local(&self) {
        match self.level.as_str() {
            "error" => tracing::error!(
                daemon_target = %self.target,
                daemon_timestamp_unix_ms = self.timestamp_unix_ms,
                "{}",
                self.message
            ),
            "warn" => tracing::warn!(
                daemon_target = %self.target,
                daemon_timestamp_unix_ms = self.timestamp_unix_ms,
                "{}",
                self.message
            ),
            "debug" => tracing::debug!(
                daemon_target = %self.target,
                daemon_timestamp_unix_ms = self.timestamp_unix_ms,
                "{}",
                self.message
            ),
            _ => tracing::info!(
                daemon_target = %self.target,
                daemon_timestamp_unix_ms = self.timestamp_unix_ms,
                "{}",
                self.message
            ),
        }
    }
}
