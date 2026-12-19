use super::RouteReport;
use super::RouteRequest;
use super::analysis_target;
use crate::subq::SubqRuntime;
use crate::verify::Adjudicator;
use crate::verify::RouteInfo;
use teamy_cancellation::CancellationScope;

/// Choose a local tool before loading credentials or reading a repository.
///
/// # Errors
/// Propagates cancellation, session and permanent router failures.
pub async fn route(
    request: RouteRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<RouteReport> {
    c.bail_if_cancelled()?;
    let route = if let Some(local) = Adjudicator::local_route(&request.task, true).await {
        local
    } else {
        remote(&request, runtime, c).await?
    };
    Ok(RouteReport {
        task: request.task,
        route,
    })
}

pub(super) async fn remote(
    request: &RouteRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<RouteInfo> {
    analysis_target::require_auth(runtime, c).await?;
    let (roots, ledger) = analysis_target::resolve(
        request.target.clone(),
        request.state_dir.clone(),
        runtime,
        c,
    )
    .await?;
    let summary = roots
        .as_slice()
        .iter()
        .map(|r| format!("{} ({:?})", r.alias.as_str(), r.role))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Adjudicator::default()
        .route_snap(&request.task, &summary, &runtime.snap, Some(&ledger), c)
        .await?)
}
