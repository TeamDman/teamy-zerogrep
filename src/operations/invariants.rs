use super::InvariantsRequest;
use super::OmniscientBrief;
use super::primitive::Primitive;
use super::primitive_runner;
use crate::subq::SubqRuntime;
use teamy_cancellation::CancellationScope;

/// Run the `check_invariants` primitive over the current repository state.
///
/// # Errors
/// Propagates authentication, session, SubQ and cancellation errors.
pub async fn invariants(
    request: InvariantsRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    primitive_runner::run(
        Primitive::Invariants,
        request.diff_or_plan,
        request.effort,
        request.target,
        request.state_dir,
        runtime,
        c,
    )
    .await
}
pub use invariants as check_invariants;
