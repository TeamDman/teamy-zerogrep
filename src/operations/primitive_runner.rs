use super::CallUsage;
use super::OmniscientBrief;
use super::SnapSweeper;
use super::VerifiedFinding;
use super::analysis_target::require_auth;
use super::analysis_target::resolve;
use super::analysis_target::roots;
use super::focus_pack::FocusPack;
use super::primitive::Primitive;
use super::raw_brief::RawBrief;
use super::snap_sweeper::ranked;
use super::working_diff::filter_supplied_diff;
use super::working_diff::working_diff;
use crate::domain::CommandBudget;
use crate::domain::ReasoningEffort;
use crate::domain::RootSet;
use crate::domain::SessionTarget;
use crate::index::RepoView;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::packer::PackBudgetError;
use crate::session::Ledger;
use crate::session::RepoRamSession;
use crate::session::SessionStore;
use crate::subq::SavantRequest;
use crate::subq::SavantResult;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use crate::verify::Adjudicator;
use crate::verify::GroundingVerifier;
use facet_value::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

#[expect(
    clippy::too_many_lines,
    reason = "Linear Repo-RAM primitive pipeline keeping snapshot prep, fallback, Savant execution, grounding, and usage recording visible together"
)]
pub(super) async fn run(
    primitive: Primitive,
    mut task: String,
    effort: ReasoningEffort,
    target: SessionTarget,
    state_dir: Option<PathBuf>,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    require_auth(runtime, c).await?;
    let start = Instant::now();
    let timer = CommandBudget::new(
        primitive.name(),
        Duration::from_secs(if primitive == Primitive::Brief {
            90
        } else {
            120
        }),
    );
    if matches!(primitive, Primitive::Blast | Primitive::Invariants)
        && (task.trim().is_empty() || is_patch(&task))
    {
        let roots = roots(target.clone(), state_dir.clone(), runtime, c).await?;
        let scope = c.clone();
        task = spawn_blocking(move || change_task(&task, &roots, &scope)).await??;
    }
    let query = primitive.query(&task);
    let cache_home = runtime.cache_home.clone();
    let max_tokens = runtime.max_context_tokens.clone();
    let scope = c.clone();
    let requested = target.clone();
    let state = state_dir.clone();
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some("savant_ram"),
            Some("hashing snapshot & delta"),
        ));
    }
    let session = spawn_blocking(move || -> eyre::Result<_> {
        let store = SessionStore::new(&cache_home, state.as_deref())?;
        let session = store.resolve_current(requested, max_tokens, &scope)?;
        let ledger = store.ledger(&session.state.session_id);
        Ok((store, session, ledger))
    })
    .await?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "configured first-token timeout seconds fit cleanly in f64"
    )]
    let first_token_deadline_s = runtime.first_token_timeout_secs as f64;
    let mut request = SavantRequest {
        response_format: Some(primitive.format()?),
        stream: true,
        deadline_s: Some(first_token_deadline_s),
        reasoning_effort: effort,
        tag: Some(primitive.name().into()),
        ..Default::default()
    };
    let mut cache = BTreeMap::new();
    let mut sweep_cost = 0.0;
    let (account, verifier, ledger) = match session {
        Ok((store, session, ledger)) => {
            request.messages = session.build_messages(&query);
            request.prompt_cache_key = Some(session.prompt_cache_key().as_str().to_owned());
            cache = cache_summary(&session);
            let state = session.state;
            let files = state
                .owners
                .into_keys()
                .filter(|path| {
                    state.excluded_baseline_hashes.get(path) != state.last_hashes.get(path)
                })
                .collect();
            let verifier = GroundingVerifier::new(state.config.roots).with_allowed_files(files);
            (
                Some((store, state.session_id, state.prefix_sha256)),
                verifier,
                ledger,
            )
        }
        Err(err) if err.is::<PackBudgetError>() => {
            if has_subq_progress_observer() {
                emit_subq_progress(SubqProgressEvent::phase(
                    "preparing-snapshot",
                    Some("focus_pack_fallback"),
                    Some("ranking focus pack with Snap"),
                ));
            }
            let (roots, ledger) = resolve(target, state_dir, runtime, c).await?;
            let (pack, cost) = focused(&task, roots.clone(), runtime, &ledger, c).await?;
            sweep_cost = cost;
            request.messages = pack.messages(&query);
            request.tag = Some(format!("{}:fallback", primitive.name()));
            cache.insert("mode".into(), Value::from("focus_pack_fallback"));
            cache.insert("reason".into(), Value::from(err.to_string()));
            let verifier = GroundingVerifier::new(roots).with_allowed_files(pack.files);
            (None, verifier, ledger)
        }
        Err(err) => return Err(err),
    };
    let result = runtime.savant.complete(request, Some(&ledger), c).await?;
    let mut usage = CallUsage::from(&result);
    let answer = assemble(primitive, task, result, verifier, &ledger, runtime, c).await;
    usage.cost_usd += sweep_cost
        + answer
            .as_ref()
            .map_or(0.0, |b| b.adjudication.snap_cost_usd);
    if let Some((store, id, prefix)) = account {
        let delta = (&usage).into();
        spawn_blocking(move || store.record_usage(&id, &delta, Some(&prefix))).await??;
    }
    let mut brief = answer?;
    usage.latency_s = start.elapsed().as_secs_f64();
    brief.usage = usage;
    brief.cache = cache;
    timer.finish();
    Ok(brief)
}

