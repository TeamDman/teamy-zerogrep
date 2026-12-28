use super::LocateReport;
use super::LocateRequest;
use super::LocatedSymbol;
use super::SnapSweeper;
use super::SweepUsage;
use super::SweptFunction;
use super::analysis_target;
use super::focus_pack::head;
use super::locate_ranking::LocateRanking;
use super::locate_read::LocateRead;
use super::snap_sweeper::LOCATE_ASK;
use super::snap_sweeper::LOCATE_FALSE;
use super::snap_sweeper::LOCATE_TRUE;
use crate::domain::CommandBudget;
use crate::domain::RootSet;
use crate::index::FunctionUnit;
use crate::index::RepoView;
use crate::packer::DEFAULT_MAX_DATA_FILE_BYTES;
use crate::session::Ledger;
use crate::subq::SubqError;
use crate::subq::SubqProgressEvent;
use crate::subq::SubqRuntime;
use crate::subq::emit_subq_progress;
use crate::subq::has_subq_progress_observer;
use crate::verify::Citation;
use crate::verify::GroundingVerifier;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationScope;
use tokio::task::spawn_blocking;

fn hydrate_key(unit: &FunctionUnit) -> (&str, &str, usize, usize) {
    (&unit.file, &unit.qualname, unit.start, unit.end)
}

fn hydrate_scores(answers: &[SweptFunction]) -> BTreeMap<(&str, &str, usize, usize), f64> {
    answers
        .iter()
        .map(|v| (hydrate_key(&v.unit), v.score))
        .collect()
}

async fn hydrate(
    report: &mut LocateReport,
    view: &RepoView,
    roots: RootSet,
    sweeper: &SnapSweeper<'_>,
    ledger: &Ledger,
    c: &CancellationScope,
) -> eyre::Result<()> {
    let query = LocatedSymbol::query_terms(&report.task);
    let paths = report
        .files
        .iter()
        .take(4)
        .map(|f| f.path.clone())
        .collect::<Vec<_>>();
    let mut symbols = Vec::new();
    let mut outlines = BTreeMap::new();
    for (i, path) in paths.iter().enumerate() {
        c.bail_if_cancelled()?;
        let lines = view.files[path].lines().collect::<Vec<_>>();
        let mut outline = view.outlines[path].clone();
        for u in outline.functions.drain(..) {
            let (score, symbol) = LocatedSymbol::from_unit(&u, &lines, &query, true);
            symbols.push((Reverse(score), i, u, symbol));
        }
        outlines.insert(path.clone(), outline);
    }
    symbols.sort_by_key(|(score, i, u, _)| (*score, *i, u.start));
    for (_, _, u, _) in symbols.iter().take(180) {
        if let Some(o) = outlines.get_mut(&u.file) {
            o.functions.push(u.clone());
        }
    }
    for o in outlines.values_mut() {
        o.functions.sort_by_key(|u| u.start);
    }
    let predicate = format!(
        "Must this function be edited, or directly read to understand the exact code path, to resolve the task below?\n\nTask:\n{}",
        head(report.task.trim(), 3000)
    );
    let (answers, usage) = sweeper
        .sweep_focused(
            &predicate,
            &view.files,
            &outlines,
            &[],
            "locate:hydrate",
            Some(ledger),
            c,
        )
        .await?;
    report.snap.merge(usage);
    let scores = hydrate_scores(&answers);
    for (_, _, u, symbol) in &mut symbols {
        symbol.score = scores.get(&hydrate_key(u)).copied();
    }
    symbols.sort_by(|a, b| {
        b.3.score
            .unwrap_or_default()
            .total_cmp(&a.3.score.unwrap_or_default())
    });
    let high = scores.values().any(|&s| s >= 0.15);
    let mut citations = Vec::new();
    let mut signatures = 0;
    for (_, i, u, symbol) in symbols {
        let score = symbol.score.unwrap_or_default();
        if citations.len() < 8 && (score >= 0.15 || (!high && citations.len() < 3)) {
            citations.push(Citation {
                file: u.file,
                symbol: u.qualname,
                start_line: if u.first == 0 {
                    u.start
                } else {
                    u.first.min(u.start)
                },
                end_line: u.end,
                ..Citation::default()
            });
        } else if signatures < 14 && (score >= 0.05 || signatures < 6) {
            signatures += 1;
        } else {
            continue;
        }
        report.files[i].symbols.push(symbol);
    }
    hydrate_citations(report, roots, paths, citations, c).await
}

