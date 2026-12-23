use super::AuthSessionStore;
use super::CredentialError;
use super::LeasedApiKey;
use super::SubqApiKey;
use super::SubqCredentialProvider;
use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use std::fmt;
use std::path::Path;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;
use std::time::Instant;
use teamy_broker_sdk::AcquireRequest;
use teamy_broker_sdk::Backend;
use teamy_broker_sdk::Client;
use teamy_broker_sdk::FailureKind;
use teamy_cancellation::CancellationScope;
use zeroize::Zeroizing;

/// Stable purpose string so `teamy-broker`'s exact-match 15-minute lease cache can be reused
/// across repeated requests without triggering redundant approval prompts.
pub const BROKER_PURPOSE: &str = "Query SubQ API for repository analysis";
pub const BROKER_REQUESTING_APP: &str = "teamy-zerogrep";

pub struct TeamyBrokerCredentialProvider {
    account: String,
    secret_ref: String,
    destination: String,
    broker_executable: Option<PathBuf>,
    endpoint_override: Option<String>,
    readiness_deadline: Option<Duration>,
}

impl fmt::Debug for TeamyBrokerCredentialProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TeamyBrokerCredentialProvider")
            .field("account", &"[redacted]")
            .field("secret_ref", &"[redacted]")
            .field("destination", &self.destination)
            .field("has_broker_executable", &self.broker_executable.is_some())
            .field("endpoint_override", &self.endpoint_override)
            .field("readiness_deadline", &self.readiness_deadline)
            .finish()
    }
}

impl TeamyBrokerCredentialProvider {
    /// Build a Windows `teamy-broker` credential provider from validated configuration.
    ///
    /// # Errors
    /// Returns [`CredentialError::IncompleteBrokerConfig`] if the account or secret
    /// reference is missing or the executable path is relative.
    pub fn from_config(config: &AppConfig) -> Result<Self, CredentialError> {
        let credential = &config.values.credential;
        let account = credential.broker_account.clone().ok_or_else(|| {
            CredentialError::IncompleteBrokerConfig(
                "set --broker-account via `config credential set` before running auth login".into(),
            )
        })?;
        let secret_ref = credential.broker_secret_ref.clone().ok_or_else(|| {
            CredentialError::IncompleteBrokerConfig(
                "set --broker-secret-ref (op://Vault/Item/Field) via `config credential set` before running auth login".into(),
            )
        })?;
        let broker_executable = credential.broker_executable.as_ref().map(PathBuf::from);
        if let Some(path) = &broker_executable {
            Self::validate_executable(path)?;
        }
        Ok(Self {
            account,
            secret_ref,
            destination: config.values.subq_base_url.clone(),
            broker_executable,
            endpoint_override: None,
            readiness_deadline: None,
        })
    }

