use arbitrary::Arbitrary;
use facet::Facet;

/// Process surface executing an instrumented ZeroGrep request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Facet, Arbitrary)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum ActivitySource {
    Daemon,
    Mcp,
    Cli,
    Ctmp,
}

impl ActivitySource {
    /// Short lowercase identifier for CLI tables and badges.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Daemon => "daemon",
            Self::Mcp => "mcp",
            Self::Cli => "cli",
            Self::Ctmp => "ctmp",
        }
    }
}
