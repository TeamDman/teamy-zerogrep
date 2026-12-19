use super::CredentialError;
use super::EnvSubqCredentialProvider;
use super::LeasedApiKey;
use crate::config::AppConfig;
use crate::config::CredentialProviderKind;
use std::pin::Pin;
use teamy_cancellation::CancellationScope;
pub trait SubqCredentialProvider: Send + Sync {
    fn acquire<'a>(
        &'a self,
        cancellation: &'a CancellationScope,
    ) -> Pin<Box<dyn Future<Output = Result<LeasedApiKey, CredentialError>> + Send + 'a>>;
}

/// # Errors
/// Returns a provider availability error when broker support is required.
pub fn provider_from_config(
    config: &AppConfig,
) -> Result<Box<dyn SubqCredentialProvider>, CredentialError> {
    match config.values.credential.provider {
        CredentialProviderKind::Env => Ok(Box::new(EnvSubqCredentialProvider::default())),
        CredentialProviderKind::TeamyBroker => Err(CredentialError::ProviderNotAvailable),
    }
}
