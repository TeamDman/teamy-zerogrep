use super::CallUsage;
use super::OmniscientBrief;
use super::VerifyRequest;
use super::analysis_target;
use super::primitive::Primitive;
use super::primitive_runner;
use super::verify_pack::VerifyPack;
use super::working_diff::working_diff;
use crate::session::Message;
use crate::subq::SavantRequest;
use crate::subq::SubqError;
use crate::subq::SubqRuntime;
use std::collections::BTreeSet;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

const VERIFY_SYSTEM: &str = concat!(
    "You are ZeroGrep Verify, a concise read-only diff reviewer. Cite ONLY lines from the files shown in ",
    "<focus_pack> (never invent paths or line numbers; omit 'N| ' prefixes from quotes). Respond strictly with JSON."
);

fn no_diff(task: String, clean: bool) -> OmniscientBrief {
    OmniscientBrief {
        primitive: "verify_change".into(),
        task,
        verdict: Some(if clean { "pass" } else { "revise" }.into()),
        abstained: !clean,
        abstain_reason: if clean {
            String::new()
        } else {
            "no git roots available".into()
        },
        summary: if clean {
            "No uncommitted diff found in working tree."
        } else {
            "Could not inspect a Git working tree. Supply a unified diff."
        }
        .into(),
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
    let diff = spawn_blocking(move || {
        if request.diff.trim().is_empty() {
            working_diff(&check_roots, &scope)
        } else {
            Ok(Some(request.diff))
        }
    })
    .await??;
    let Some(diff) = diff else {
        return Ok(no_diff(task, false));
    };
    if diff.trim().is_empty() {
        return Ok(no_diff(task, true));
    }
    let scope = c.clone();
    let pack_roots = roots.clone();
    let pack = spawn_blocking(move || VerifyPack::build(pack_roots, &diff, &scope)).await??;
    let primitive = Primitive::Verify;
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

        ..Default::default()
    };
    let result = runtime.savant.complete(request, Some(&ledger), c).await?;
    let usage = CallUsage::from(&result);
    let scope = c.clone();
    let mut brief =
        spawn_blocking(move || primitive_runner::ground(primitive, task, result, roots, &scope))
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
    brief.usage = usage;
    brief.usage.latency_s = start.elapsed().as_secs_f64();
    Ok(brief)
}