async fn hydrate_citations(
    report: &mut LocateReport,
    roots: RootSet,
    paths: Vec<String>,
    citations: Vec<Citation>,
    c: &CancellationScope,
) -> eyre::Result<()> {
    let scope = c.clone();
    let (grounded, tests) = spawn_blocking(move || {
        scope.bail_if_cancelled()?;
        let mut verifier = GroundingVerifier::new(roots);
        verifier.context_lines = 0;
        let result = verifier.verify_all(&citations, true);
        let names = result
            .verified
            .iter()
            .map(|v| v.symbol.clone())
            .collect::<Vec<_>>();
        let tests = verifier.related_tests(&names, &paths, 10, &scope)?;
        eyre::Ok((result.verified, tests))
    })
    .await??;
    report.related_tests = tests;
    for v in grounded {
        if let Some(file) = report.files.iter_mut().find(|f| f.path == v.file)
            && let Some(symbol) = file
                .symbols
                .iter_mut()
                .find(|s| s.symbol == v.symbol && s.end == v.original_end)
        {
            symbol.snippet = v.snippet;
        }
    }
    Ok(())
}

fn add_signatures(report: &mut LocateReport, view: &RepoView) {
    let query = LocatedSymbol::query_terms(&report.task);
    for f in report.files.iter_mut().take(3) {
        let lines = view.files[&f.path].lines().collect::<Vec<_>>();
        let mut symbols = view.outlines[&f.path]
            .functions
            .iter()
            .map(|u| LocatedSymbol::from_unit(u, &lines, &query, false))
            .collect::<Vec<_>>();
        symbols.sort_by_key(|(score, s)| (Reverse(*score), s.start));
        f.symbols = symbols.into_iter().take(6).map(|(_, s)| s).collect();
    }
}

async fn nominate(
    scan_roots: RootSet,
    task: &str,
    sweeper: &SnapSweeper<'_>,
    ledger: &Ledger,
    c: &CancellationScope,
) -> eyre::Result<(RepoView, LocateRanking, SweepUsage)> {
    let scope = c.clone();
    let view =
        spawn_blocking(move || RepoView::scan(&scan_roots, DEFAULT_MAX_DATA_FILE_BYTES, &scope))
            .await??;
    let (scores, snap) = sweeper
        .rank_files(
            task,
            &view.outlines,
            LOCATE_ASK,
            LOCATE_TRUE,
            LOCATE_FALSE,
            "locate:skeleton",
            Some(ledger),
            c,
        )
        .await?;
    let scope = c.clone();
    let query = task.to_owned();
    spawn_blocking(move || {
        let ranking = LocateRanking::nominate(&view, &query, scores, &scope)?;
        Ok((view, ranking, snap))
    })
    .await?
}

#[expect(
    clippy::too_many_arguments,
    reason = "cooperatively runs Snap lens judging and optional deep Savant read against shared inputs"
)]
async fn judge_and_deep_read(
    sweeper: &SnapSweeper<'_>,
    task: &str,
    view: &RepoView,
    ranking: &LocateRanking,
    run_deep: bool,
    effort: crate::domain::ReasoningEffort,
    runtime: &SubqRuntime,
    ledger: &Ledger,
    c: &CancellationScope,
) -> Result<
    (
        (BTreeMap<String, BTreeMap<String, f64>>, SweepUsage),
        LocateRead,
    ),
    SubqError,
