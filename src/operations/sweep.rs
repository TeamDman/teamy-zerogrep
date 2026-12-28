use super::SnapSweeper;
use super::SweepReport;
use super::SweepRequest;
use super::SweptFunction;
use super::analysis_target;
use super::focus_pack::head;
use super::function_view::FunctionView;
use super::schemas::confirm_schema;
use super::snap_sweeper::batches;
use super::sweep_verdict::SweepVerdict;
use crate::domain::CommandBudget;
use crate::domain::ReasoningEffort;
use crate::index::RepoView;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::Files;
use crate::session::Ledger;
use crate::session::Message;
use crate::subq::SavantClient;
use crate::subq::SavantRequest;
use crate::subq::SavantResult;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use crate::subq::json_schema_format;
use futures_util::StreamExt;
use futures_util::stream;
use std::collections::BTreeSet;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

const CONFIRM_SYSTEM: &str = r#"You are ZeroGrep Confirm, the second stage of an exhaustive code audit.

A fast first stage asked one yes/no question about EVERY function of a repository and flagged the candidates below. You are given the rule and each candidate function in full (decorators, signature, body; every line is prefixed by its real 1-based line number and "| ", which is not part of the code).

For EACH candidate decide whether the function's own code violates the rule exactly as the rule text documents it:
- apply every exemption and default the rule text states (count parameters, statements or branches exactly when the rule sets a limit);
- judge only that function's own signature and body - code inside a nested function or class belongs to the nested one;
- `kind` tells you whether it is a module-level function, a method or a nested function; use it when the rule applies to only one of these.
Return one verdict per candidate id, in the given order, with a short `evidence` (the decisive fact, e.g. the parameter that is unused or the count) and `violates`. Respond only with JSON that matches the schema."#;