    fn validate_executable(path: &Path) -> Result<(), CredentialError> {
        if !path.is_absolute() {
            return Err(CredentialError::IncompleteBrokerConfig(
                "--broker-executable must be an absolute path".into(),
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    fn with_test_endpoint(mut self, endpoint: String, readiness: Duration) -> Self {
        // The SDK can still start an explicit executable on a custom endpoint.
        self.broker_executable = None;
        self.endpoint_override = Some(endpoint);
        self.readiness_deadline = Some(readiness);
        self
    }

    fn build_acquire_request(&self) -> AcquireRequest {
        AcquireRequest {
            account: self.account.clone(),
            secret_ref: self.secret_ref.clone(),
            purpose: BROKER_PURPOSE.into(),
            requesting_app: BROKER_REQUESTING_APP.into(),
            destination: self.destination.clone(),
            backend: Backend::Memory,
        }
    }

    fn lease(&self, key: SubqApiKey, expires: u64, lease_id: String) -> LeasedApiKey {
        let now = Instant::now();
        let remaining = expires.saturating_sub(AuthSessionStore::now_unix_ms());
        LeasedApiKey {
            key,
            provider: CredentialProviderKind::TeamyBroker,
            destination: Some(self.destination.clone()),
            expires_at_unix_ms: Some(expires),
            monotonic_deadline: Some(now + Duration::from_millis(remaining)),
            lease_id: Some(lease_id),
        }
    }

    fn map_broker_error(error: &eyre::Report) -> CredentialError {
        if let Some(&kind) = error.downcast_ref::<FailureKind>() {
            return match kind {
                FailureKind::UserDenied | FailureKind::ApprovalTimedOut => {
                    CredentialError::BrokerDenied(kind.message().into())
                }
                FailureKind::RequestCancelled => CredentialError::Cancelled,
                FailureKind::LeaseExpired => CredentialError::LeaseExpired,
                FailureKind::ApprovalUnavailable
                | FailureKind::UpstreamReadFailed
                | FailureKind::CachePublishFailed
                | FailureKind::RequestTimedOut
                | FailureKind::RequestFailed
                | FailureKind::ShutdownBlocked => {
                    CredentialError::BrokerUnavailable(kind.message().into())
                }
            };
        }
        CredentialError::BrokerUnavailable(error.to_string())
    }
}

impl SubqCredentialProvider for TeamyBrokerCredentialProvider {
    fn acquire<'a>(
        &'a self,
        cancellation: &'a CancellationScope,
    ) -> Pin<Box<dyn Future<Output = Result<LeasedApiKey, CredentialError>> + Send + 'a>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(CredentialError::Cancelled);
            }
            let mut client = match (&self.endpoint_override, &self.broker_executable) {
                (Some(endpoint), _) => Client::new(self.broker_executable.clone())
                    .map(|client| client.with_endpoint(endpoint.clone())),
                (None, Some(exe)) => {
                    Self::validate_executable(exe)?;
                    Client::new(Some(exe.clone()))
                }
                (None, None) => Client::autostart(),
            }
            .map_err(|error| Self::map_broker_error(&error))?;
            if let Some(readiness) = self.readiness_deadline {
                client = client.with_deadlines(readiness, Duration::from_secs(5));
            }
            let request = self.build_acquire_request();
            let secret = tokio::select! {
                biased;
                () = cancellation.cancelled() => return Err(CredentialError::Cancelled),
                result = client.acquire(request) => result.map_err(|error| Self::map_broker_error(&error))?,
            };
            let raw_key: Zeroizing<String> = secret
                .expose(|bytes| {
                    std::str::from_utf8(bytes)
                        .map(|text| Zeroizing::new(text.to_owned()))
                        .map_err(|_utf8_error| CredentialError::InvalidKey)
                })
                .map_err(|error| Self::map_broker_error(&error))??;
            let key = SubqApiKey::new(raw_key.as_str())?;
            Ok(self.lease(key, secret.expires_unix_ms(), secret.lease_id))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamy_cancellation::CancellationToken;
    use uuid::Uuid;

    #[test]
    fn from_config_requires_explicit_account_and_secret_ref() {
        let mut config = AppConfig::default();
        config.values.credential.provider = CredentialProviderKind::TeamyBroker;
        assert!(matches!(
            TeamyBrokerCredentialProvider::from_config(&config),
            Err(CredentialError::IncompleteBrokerConfig(msg)) if msg.contains("--broker-account")
        ));

        config.values.credential.broker_account = Some("synthetic-account".into());
        assert!(matches!(
            TeamyBrokerCredentialProvider::from_config(&config),
            Err(CredentialError::IncompleteBrokerConfig(msg)) if msg.contains("--broker-secret-ref")
        ));

        config.values.credential.broker_secret_ref =
            Some("op://SyntheticVault/SubQ/api-key".into());
        let provider =
            TeamyBrokerCredentialProvider::from_config(&config).expect("valid broker config");
        let debug = format!("{provider:?}");
        assert!(!debug.contains("synthetic-account"));
        assert!(!debug.contains("SyntheticVault"));
        assert!(debug.contains("[redacted]"));
    }

    #[test]
    fn request_and_lease_share_the_captured_destination() -> eyre::Result<()> {
        let mut config = AppConfig::default();
        config.values.subq_base_url = "https://original.example/v1".into();
        config.values.credential.provider = CredentialProviderKind::TeamyBroker;
        config.values.credential.broker_account = Some("synthetic-account".into());
        config.values.credential.broker_secret_ref =
            Some("op://SyntheticVault/SubQ/api-key".into());
        let provider = TeamyBrokerCredentialProvider::from_config(&config)?;
        config.values.subq_base_url = "https://changed.example/v1".into();

        let request = provider.build_acquire_request();
        assert_eq!(request.destination, "https://original.example/v1");
        let lease = provider.lease(SubqApiKey::new("synthetic")?, 0, "test-lease".into());
        assert_eq!(lease.destination, Some(request.destination));
        assert!(matches!(
            lease.check_destination(&config.values.subq_base_url),
            Err(CredentialError::DestinationMismatch { .. })
        ));
        assert!(lease.monotonic_deadline.unwrap() <= Instant::now());
        assert_eq!(lease.expires_at_unix_ms, Some(0));
        Ok(())
    }

    #[test]
    fn from_config_requires_an_absolute_executable_override() -> eyre::Result<()> {
        let mut config = AppConfig::default();
        config.values.credential.provider = CredentialProviderKind::TeamyBroker;
        config.values.credential.broker_account = Some("synthetic-account".into());
        config.values.credential.broker_secret_ref =
            Some("op://SyntheticVault/SubQ/api-key".into());
        config.values.credential.broker_executable = Some("teamy-broker.exe".into());
        assert!(matches!(
            TeamyBrokerCredentialProvider::from_config(&config),
            Err(CredentialError::IncompleteBrokerConfig(msg)) if msg.contains("absolute path")
        ));

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("teamy-broker.exe");
        config.values.credential.broker_executable = Some(path.display().to_string());
        let provider = TeamyBrokerCredentialProvider::from_config(&config)?;
        assert_eq!(provider.broker_executable.as_ref(), Some(&path));
        Ok(())
    }

    #[test]
    fn maps_broker_failure_kinds_without_swallowing_reason() {
        let denied = TeamyBrokerCredentialProvider::map_broker_error(&eyre::Report::new(
            FailureKind::UserDenied,
        ));
        assert!(matches!(denied, CredentialError::BrokerDenied(msg) if msg.contains("denied")));

        let cancelled = TeamyBrokerCredentialProvider::map_broker_error(&eyre::Report::new(
            FailureKind::RequestCancelled,
        ));
        assert_eq!(cancelled, CredentialError::Cancelled);

        let expired = TeamyBrokerCredentialProvider::map_broker_error(&eyre::Report::new(
            FailureKind::LeaseExpired,
        ));
        assert_eq!(expired, CredentialError::LeaseExpired);

        let upstream = TeamyBrokerCredentialProvider::map_broker_error(&eyre::Report::new(
            FailureKind::UpstreamReadFailed,
        ));
        assert!(
            matches!(upstream, CredentialError::BrokerUnavailable(msg) if msg.contains("Upstream"))
        );
    }

    #[tokio::test]
    async fn missing_isolated_pipe_reports_broker_unavailable_without_autostart() -> eyre::Result<()>
    {
        let mut config = AppConfig::default();
        config.values.credential.provider = CredentialProviderKind::TeamyBroker;
        config.values.credential.broker_account = Some("synthetic-account".into());
        config.values.credential.broker_secret_ref =
            Some("op://SyntheticVault/SubQ/api-key".into());
        let endpoint = format!(r"\\.\pipe\teamy-zerogrep-test-absent-{}", Uuid::new_v4());
        let provider = TeamyBrokerCredentialProvider::from_config(&config)?
            .with_test_endpoint(endpoint, Duration::from_millis(200));

        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let err = provider.acquire(&scope).await.unwrap_err();
                assert!(
                    matches!(err, CredentialError::BrokerUnavailable(ref msg) if msg.contains("autostart not configured")),
                    "unexpected error: {err:?}"
                );
                Ok(())
            })
            .await
    }
}