> {
    let (judge_token, judge) = c.cancellable_child_scope(async |scope| {
        sweeper
            .judge_lenses(
                task,
                view,
                &ranking.order,
                "locate:lenses",
                Some(ledger),
                &scope,
            )
            .await
    });
    let (deep_token, deep) = c.cancellable_child_scope(async |scope| {
        if run_deep {
            LocateRead::deep(
                view,
                task,
                &ranking.focus_order(),
                effort,
                &runtime.savant,
                ledger,
                &scope,
            )
            .await
        } else {
            Ok::<_, SubqError>(LocateRead::default())
        }
    });
    let (judge_result, deep_result) = tokio::join!(
        async {
            let result = judge.await;
            if result.is_err() {
                deep_token.request_cancel("locate lens judging failed");
            }
            result
        },
        async {
            let result = deep.await;
            if result.is_err() {
                judge_token.request_cancel("locate deep read failed");
            }
            result
        }
    );
    Ok((judge_result?, deep_result?))
}

/// Find files to edit using the current on-disk working trees.
///
/// # Errors
/// Reports authentication, target, scan, cancellation and ledger errors.
/// If the optional Savant read fails, the report includes the Snap result and a warning.
pub async fn locate(
    request: LocateRequest,
    runtime: &SubqRuntime,
    c: &CancellationScope,
) -> eyre::Result<LocateReport> {
    analysis_target::require_auth(runtime, c).await?;
    let start = Instant::now();
    let timer = CommandBudget::new("locate", Duration::from_secs(60));
    let (roots, ledger) =
        analysis_target::resolve(request.target, request.state_dir, runtime, c).await?;
    if has_subq_progress_observer() {
        emit_subq_progress(SubqProgressEvent::phase(
            "preparing-snapshot",
            Some("snap"),
            Some("scanning repository outlines"),
        ));
    }
    let sweeper = SnapSweeper::new(&runtime.snap);
    let task = &request.task;
    let (view, mut ranking, snap) = nominate(roots.clone(), task, &sweeper, &ledger, c).await?;
    let mut report = LocateReport {
        task: task.clone(),
        snap,
        files_total: view.files.len(),
        mode: if request.precise {
            "precise"
        } else if request.deep {
            "deep"
        } else {
            "fast"
        }
        .into(),
        ..LocateReport::default()
    };
    if ranking.order.is_empty() {
        report.error = Some("The skeleton sweep returned no files.".into());
    } else {
        let ((lenses, stats), mut read) = judge_and_deep_read(
            &sweeper,
            task,
            &view,
            &ranking,
            request.deep && !request.precise,
            request.effort,
            runtime,
            &ledger,
            c,
        )
        .await?;
        report.snap.merge(stats);
        ranking.judge(lenses);
        report
            .snap
            .merge(ranking.rerank(&sweeper, task, &view, &ledger, c).await?);
        if request.precise && !ranking.order.is_empty() {
            read = LocateRead::precise(
                &view,
                task,
                &ranking.order,
                request.effort,
                &runtime.savant,
                &ledger,
                c,
            )
            .await?;
        }
        report.files = ranking.select(&read, request.precise);
        report.candidates = ranking
            .order
            .iter()
            .map(|p| (p.clone(), ranking.files[p].score))
            .collect();
        report.savant = read.usage;
        report.error = read.error;
        if let Some(limit) = request.max_files.filter(|&n| n > 0) {
            report.files.truncate(limit);
        }
        if request.hydrate {
            hydrate(&mut report, &view, roots, &sweeper, &ledger, c).await?;
        } else {
            add_signatures(&mut report, &view);
        }
    }
    report.cost_usd = report.snap.cost_usd + report.savant.as_ref().map_or(0., |u| u.cost_usd);
    report.latency_s = start.elapsed().as_secs_f64();
    timer.finish();
    Ok(report)
}

#[test]
fn hydrate_keeps_scores_for_distinct_functions_on_the_same_line() {
    let answer = |name: &str, end, score| SweptFunction {
        unit: FunctionUnit {
            file: "lib.rs".into(),
            qualname: name.into(),
            start: 1,
            end,
            kind: "function".into(),
            first: 1,
        },
        score,
        first_pass: score,
        conditions: vec![],
        confirmed: None,
        evidence: String::new(),
    };
    let answers = [
        answer("first", 1, 0.3),
        answer("second", 1, 0.8),
        answer("second", 2, 0.5),
    ];
    let scores = hydrate_scores(&answers);
    for answer in &answers {
        assert_eq!(scores.get(&hydrate_key(&answer.unit)), Some(&answer.score));
    }
}
