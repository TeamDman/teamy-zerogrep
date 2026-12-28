use super::CallUsage;
use super::OmniscientBrief;
use super::VerifyRequest;
use super::analysis_target;
use super::primitive::Primitive;
use super::primitive_runner;
use super::verify_pack::VerifyPack;
use super::working_diff::filter_supplied_diff;
use super::working_diff::working_diff;
use crate::session::Message;
use crate::subq::SavantRequest;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use std::collections::BTreeSet;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

const VERIFY_SYSTEM: &str = concat!(
    "You are ZeroGrep Verify, a concise read-only diff reviewer. Cite ONLY lines from the files shown in ",
    "<focus_pack> (never invent paths or line numbers; omit 'N| ' prefixes from quotes). Respond strictly with JSON."
);

fn no_diff(task: String, warnings: &[String]) -> OmniscientBrief {
    let clean = warnings.is_empty();
    let reason = warnings.join(". ");
    OmniscientBrief {
        primitive: "verify_change".into(),
        task,
        verdict: Some(if clean { "pass" } else { "revise" }.into()),
        abstained: !clean,
        summary: if clean {
            "No uncommitted diff found in working tree.".into()
        } else {
            format!("Could not verify the change. {reason}. Supply a reviewable unified diff.")
        },
        abstain_reason: reason,
        ..Default::default()
    }
}

/// Inspect a supplied change or the working trees without sending a full snapshot.
///
/// # Errors
/// Reports authentication, cancellation, repository, transport or invalid verdict errors.
pub async fn verify_change(
    request: VerifyRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    analysis_target::require_auth(runtime, c).await?;
    let start = Instant::now();
    let (roots, ledger) =
        analysis_target::resolve(request.target, request.state_dir, runtime, c).await?;
    let task = if request.task.trim().is_empty() {
        "(verify current working-tree diff)".into()
    } else {
        request.task
    };
    let scope = c.clone();
    let check_roots = roots.clone();
    let (diff, warnings) = spawn_blocking(move || -> eyre::Result<_> {
        scope.bail_if_cancelled()?;
        if request.diff.trim().is_empty() {
            let report = working_diff(&check_roots, &scope)?;
            let warnings = report.coverage_warnings();
            Ok((report.diff, warnings))
        } else {
            let (diff, omitted) = filter_supplied_diff(&request.diff, &check_roots);
            let mut warnings = vec![];
            if diff.trim().is_empty() {
                warnings.push("No reviewable file sections remained in the supplied diff".into());
            } else if !omitted.is_empty() {
                warnings.push(format!(
                    "Filtered {} excluded or unrecognized file sections",
                    omitted.len()
                ));
            }
            Ok((diff, warnings))
        }
    })
    .await??;
    if diff.trim().is_empty() {
        return Ok(no_diff(task, &warnings));
    }
    let scope = c.clone();
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some("savant_ram"),
            Some("building diff verify pack"),
        ));
    }
    let pack = spawn_blocking(move || VerifyPack::build(roots, &diff, warnings, &scope)).await??;
    let primitive = Primitive::Verify;
    #[expect(
        clippy::cast_precision_loss,
        reason = "configured first-token timeout seconds fit cleanly in f64"
    )]
    let first_token_deadline_s = runtime.first_token_timeout_secs as f64;
    let request = SavantRequest {
        messages: vec![
            Message {
                role: "system".into(),
                content: VERIFY_SYSTEM.into(),
            },
            Message {
                role: "user".into(),
                content: format!("{}\n{}", pack.text, primitive.query(&task)),
            },
        ],
        response_format: Some(primitive.format()?),
        tag: Some(primitive.name().into()),
        reasoning_effort: request.effort,
        stream: true,
        deadline_s: Some(first_token_deadline_s),
        ..Default::default()
    };
    let result = runtime.savant.complete(request, Some(&ledger), c).await?;
    let usage = CallUsage::from(&result);
    let scope = c.clone();
    let mut brief = spawn_blocking(move || {
        primitive_runner::ground(primitive, task, result, pack.verifier, &scope)
    })
    .await??;
    match brief.verdict.as_deref() {
        Some("revise")
            if !brief.findings.iter().any(|f| {
                matches!(f.kind.as_str(), "overreach" | "parity_gap") && !f.citations.is_empty()
            }) =>
        {
            brief.verdict = Some("pass".into());
        }
        Some("pass" | "revise") => {}
        _ => return Err(SubqError::Parse("missing or invalid verification verdict".into()).into()),
    }
    let mut seen = BTreeSet::new();
    brief.related_tests.extend(pack.tests);
    brief.related_tests.retain(|test| seen.insert(test.clone()));
    brief.related_tests.truncate(12);
    brief.adjudication.note = "Gate 1 disk-verified FocusPack diff check".into();
    for warning in pack.warnings {
        brief.adjudication.note.push_str(". ");
        brief.adjudication.note.push_str(&warning);
    }
    brief.usage = usage;
    brief.usage.latency_s = start.elapsed().as_secs_f64();
    Ok(brief)
}
