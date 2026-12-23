use super::CredentialError;
use super::LeasedApiKey;
use super::SubqApiKey;
use super::SubqCredentialProvider;
use crate::config::CredentialProviderKind;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::sync::Notify;

#[derive(Debug, Default)]
pub(super) struct FakeProvider {
    pub calls: AtomicUsize,
    pub denied: bool,
    pub destination: Option<String>,
    pub monotonic_deadline: Option<Instant>,
    pub started: Option<Arc<Notify>>,
    pub release: Option<Arc<Notify>>,
}

impl SubqCredentialProvider for FakeProvider {
    fn acquire<'a>(
        &'a self,
        _cancellation: &'a CancellationScope,
    ) -> Pin<Box<dyn Future<Output = Result<LeasedApiKey, CredentialError>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if let Some(started) = &self.started {
                started.notify_one();
            }
            if let Some(release) = &self.release {
                release.notified().await;
            }
            if self.denied {
                return Err(CredentialError::BrokerDenied(
                    "user rejected test approval".into(),
                ));
            }
            Ok(LeasedApiKey {
                key: SubqApiKey::new("secret-value")?,
                provider: CredentialProviderKind::TeamyBroker,
                destination: self.destination.clone(),
                expires_at_unix_ms: Some(u64::MAX),
                monotonic_deadline: self.monotonic_deadline,
                lease_id: None,
            })
        })
    }
}
