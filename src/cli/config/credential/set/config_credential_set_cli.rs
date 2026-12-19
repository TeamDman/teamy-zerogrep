use crate::cli::output::CliOutput;
use crate::config::CredentialCacheMode;
use crate::config::CredentialProviderKind;
use crate::operations::ConfigCredentialSetRequest;
use crate::operations::config_credential_set;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use figue as args;
use teamy_cancellation::CancellationScope;

/// Update configuration and save atomically.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[facet(rename_all = "kebab-case")]
pub struct ConfigCredentialSetArgs {
    /// Credential source.
    #[facet(args::named)]
    pub provider: Option<CredentialProviderKind>,
    /// Credential lifetime policy.
    #[facet(args::named)]
    pub cache_mode: Option<CredentialCacheMode>,
    /// Broker account identifier.
    #[facet(args::named)]
    pub broker_account: Option<String>,
    /// Broker reference, never the API key (for example `op://Vault/Item/Field`).
    #[facet(args::named)]
    pub broker_secret_ref: Option<String>,
    /// Optional explicit `teamy-broker.exe` path to enable bounded autostart.
    #[facet(args::named)]
    pub broker_executable: Option<String>,
}

impl ConfigCredentialSetArgs {
    pub(crate) fn invoke(
        self,
        home: &AppHome,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = ConfigCredentialSetRequest {
            provider: self.provider,
            cache_mode: self.cache_mode,
            broker_account: self.broker_account,
            broker_secret_ref: self.broker_secret_ref,
            broker_executable: self.broker_executable,
        };
        Ok(CliOutput::facet(config_credential_set(
            request,
            home,
            cancellation,
        )?))
    }
}
