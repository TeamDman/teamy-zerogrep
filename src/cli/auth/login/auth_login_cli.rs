use crate::cli::output::CliOutput;
use crate::credentials::AuthSessionStore;
use crate::operations::AuthLoginRequest;
use crate::operations::auth_login;
use crate::paths::AppHome;
use arbitrary::Arbitrary;
use facet::Facet;
use teamy_cancellation::CancellationScope;

/// Acquire credentials until this process exits.
#[derive(Facet, Arbitrary, Debug, PartialEq)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "CTMP TypeGraph exports braced empty structs as Thing::Record as required by host invocation"
)]
pub struct AuthLoginArgs {}

impl AuthLoginArgs {
    pub(crate) async fn invoke(
        self,
        home: &AppHome,
        store: &AuthSessionStore,
        cancellation: &CancellationScope,
    ) -> eyre::Result<CliOutput> {
        let request = AuthLoginRequest;

        Ok(CliOutput::facet(
            auth_login(request, home, store, cancellation).await?,
        ))
    }
}
