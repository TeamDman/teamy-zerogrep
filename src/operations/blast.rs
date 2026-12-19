use super::BlastRequest;
use super::OmniscientBrief;
use super::primitive::Primitive;
use super::primitive_runner;
use crate::subq::SubqRuntime;
use teamy_cancellation::CancellationScope;

/// Run the `blast_radius` primitive over the current repository state.
///
/// # Errors
/// Propagates authentication, session, SubQ and cancellation errors.
pub async fn blast(
    request: BlastRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    primitive_runner::run(
        Primitive::Blast,
        request.diff_or_plan,
        request.effort,
        request.target,
        request.state_dir,
        runtime,
        c,
    )
    .await
}
pub use blast as blast_radius;
