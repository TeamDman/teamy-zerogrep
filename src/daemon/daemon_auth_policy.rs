use facet::Facet;

/// Explicit authentication policy sent by a local client to the daemon for one request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Facet)]
#[repr(u8)]
#[facet(rename_all = "snake_case")]
pub enum DaemonAuthPolicy {
    /// Reuse an existing daemon login; never acquire credentials implicitly.
    #[default]
    ExistingOnly,
    /// Reuse an existing daemon login; if logged out (and not explicitly logged out), permit
    /// environment-provider auto-login for parity with direct CLI invocations.
    AllowEnvAutoLogin,
    /// Reuse an existing daemon login; if logged out, acquire credentials via the configured
    /// provider (corresponds to CLI `--login`).
    LoginIfNeeded,
}

impl DaemonAuthPolicy {
    #[must_use]
    pub const fn for_cli(login_flag: bool) -> Self {
        if login_flag {
            Self::LoginIfNeeded
        } else {
            Self::AllowEnvAutoLogin
        }
    }
}
