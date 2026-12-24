use super::AuthSession;
use super::AuthStatusReport;
use super::CredentialError;
use super::SubqApiKey;
use super::SubqCredentialProvider;
use crate::config::CredentialCacheMode;
use std::sync::Arc;
use std::sync::Weak;
use teamy_cancellation::CancellationScope;
use tokio::sync::Mutex;
use tokio::sync::OnceCell;
use tokio::sync::RwLock;

#[derive(Debug, Default)]
pub struct AuthSessionStore {
    flight: Mutex<Weak<OnceCell<Result<AuthStatusReport, CredentialError>>>>,
    state: RwLock<Option<AuthSession>>,
}

impl AuthSessionStore {
    #[must_use]
    pub fn now_unix_ms() -> u64 {
        u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
    }

    /// Concurrent callers share the first login's provider and policy.
    ///
    /// # Errors
    /// Returns cancellation or the provider's failure without retries.
    pub async fn login(
        &self,
        provider: &dyn SubqCredentialProvider,
        cache_mode: CredentialCacheMode,
        cancellation: &CancellationScope,
    ) -> Result<AuthStatusReport, CredentialError> {
        // Only overlapping calls retain the cell. A later explicit login can refresh the key.
        let flight = {
            let mut slot = self.flight.lock().await;
            slot.upgrade().unwrap_or_else(|| {
                let cell = Arc::new(OnceCell::new());
                *slot = Arc::downgrade(&cell);
                cell
            })
        };
        let acquisition = flight.get_or_init(|| async {
            let lease = provider.acquire(cancellation).await?;
            let session = AuthSession {
                lease,
                mode: cache_mode,
            };
            let slot = self.flight.lock().await;
            if !slot.ptr_eq(&Arc::downgrade(&flight)) || cancellation.is_cancelled() {
                return Err(CredentialError::Cancelled);
            }
            let mut state = self.state.write().await;
            let report = session.report(Self::now_unix_ms());
            if !report.logged_in {
                return Err(CredentialError::LeaseExpired);
            }
            *state = Some(session);
            Ok(report)
        });
        tokio::select! {
            biased;
            () = cancellation.cancelled() => Err(CredentialError::Cancelled),
            result = acquisition => result.clone(),
        }
    }

    /// # Errors
    /// Requires explicit login and rejects an expired broker lease.
    pub async fn require_api_key(&self, now_unix_ms: u64) -> Result<SubqApiKey, CredentialError> {
        self.checked_key(None, now_unix_ms).await
    }

    /// Check the current lease immediately before authorizing a request.
    ///
    /// # Errors
    /// Requires login, an unexpired strict lease and a URL within the authorized base.
    pub async fn require_api_key_for(
        &self,
        destination_url: &str,
        now_unix_ms: u64,
    ) -> Result<SubqApiKey, CredentialError> {
        self.checked_key(Some(destination_url), now_unix_ms).await
    }

    async fn checked_key(
        &self,
        destination_url: Option<&str>,
        now_unix_ms: u64,
    ) -> Result<SubqApiKey, CredentialError> {
        let mut state = self.state.write().await;
        let session = state.as_ref().ok_or(CredentialError::NotLoggedIn)?;
        if session.expired(now_unix_ms) {
            *state = None;
            return Err(CredentialError::LeaseExpired);
        }
        if let Some(requested) = destination_url {
            session.lease.check_destination(requested)?;
        }
        Ok(session.lease.key.clone())
    }

    pub async fn status(&self, now_unix_ms: u64) -> AuthStatusReport {
        self.state
            .read()
            .await
            .as_ref()
            .map_or_else(AuthStatusReport::default, |s| s.report(now_unix_ms))
    }

    /// Non-blocking check for whether an unexpired credential lease is currently held.
    #[must_use]
    pub fn try_logged_in(&self, now_unix_ms: u64) -> Option<bool> {
        let guard = self.state.try_read().ok()?;
        Some(
            guard
                .as_ref()
                .is_some_and(|session| !session.expired(now_unix_ms)),
        )
    }

