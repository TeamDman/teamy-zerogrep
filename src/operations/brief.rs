use super::BriefRequest;
use super::OmniscientBrief;
use super::primitive::Primitive;
use super::primitive_runner;
use crate::subq::SubqRuntime;
use teamy_cancellation::CancellationScope;

/// Run the `surgical_brief` primitive over the current repository state.
///
/// # Errors
/// Propagates authentication, session, SubQ and cancellation errors.
pub async fn brief(
    request: BriefRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    primitive_runner::run(
        Primitive::Brief,
        request.task,
        request.effort,
        request.target,
        request.state_dir,
        runtime,
        c,
    )
    .await
}
pub use brief as surgical_brief;