// These two primitives also accept a prose plan. Only parse explicit patches.
fn is_patch(task: &str) -> bool {
    let mut lines = task.trim_start().lines();
    let first = lines.next().unwrap_or_default();
    first.starts_with("diff --git")
        || (first.starts_with("--- ") && lines.next().is_some_and(|line| line.starts_with("+++ ")))
}

fn change_task(task: &str, roots: &RootSet, c: &CancellationScope) -> eyre::Result<String> {
    if task.trim().is_empty() {
        return Ok(working_diff(roots, c)?.into_task());
    }
    let (diff, omitted) = filter_supplied_diff(task.trim_start(), roots);
    eyre::ensure!(
        !diff.trim().is_empty(),
        "no reviewable sections in supplied diff"
    );
    if omitted.is_empty() {
        return Ok(diff);
    }
    Ok(format!(
        "Filtered {} excluded or unrecognized file sections\n{diff}",
        omitted.len()
    ))
}

fn cache_summary(session: &RepoRamSession) -> BTreeMap<String, Value> {
    let status = session.status();
    BTreeMap::from([
        (
            "base_sha256".into(),
            Value::from(status.base_sha256.as_str()),
        ),
        (
            "prefix_sha256".into(),
            Value::from(status.prefix_sha256.as_str()),
        ),
        ("delta_rev".into(), Value::from(status.delta_count as u64)),
        (
            "delta_tokens".into(),
            Value::from(status.delta_tokens as u64),
        ),
        (
            "needs_compaction".into(),
            Value::from(status.needs_compaction),
        ),
    ])
}

async fn focused(
    task: &str,
    roots: RootSet,
    runtime: &SubqRuntime,
    ledger: &Ledger,
    c: &CancellationScope,
) -> eyre::Result<(FocusPack, f64)> {
    let scope = c.clone();
    let view = spawn_blocking(move || RepoView::scan(&roots, DEFAULT_MAX_DATA_FILE_BYTES, &scope))
        .await??;
    let (scores, usage) = SnapSweeper::new(&runtime.snap)
        .rank_files(
            task,
            &view.outlines,
            "Does someone have to read or change this file to carry out the task in state.task?",
            "Yes - it holds code, tests, docs or config the task directly depends on",
            "No - unrelated or only tangentially related",
            "fallback_sweep",
            Some(ledger),
            c,
        )
        .await?;
    if scores.is_empty() && !usage.errors.is_empty() {
        eyre::bail!("fallback Snap ranking failed: {}", usage.errors.join("; "));
    }
    let budget = (runtime.max_context_tokens.get() as usize).min(1_200_000);
    let pack =
        spawn_blocking(move || FocusPack::with_budget(&view, &ranked(&scores), budget, 80)).await?;
    Ok((pack, usage.cost_usd))
}