    pub async fn logout(&self) -> AuthStatusReport {
        let mut slot = self.flight.lock().await;
        *slot = Weak::new();
        *self.state.write().await = None;
        AuthStatusReport::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::EnvSubqCredentialProvider;
    use crate::credentials::FakeProvider;
    use CredentialCacheMode::BrokerLease;
    use CredentialCacheMode::ProcessSession;
    use std::sync::atomic::Ordering;
    use std::time::Instant;
    use teamy_cancellation::CancellationToken;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn bound_key_requires_the_same_origin_and_base_path() -> eyre::Result<()> {
        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let store = AuthSessionStore::default();
                let base = "https://api.subq.ai/v1";
                let fake = FakeProvider {
                    destination: Some(base.into()),
                    ..FakeProvider::default()
                };
                assert_eq!(
                    store.require_api_key_for(base, 0).await.unwrap_err(),
                    CredentialError::NotLoggedIn
                );
                for mode in [ProcessSession, BrokerLease] {
                    store.login(&fake, mode, &scope).await?;
                    for url in [
                        "https://other.example/v1/chat/completions",
                        "https://api.subq.ai:8443/v1/chat/completions",
                        "http://api.subq.ai:443/v1/chat/completions",
                        "https://api.subq.ai/v10/chat/completions",
                        "https://api.subq.ai/v1/../v2/systemone",
                        "https://api.subq.ai/v1/%2e%2e/systemone",
                        "invalid URL",
                    ] {
                        assert_eq!(
                            store.require_api_key_for(url, 0).await.unwrap_err(),
                            CredentialError::DestinationMismatch {
                                authorized: base.into(),
                                requested: url.into(),
                            }
                        );
                    }
                    for url in [
                        base,
                        "https://api.subq.ai/v1/chat/completions",
                        "https://api.subq.ai/v1/systemone",
                        "https://API.SUBQ.AI:443/v1/./systemone",
                    ] {
                        store.require_api_key_for(url, 0).await?;
                    }
                }
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn wall_clock_rollback_cannot_extend_a_strict_lease() -> eyre::Result<()> {
        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let store = AuthSessionStore::default();
                let expired = FakeProvider {
                    monotonic_deadline: Some(Instant::now()),
                    ..FakeProvider::default()
                };
                assert_eq!(
                    store
                        .login(&expired, BrokerLease, &scope)
                        .await
                        .unwrap_err(),
                    CredentialError::LeaseExpired
                );
                for mode in [BrokerLease, ProcessSession] {
                    store.login(&FakeProvider::default(), mode, &scope).await?;
                    // Expire the lease after login, keeping its wall deadline at u64::MAX.
                    let mut state = store.state.write().await;
                    state.as_mut().unwrap().lease.monotonic_deadline = Some(Instant::now());
                    drop(state);
                    let status = store.status(0).await;
                    assert!(!status.lease_valid);
                    assert_eq!(status.logged_in, mode == ProcessSession);
                    let key = store
                        .require_api_key_for("https://api.subq.ai/v1/systemone", 0)
                        .await;
                    if mode == BrokerLease {
                        assert_eq!(key.unwrap_err(), CredentialError::LeaseExpired);
                        assert_eq!(
                            store.require_api_key(0).await.unwrap_err(),
                            CredentialError::NotLoggedIn
                        );
                    } else {
                        key?;
                    }
                }
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn logout_invalidates_in_flight_login() -> eyre::Result<()> {
        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let store = AuthSessionStore::default();
                let started = Arc::new(Notify::new());
                let release = Arc::new(Notify::new());
                let fake = FakeProvider {
                    started: Some(Arc::clone(&started)),
                    release: Some(Arc::clone(&release)),
                    ..FakeProvider::default()
                };
                let (login, logout) =
                    tokio::join!(store.login(&fake, ProcessSession, &scope), async {
                        started.notified().await;
                        let out = store.logout().await;
                        release.notify_one();
                        out
                    });
                assert_eq!(login, Err(CredentialError::Cancelled));
                assert!(!logout.logged_in);
                assert!(!store.status(0).await.logged_in);
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn login_lifecycle() -> eyre::Result<()> {
        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let store = AuthSessionStore::default();
                let started = Arc::new(Notify::new());
                let release = Arc::new(Notify::new());
                let fake = FakeProvider {
                    started: Some(Arc::clone(&started)),
                    release: Some(Arc::clone(&release)),
                    ..FakeProvider::default()
                };
                let err = store.require_api_key(0).await.unwrap_err();
                assert_eq!(err, CredentialError::NotLoggedIn);
                assert!(err.to_string().contains("auth login"));
                let login = || store.login(&fake, BrokerLease, &scope);
                let (a, b, c, ()) = tokio::join!(biased; login(), login(), login(), async {
                    started.notified().await;
                    release.notify_one();
                });
                let report = a?;
                assert_eq!(report, b?);
                assert_eq!(report, c?);
                assert!(!format!("{report:?}").contains("secret-value"));
                assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
                let deadline = report.lease_expires_unix_ms.unwrap();
                store.require_api_key(deadline - 1).await?;
                assert_eq!(
                    store.require_api_key(deadline).await.unwrap_err(),
                    CredentialError::LeaseExpired
                );
                assert_eq!(
                    store.require_api_key(deadline).await.unwrap_err(),
                    CredentialError::NotLoggedIn
                );
                let immediate = FakeProvider::default();
                store.login(&immediate, ProcessSession, &scope).await?;
                assert!(
                    store
                        .require_api_key(deadline)
                        .await?
                        .expose(|s| s == "secret-value")
                );
                assert!(!store.logout().await.logged_in);
                assert_eq!(
                    store.require_api_key(0).await.unwrap_err(),
                    CredentialError::NotLoggedIn
                );
                Ok(())
            })
            .await
    }

    #[tokio::test]
    async fn denial_and_missing_env() -> eyre::Result<()> {
        CancellationToken::new()
            .cancellable_scope(|scope| async move {
                let store = AuthSessionStore::default();
                let started = Arc::new(Notify::new());
                let release = Arc::new(Notify::new());
                let fake = FakeProvider {
                    denied: true,
                    started: Some(Arc::clone(&started)),
                    release: Some(Arc::clone(&release)),
                    ..FakeProvider::default()
                };
                let login = || store.login(&fake, BrokerLease, &scope);
                let (a, b, ()) = tokio::join!(biased; login(), login(), async {
                    started.notified().await;
                    release.notify_one();
                });
                assert!(
                    matches!(a, Err(CredentialError::BrokerDenied(ref msg)) if msg.contains("test approval"))
                );
                assert_eq!(a, b);
                assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
                let env = EnvSubqCredentialProvider::new(|| Err(std::env::VarError::NotPresent));
                assert_eq!(
                    store.login(&env, ProcessSession, &scope).await,
                    Err(CredentialError::EnvVarMissing)
                );
                Ok(())
            })
            .await
    }
}
