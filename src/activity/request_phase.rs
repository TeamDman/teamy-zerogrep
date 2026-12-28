use arbitrary::Arbitrary;
use facet::Facet;

/// Lifecycle phase of an instrumented ZeroGrep request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet, Arbitrary)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum RequestPhase {
    PreparingSnapshot,
    SendingRequest,
    WaitingForFirstToken,
    Streaming,
    Completed,
    TimedOut,
    Failed,
    Cancelled,
}

impl RequestPhase {
    /// Returns `true` for terminal states persisted in recent history.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::TimedOut | Self::Failed | Self::Cancelled
        )
    }

    /// Returns `true` for live in-flight states.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !self.is_terminal()
    }

    /// Compact uppercase status badge suitable for CLI tables and GUI pills.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::PreparingSnapshot => "PREPARING",
            Self::SendingRequest => "SENDING",
            Self::WaitingForFirstToken => "WAIT TTFT",
            Self::Streaming => "STREAMING",
            Self::Completed => "OK",
            Self::TimedOut => "TIMED OUT",
            Self::Failed => "FAILED",
            Self::Cancelled => "CANCELLED",
        }
    }

    /// Human-readable phase name matching the domain lifecycle stages.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::PreparingSnapshot => "PreparingSnapshot",
            Self::SendingRequest => "SendingRequest",
            Self::WaitingForFirstToken => "WaitingForFirstToken",
            Self::Streaming => "Streaming",
            Self::Completed => "Completed",
            Self::TimedOut => "TimedOut",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    /// Spaced lowercase phase description suitable for status subtitles.
    #[must_use]
    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::PreparingSnapshot => "preparing snapshot",
            Self::SendingRequest => "sending request",
            Self::WaitingForFirstToken => "waiting for first token",
            Self::Streaming => "streaming",
            Self::Completed => "completed",
            Self::TimedOut => "timed out",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Map a low-level SubQ progress phase string onto a typed [`RequestPhase`].
    #[must_use]
    pub fn from_subq_phase(phase: &str) -> Self {
        match phase {
            "preparing-snapshot" | "scanning" | "hashing" | "waiting-gate" | "waiting-slot"
            | "starting" => Self::PreparingSnapshot,
            "waiting-first-token" | "receiving-response" => Self::WaitingForFirstToken,
            "streaming" | "stream-done" | "completed-http" => Self::Streaming,
            "completed" => Self::Completed,
            "timed-out" => Self::TimedOut,
            "cancelled" => Self::Cancelled,
            // Includes `"posting"`, `"sending-request"`, `"snap-query"`, and any future send states.
            _ => Self::SendingRequest,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_subq_phases_and_classifies_terminal_states() {
        assert!(RequestPhase::PreparingSnapshot.is_active());
        assert!(RequestPhase::SendingRequest.is_active());
        assert!(RequestPhase::WaitingForFirstToken.is_active());
        assert!(RequestPhase::Streaming.is_active());

        assert!(RequestPhase::Completed.is_terminal());
        assert!(RequestPhase::TimedOut.is_terminal());
        assert!(RequestPhase::Failed.is_terminal());
        assert!(RequestPhase::Cancelled.is_terminal());

        assert_eq!(
            RequestPhase::from_subq_phase("preparing-snapshot"),
            RequestPhase::PreparingSnapshot
        );
        assert_eq!(
            RequestPhase::from_subq_phase("posting"),
            RequestPhase::SendingRequest
        );
        assert_eq!(
            RequestPhase::from_subq_phase("waiting-first-token"),
            RequestPhase::WaitingForFirstToken
        );
        assert_eq!(
            RequestPhase::from_subq_phase("streaming"),
            RequestPhase::Streaming
        );
    }
}
