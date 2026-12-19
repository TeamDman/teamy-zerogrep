use super::ArchaeologyRequest;
use super::OmniscientBrief;
use super::primitive::Primitive;
use super::primitive_runner;
use crate::subq::SubqRuntime;
use teamy_cancellation::CancellationScope;

/// Run the `git_archaeology` primitive over the current repository state.
///
/// # Errors
/// Propagates authentication, session, SubQ and cancellation errors.
pub async fn archaeology(
    request: ArchaeologyRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    primitive_runner::run(
        Primitive::Archaeology,
        request.question,
        request.effort,
        request.target,
        request.state_dir,
        runtime,
        c,
    )
    .await
}
pub use archaeology as git_archaeology;
