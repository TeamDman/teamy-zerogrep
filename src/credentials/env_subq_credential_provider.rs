use super::CredentialError;
use super::LeasedApiKey;
use super::SubqApiKey;
use super::SubqCredentialProvider;
use crate::config::CredentialProviderKind;
use std::env::VarError;
use std::env::{self};
use std::fmt;
use std::pin::Pin;
use teamy_cancellation::CancellationScope;

pub struct EnvSubqCredentialProvider {
    reader: Box<dyn Fn() -> Result<String, VarError> + Send + Sync>,
    destination: Option<String>,
}

impl fmt::Debug for EnvSubqCredentialProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("EnvSubqCredentialProvider")
    }
}

impl Default for EnvSubqCredentialProvider {
    fn default() -> Self {
        Self::new(|| env::var("SUBQ_API_KEY"))
    }
}

impl EnvSubqCredentialProvider {
    pub fn new(reader: impl Fn() -> Result<String, VarError> + Send + Sync + 'static) -> Self {
        Self {
            reader: Box::new(reader),
            destination: None,
        }
    }

    pub(crate) fn with_destination(mut self, destination: &str) -> Self {
        self.destination = Some(destination.to_owned());
        self
    }
}

impl SubqCredentialProvider for EnvSubqCredentialProvider {
    fn acquire<'a>(
        &'a self,
        cancellation: &'a CancellationScope,
    ) -> Pin<Box<dyn Future<Output = Result<LeasedApiKey, CredentialError>> + Send + 'a>> {
        Box::pin(async move {
            if cancellation.is_cancelled() {
                return Err(CredentialError::Cancelled);
            }
            let value = (self.reader)().map_err(|e| match e {
                VarError::NotPresent => CredentialError::EnvVarMissing,
                VarError::NotUnicode(_) => CredentialError::InvalidKey,
            })?;
            Ok(LeasedApiKey {
                key: SubqApiKey::new(value)?,
                provider: CredentialProviderKind::Env,
                destination: self.destination.clone(),
                lease_id: None,
                expires_at_unix_ms: None,
                monotonic_deadline: None,
            })
        })
    }
}
