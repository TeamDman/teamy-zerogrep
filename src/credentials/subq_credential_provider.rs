use super::CredentialError;
use super::EnvSubqCredentialProvider;
use super::LeasedApiKey;
#[cfg(windows)]
use super::TeamyBrokerCredentialProvider;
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
/// Returns a provider configuration or platform availability error when broker support cannot be initialized.
pub fn provider_from_config(
    config: &AppConfig,
) -> Result<Box<dyn SubqCredentialProvider>, CredentialError> {
    match config.values.credential.provider {
        CredentialProviderKind::Env => Ok(Box::new(
            EnvSubqCredentialProvider::default().with_destination(&config.values.subq_base_url),
        )),
        CredentialProviderKind::TeamyBroker => {
            #[cfg(windows)]
            {
                Ok(Box::new(TeamyBrokerCredentialProvider::from_config(
                    config,
                )?))
            }
            #[cfg(not(windows))]
            {
                Err(CredentialError::ProviderNotAvailable)
            }
        }
    }
}