async fn assemble(
    primitive: Primitive,
    task: String,
    result: SavantResult,
    verifier: GroundingVerifier,
    ledger: &Ledger,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    let scope = c.clone();
    let mut brief =
        spawn_blocking(move || ground(primitive, task, result, verifier, &scope)).await??;
    if brief.abstained {
        return Ok(brief);
    }
    if primitive == Primitive::Invariants
        && brief.findings.is_empty()
        && brief.grounding.total_raw == 0
        && !brief.summary.is_empty()
    {
        brief.adjudication.note = "no invariant violations reported".into();
        return Ok(brief);
    }
    let had_findings = !brief.findings.is_empty();
    let outcome = Adjudicator::default()
        .adjudicate_findings(
            &brief.task,
            brief.findings,
            primitive.name(),
            primitive == Primitive::Invariants,
            Some(&runtime.snap),
            Some(ledger),
            c,
        )
        .await?;
    brief.findings = outcome.kept;
    brief.adjudication = outcome.info;
    if outcome.abstain || (had_findings && brief.findings.is_empty()) {
        brief.abstained = true;
        brief.abstain_reason = if outcome.abstain_reason.is_empty() {
            "no finding survived Snap adjudication".into()
        } else {
            outcome.abstain_reason
        };
    } else if !had_findings && brief.summary.is_empty() {
        brief.abstained = true;
        brief.abstain_reason = "no grounded findings".into();
    }
    Ok(brief)
}

pub(super) fn ground(
    primitive: Primitive,
    task: String,
    result: SavantResult,
    mut verifier: GroundingVerifier,
    c: &CancellationScope,
) -> eyre::Result<OmniscientBrief> {
    c.bail_if_cancelled()?;
    let parsed = result
        .parsed
        .ok_or_else(|| SubqError::Parse("missing structured answer".into()))?;
    let raw: RawBrief =
        facet_value::from_value(parsed).map_err(|err| SubqError::Parse(err.to_string()))?;
    let mut brief = OmniscientBrief {
        primitive: primitive.name().into(),
        task,
        abstained: raw.abstain,
        abstain_reason: raw.abstain_reason,
        summary: raw.summary,
        risk_level: raw.risk_level,
        verdict: raw.verdict,
        plan_steps: raw.plan_steps,
        ..Default::default()
    };
    let total = verifier.max_snippet_tokens;
    let reserved = |kind: &str| matches!(kind, "preserve" | "test" | "invariant");
    let reserve = raw.findings.iter().any(|f| reserved(&f.kind));
    for finding in raw.findings {
        c.bail_if_cancelled()?;
        verifier.max_snippet_tokens = if reserve && !reserved(&finding.kind) {
            (total * 3 / 4).max(1000)
        } else {
            total
        };
        let g = verifier.verify_all(&finding.citations, true);
        brief.grounding.add(&g.stats);
        brief.quarantined.extend(g.stripped);
        let mut commits = Vec::new();
        if primitive != Primitive::Verify {
            for hash in finding.commits.iter().filter(|s| !s.trim().is_empty()) {
                c.bail_if_cancelled()?;
                brief.grounding.commits_raw += 1;
                if let Some(full) = verifier.verify_commit(hash) {
                    brief.grounding.commits_verified += 1;
                    commits.push(full.chars().take(12).collect());
                } else {
                    brief.grounding.commits_stripped += 1;
                }
            }
        }
        if g.verified.is_empty()
            && commits.is_empty()
            && !(primitive == Primitive::Verify && finding.kind == "ok")
        {
            continue;
        }
        brief.findings.push(VerifiedFinding {
            kind: finding.kind,
            claim: finding.claim,
            detail: finding.detail,
            citations: g.verified,
            commits,
            status: finding.status,
            invariant: finding.invariant,
            likely_breaks: finding.likely_breaks,
            ..Default::default()
        });
    }
    brief.grounding.finalize();
    if primitive == Primitive::Brief {
        let symbols = brief
            .citations()
            .filter(|c| !c.symbol.is_empty())
            .map(|c| c.symbol.clone())
            .collect::<Vec<_>>();
        let files = brief
            .citations()
            .filter(|c| !c.file.starts_with("tests/"))
            .map(|c| c.file.clone())
            .collect::<Vec<_>>();
        brief.related_tests = verifier.related_tests(&symbols, &files, 10, c)?;
    } else {
        brief.related_tests = raw.recommended_tests.into_iter().take(12).collect();
    }
    c.bail_if_cancelled()?;
    Ok(brief)
}
