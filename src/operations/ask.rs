use super::AskReport;
use super::AskRequest;
use super::LocateRequest;
use super::OmniscientBrief;
use super::RouteRequest;
use super::SweepRequest;
use super::analysis_target;
use super::locate;
use super::primitive::Primitive;
use super::primitive_runner;
use super::route;
use super::sweep;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use crate::verify::LocalMatch;
use crate::verify::RouteInfo;
use crate::verify::extract_literal;
use crate::verify::extract_pattern;
use crate::verify::local_ast_grep;
use crate::verify::local_rg;
use std::fmt::Write;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

async fn search(
    request: &AskRequest,
    ast: bool,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<Vec<LocalMatch>> {
    let roots = analysis_target::roots(
        request.target.clone(),
        request.state_dir.clone(),
        runtime,
        c,
    )
    .await?;
    let term = if ast {
        extract_pattern(&request.task)
    } else {
        extract_literal(&request.task)
    };
    let Some(term) = term else { return Ok(vec![]) };
    let scope = c.clone();
    spawn_blocking(move || {
        if ast {
            local_ast_grep(&roots, &term, 50, &scope)
        } else {
            local_rg(&roots, &term, 50, &scope)
        }
    })
    .await?
}

async fn try_snap(
    request: &AskRequest,
    route: &RouteInfo,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<Option<AskReport>> {
    let task = request.task.clone();
    let target = request.target.clone();
    let state_dir = request.state_dir.clone();
    let effort = request.effort;
    if route.route == "locate" {
        let result = locate(
            LocateRequest {
                task: task.clone(),
                target,
                state_dir,
                effort,
                deep: false,
                precise: false,
                hydrate: false,
                max_files: None,
            },
            runtime,
            c,
        )
        .await?;
        Ok((!result.files.is_empty()).then(|| AskReport::Locate {
            task,
            route: route.clone(),
            result: Box::new(result),
        }))
    } else {
        let result = sweep(
            SweepRequest {
                rule: task.clone(),
                target,
                state_dir,
                effort,
                confirm: false,
                under: None,
            },
            runtime,
            c,
        )
        .await?;
        Ok(
            (!result.flagged.is_empty() || result.snap.errors.is_empty()).then(|| {
                AskReport::Sweep {
                    task,
                    route: route.clone(),
                    result: Box::new(result),
                }
            }),
        )
    }
}

fn after_miss(missed: &str, info: &mut RouteInfo) {
    // A structural search and a fixed-string search can give different results.
    // Skip a literal search only when that exact strategy has already missed.
    if missed == "local_rg" && info.route == "local_rg" {
        info.route.clone_from(&info.fallback);
    }
    info.reason = format!(
        "{missed} found no matches -> {}. {}",
        info.route, info.reason
    );
}

/// Run the cheapest suitable tool, escalating an empty result as needed.
///
/// # Errors
/// Propagates local search errors, cancellation, authentication and final analysis errors.
pub async fn ask(
    request: AskRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<AskReport> {
    let routing = RouteRequest {
        task: request.task.clone(),
        target: request.target.clone(),
        state_dir: request.state_dir.clone(),
    };
    let mut info = route(routing.clone(), runtime, c).await?.route;
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some(info.route.as_str()),
            Some(format!("routed to {}", info.route)),
        ));
    }
    while matches!(info.route.as_str(), "local_rg" | "ast_grep") {
        let matches = search(&request, info.route == "ast_grep", runtime, c).await?;
        if !matches.is_empty() {
            return Ok(AskReport::Brief(Box::new(OmniscientBrief {
                primitive: "smart_query".into(),
                task: request.task,
                summary: format!("{} local matches via {}.", matches.len(), info.route),
                route: Some(info),
                local_matches: matches,
                ..Default::default()
            })));
        }
        let missed = info.route.clone();
        // A local miss gets at most one router decision. Never retry the same empty search.
        if !info.used_snap {
            info = route::remote(&routing, runtime, c).await?;
        }
        after_miss(&missed, &mut info);
    }
    if matches!(info.route.as_str(), "locate" | "sweep") {
        match try_snap(&request, &info, runtime, c).await {
            Ok(Some(report)) => return Ok(report),
            Ok(None) => {
                let _ = write!(
                    info.reason,
                    ". {} found nothing -> surgical_brief",
                    info.route
                );
            }
            Err(error) => {
                c.bail_if_cancelled()?;
                if matches!(
                    error.downcast_ref::<SubqError>(),
                    Some(SubqError::Auth(_) | SubqError::Cancelled)
                ) {
                    return Err(error);
                }
                tracing::warn!(
                    %error,
                    route = %info.route,
                    "Snap route failed; escalating to surgical_brief"
                );
                let _ = write!(info.reason, ". {} failed -> surgical_brief", info.route);
            }
        }
        info.route = "savant_ram".into();
        info.primitive = Some("surgical_brief".into());
    }
    let primitive = match info.primitive.as_deref() {
        Some("blast_radius") => Primitive::Blast,
        Some("check_invariants") => Primitive::Invariants,
        Some("git_archaeology") => Primitive::Archaeology,
        _ => Primitive::Brief,
    };
    let mut brief = primitive_runner::run(
        primitive,
        request.task,
        request.effort,
        request.target,
        request.state_dir,
        runtime,
        c,
    )
    .await?;
    brief.primitive = "smart_query".into();
    brief.route = Some(info);
    Ok(AskReport::Brief(Box::new(brief)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structural_miss_still_allows_one_literal_search() {
        let mut info = RouteInfo {
            route: "local_rg".into(),
            fallback: "locate".into(),
            used_snap: true,
            ..Default::default()
        };
        after_miss("ast_grep", &mut info);
        assert_eq!(info.route, "local_rg");
        after_miss("local_rg", &mut info);
        assert_eq!(info.route, "locate");
    }
}
