use crate::cli::output::CliOutput;
use crate::credentials::AuthSessionStore;
use crate::operations::AuthStatusRequest;
use crate::operations::auth_status;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Inspect this process without acquiring credentials.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
pub struct AuthStatusArgs;

impl AuthStatusArgs {
    pub(crate) async fn invoke(
        self,
        home: &AppHome,
        store: &AuthSessionStore,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = AuthStatusRequest;

        Ok(CliOutput::facet(
            auth_status(request, home, store, cancellation).await?,
        ))
    }
}