async fn confirm_batch(
    savant: &SavantClient,
    ledger: &Ledger,
    effort: ReasoningEffort,
    rule: &str,
    batch: &[FunctionView<'_>],
    c: &CancellationScope,
) -> Result<SavantResult, SubqError> {
    let body = batch
        .iter()
        .enumerate()
        .map(|(i, v)| v.candidate(i))
        .collect::<Vec<_>>()
        .join("\n");
    let request = SavantRequest {
        messages: vec![
            Message {
                role: "system".into(),
                content: CONFIRM_SYSTEM.into(),
            },
            Message {
                role: "user".into(),
                content: format!("<rule>\n{rule}\n</rule>\n\n<candidates>\n{body}\n</candidates>"),
            },
        ],
        tag: Some("sweep:confirm".into()),
        reasoning_effort: effort,
        response_format: Some(json_schema_format("confirm", confirm_schema())?),
        ..SavantRequest::default()
    };
    let started = tokio::time::Instant::now();
    for attempt in 1..=2 {
        c.bail_if_cancelled()?;
        let (attempt_token, fut) = c.cancellable_child_scope(async |scope| {
            savant.complete(request.clone(), Some(ledger), &scope).await
        });
        tokio::pin!(fut);
        tokio::select! {
            biased;
            result = &mut fut => return result,
            () = tokio::time::sleep(Duration::from_secs(300)) => {
                tracing::warn!(
                    attempt,
                    "Savant sweep confirmation exceeded 300s; cancelling attempt"
                );
                attempt_token.request_cancel("sweep confirmation timed out");
                // Let `SavantClient::batch` settle its TPM reservation cleanly.
                let _ = fut.await;
            }
        }
    }
    Err(SubqError::Deadline {
        deadline_s: 300.0,
        elapsed_s: started.elapsed().as_secs_f64(),
        received_headers: false,
        reasoning_chars: 0,
        content_chars: 0,
        ttft_s: None,
    })
}

fn apply_verdicts(
    candidates: &mut [SweptFunction],
    response: &SavantResult,
) -> Result<(), SubqError> {
    let invalid = || SubqError::Parse("missing or invalid confirmation verdicts".into());
    let rows = response
        .parsed
        .as_ref()
        .and_then(|v| v.as_object())
        .and_then(|o| o.get("verdicts"))
        .ok_or_else(invalid)?;
    let verdicts: Vec<SweepVerdict> = facet_value::from_value(rows.clone())
        .map_err(|error| SubqError::Parse(format!("invalid confirmation verdicts: {error}")))?;
    for (i, candidate) in candidates.iter_mut().enumerate() {
        let id = format!("c{i}");
        if let Some(v) = verdicts.iter().find(|v| v.id == id) {
            candidate.confirmed = Some(v.violates);
            head(&v.evidence, 240).clone_into(&mut candidate.evidence);
        }
    }
    if candidates.iter().any(|v| v.confirmed.is_none()) {
        return Err(invalid());
    }
    Ok(())
}

async fn confirm(
    report: &mut SweepReport,
    candidates: &mut [SweptFunction],
    files: &Files,
    savant: &SavantClient,
    ledger: &Ledger,
    effort: ReasoningEffort,
    c: &CancellationScope,
) -> Result<(), SubqError> {
    let mut lines = Vec::new();
    let mut path = "";
    let units = candidates
        .iter()
        .map(|v| v.unit.clone())
        .collect::<Vec<_>>();
    let mut views = Vec::new();
    for unit in &units {
        c.bail_if_cancelled()?;
        if unit.file != path {
            path = &unit.file;
            lines = files[path].lines().collect();
        }
        views.push(FunctionView::new(unit, &lines));
    }
    let ranges = batches(views.iter().map(FunctionView::tokens), 12_000, 20);
    let rule = &report.rule;
    let views = &views;
    let mut calls = stream::iter(ranges)
        .map(|range| async move {
            let result =
                confirm_batch(savant, ledger, effort, rule, &views[range.clone()], c).await;
            (range, result)
        })
        .buffer_unordered(8);
    while let Some((range, result)) = calls.next().await {
        report.confirm_calls += 1;
        match result {
            Ok(response) => {
                report.confirm_tokens += response.usage.prompt_tokens;
                report.confirm_cost_usd += response.cost_usd;
                if let Err(e) = apply_verdicts(&mut candidates[range], &response) {
                    report.confirm_errors.push(e.to_string());
                }
            }
            Err(e @ (SubqError::Auth(_) | SubqError::Cancelled | SubqError::Io(_))) => {
                return Err(e);
            }
            Err(e) => report.confirm_errors.push(e.to_string()),
        }
    }
    Ok(())
}

/// Evaluate a rule against each function in the explicitly selected repositories.
///
/// # Errors
/// Reports authentication, session, scan, cancellation or ledger failures. Individual
/// failed shards are retained in the report so partial coverage is visible.
pub async fn sweep(
    request: SweepRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<SweepReport> {
    analysis_target::require_auth(runtime, c).await?;
    let timer = CommandBudget::new("sweep", Duration::from_secs(60));
    let start = Instant::now();
    let (roots, ledger) =
        analysis_target::resolve(request.target, request.state_dir, runtime, c).await?;
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some("snap"),
            Some("scanning repository functions"),
        ));
    }
    let scope = c.clone();
    let view = spawn_blocking(move || {
        let mut view = RepoView::scan(&roots, DEFAULT_MAX_DATA_FILE_BYTES, &scope)?;
        let under = request.under.unwrap_or_default().trim().replace('\\', "/");
        let prefix = under
            .strip_prefix("./")
            .unwrap_or(&under)
            .trim_end_matches('/');
        view.outlines.retain(|path, o| {
            !o.functions.is_empty()
                && (prefix.is_empty()
                    || path == prefix
                    || path
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with('/')))
        });
        eyre::Ok(view)
    })
    .await??;
    let (mut verdicts, snap) = SnapSweeper::new(&runtime.snap)
        .sweep_focused(
            &request.rule,
            &view.files,
            &view.outlines,
            &[],
            "sweep:functions",
            Some(&ledger),
            c,
        )
        .await?;
    let mut report = SweepReport {
        rule: request.rule,
        snap,
        functions_judged: verdicts.len(),
        files_judged: verdicts
            .iter()
            .map(|v| &v.unit.file)
            .collect::<BTreeSet<_>>()
            .len(),
        ..SweepReport::default()
    };
    if request.confirm {
        report.mode = "snap+savant-confirm".into();
        verdicts.retain(|v| v.score >= 0.30);
        report.candidates = verdicts.len();
        confirm(
            &mut report,
            &mut verdicts,
            &view.files,
            &runtime.savant,
            &ledger,
            request.effort,
            c,
        )
        .await?;
        report.flagged = verdicts
            .into_iter()
            .filter(|v| v.confirmed.unwrap_or(v.score >= 0.50))
            .collect();
    } else {
        report.mode = "snap".into();
        verdicts.retain(|v| v.score >= 0.20);
        verdicts.sort_by(|a, b| b.score.total_cmp(&a.score));
        (report.flagged, report.near) = verdicts.into_iter().partition(|v| v.score >= 0.50);
        report.candidates = report.flagged.len();
    }
    report.cost_usd = report.snap.cost_usd + report.confirm_cost_usd;
    report.latency_s = start.elapsed().as_secs_f64();
    timer.finish();
    Ok(report)
}
