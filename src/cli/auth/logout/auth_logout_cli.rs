use crate::cli::output::CliOutput;
use crate::credentials::AuthSessionStore;
use crate::operations::AuthLogoutRequest;
use crate::operations::auth_logout;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Drop this process's cached credential.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct AuthLogoutArgs {}

impl AuthLogoutArgs {
    pub(crate) async fn invoke(
        self,
        home: &AppHome,
        store: &AuthSessionStore,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = AuthLogoutRequest;

        Ok(CliOutput::facet(
            auth_logout(request, home, store, cancellation).await?,
        ))
    }
}
