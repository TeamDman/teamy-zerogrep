use super::McpState;
use super::SessionRuntime;
use super::ToolArguments;
use crate::activity::ActivitySource;
use crate::activity::RequestActivityHandle;
use crate::activity::RequestActivityStart;
use crate::activity::RequestCompletionSummary;
use crate::daemon::DaemonAuthPolicy;
use crate::daemon::DaemonOperation;
use crate::daemon::DaemonReply;
use crate::domain::ReasoningEffort;
use crate::domain::SessionTarget;
use crate::operations;
use crate::operations::ArchaeologyRequest;
use crate::operations::AskReport;
use crate::operations::AskRequest;
use crate::operations::BlastRequest;
use crate::operations::BriefRequest;
use crate::operations::InvariantsRequest;
use crate::operations::LocateReport;
use crate::operations::LocateRequest;
use crate::operations::OmniscientBrief;
use crate::operations::SweepReport;
use crate::operations::SweepRequest;
use crate::operations::VerifyRequest;
use crate::operations::WarmReport;
use crate::operations::WarmRequest;
use crate::subq::with_subq_progress_observer;
use facet_value::Value;
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::Arc;
use teamy_cancellation::CancellationScope;

fn effort(name: &str, requested: Option<&str>) -> eyre::Result<ReasoningEffort> {
    match requested {
        Some("low") => Ok(ReasoningEffort::Low),
        Some("high") => Ok(ReasoningEffort::High),
        Some("max") => Ok(ReasoningEffort::Max),
        Some(_) => Err(eyre::eyre!("effort must be low, high or max")),
        None => Ok(match name {
            "zerogrep_blast_radius" | "zerogrep_check_invariants" | "zerogrep_git_archaeology" => {
                ReasoningEffort::High
            }
            _ => ReasoningEffort::Low,
        }),
    }
}

fn verify_request(
    target: SessionTarget,
    state_dir: Option<PathBuf>,
    effort: ReasoningEffort,
    args: &ToolArguments<'_>,
    session: &SessionRuntime,
) -> VerifyRequest {
    let task = args
        .string("task")
        .filter(|task| !task.trim().is_empty())
        .or(session.last_task.as_deref())
        .unwrap_or_default();
    VerifyRequest {
        target,
        state_dir,
        effort,
        task: task.to_owned(),
        diff: args.string("diff").unwrap_or_default().to_owned(),
    }
}

fn build_operation(
    name: &str,
    target: SessionTarget,
    state_dir: Option<PathBuf>,
    effort: ReasoningEffort,
    args: &ToolArguments<'_>,
    session: &SessionRuntime,
) -> eyre::Result<DaemonOperation> {
    let text = |key| args.string(key).unwrap_or_default().to_owned();
    Ok(match name {
        "zerogrep_warm" => DaemonOperation::Warm(WarmRequest {
            target,
            state_dir,
            effort,
        }),
        "zerogrep_smart_query" => DaemonOperation::Ask(AskRequest {
            target,
            state_dir,
            task: text("task"),
            effort,
        }),
        "zerogrep_locate" => DaemonOperation::Locate(LocateRequest {
            target,
            state_dir,
            task: text("task"),
            effort,
            deep: args.boolean("deep").unwrap_or(true),
            precise: args.boolean("precise").unwrap_or(false),
            hydrate: args.boolean("hydrate").unwrap_or(false),
            max_files: args.integer("max_files").map(usize::try_from).transpose()?,
        }),
        "zerogrep_sweep" => DaemonOperation::Sweep(SweepRequest {
            target,
            state_dir,
            effort,
            rule: text("rule"),
            under: args.string("under").map(str::to_owned),
            confirm: args.boolean("confirm").unwrap_or(false),
        }),
        "zerogrep_surgical_brief" => DaemonOperation::Brief(BriefRequest {
            target,
            state_dir,
            task: text("task"),
            effort,
        }),
        "zerogrep_verify_change" => {
            DaemonOperation::Verify(verify_request(target, state_dir, effort, args, session))
        }
        "zerogrep_blast_radius" => DaemonOperation::Blast(BlastRequest {
            target,
            state_dir,
            effort,
            diff_or_plan: text("diff_or_plan"),
        }),
        "zerogrep_check_invariants" => DaemonOperation::Invariants(InvariantsRequest {
            target,
            state_dir,
            effort,
            diff_or_plan: text("diff_or_plan"),
        }),
        "zerogrep_git_archaeology" => DaemonOperation::Archaeology(ArchaeologyRequest {
            target,
            state_dir,
            effort,
            question: text("symbol_or_question"),
        }),
        _ => return Err(eyre::eyre!("unknown analysis tool")),
    })
}

async fn execute_local(
    state: &McpState,
    operation: DaemonOperation,
    cancellation: &CancellationScope,
) -> eyre::Result<DaemonReply> {
    let runtime = &state.runtime;
    let activity = RequestActivityHandle::start(
        Arc::clone(&state.activity_store),
        RequestActivityStart::for_daemon_operation(ActivitySource::Mcp, &operation),
        None,
    );
    let sink = activity.progress_sink();
    let outcome = with_subq_progress_observer(sink, async move {
        Ok::<DaemonReply, eyre::Report>(match operation {
            DaemonOperation::Warm(request) => {
                DaemonReply::Warm(operations::warm(request, runtime, cancellation).await?)
            }
            DaemonOperation::Ask(request) => DaemonReply::Ask(Box::new(
                operations::ask(request, runtime, cancellation).await?,
            )),
            DaemonOperation::Locate(request) => {
                DaemonReply::Locate(operations::locate(request, runtime, cancellation).await?)
            }
            DaemonOperation::Sweep(request) => {
                DaemonReply::Sweep(operations::sweep(request, runtime, cancellation).await?)
            }
            DaemonOperation::Brief(request) => DaemonReply::Brief(Box::new(
                operations::surgical_brief(request, runtime, cancellation).await?,
            )),
            DaemonOperation::Verify(request) => DaemonReply::Brief(Box::new(
                operations::verify_change(request, runtime, cancellation).await?,
            )),
            DaemonOperation::Blast(request) => DaemonReply::Brief(Box::new(
                operations::blast_radius(request, runtime, cancellation).await?,
            )),
            DaemonOperation::Invariants(request) => DaemonReply::Brief(Box::new(
                operations::check_invariants(request, runtime, cancellation).await?,
            )),
            DaemonOperation::Archaeology(request) => DaemonReply::Brief(Box::new(
                operations::git_archaeology(request, runtime, cancellation).await?,
            )),
            _ => return Err(eyre::eyre!("unknown analysis tool")),
        })
    })
    .await;
    match outcome {
        Ok(reply) => {
            activity.finish_ok(RequestCompletionSummary::from_daemon_reply(&reply));
            Ok(reply)
        }
        Err(error) => {
            activity.finish_err(&error, cancellation.is_cancelled());
            Err(error)
        }
    }
}

// Each operation checks the shared login before accessing SubQ. In particular, ask
// can answer a local search without a login, and checks it on a miss.
pub(super) async fn analyze(
    state: &McpState,
    session: &mut SessionRuntime,
    target: SessionTarget,
    name: &str,
    args: &ToolArguments<'_>,
    cancellation: &CancellationScope,
) -> eyre::Result<String> {
    let effort = effort(name, args.string("effort"))?;
    let operation = build_operation(name, target, state.state_dir.clone(), effort, args, session)?;
    let reply = if let Some(client) = state.try_daemon().await? {
        client
            .call(operation, DaemonAuthPolicy::ExistingOnly, cancellation)
            .await?
    } else {
        execute_local(state, operation, cancellation).await?
    };
    match reply {
        DaemonReply::Warm(result) => Ok(render_warm(&result)),
        DaemonReply::Ask(result) => Ok(render_query(&result, session)),
        DaemonReply::Locate(result) => Ok(render_locate(&result)),
        DaemonReply::Sweep(result) => Ok(render_sweep(&result, session)),
        DaemonReply::Brief(report) => Ok(render_brief(&report, session)),
        _ => Err(eyre::eyre!("unexpected daemon reply for {name}")),
    }
}

fn render_query(report: &AskReport, session: &mut SessionRuntime) -> String {
    match report {
        AskReport::Brief(brief) => render_brief(brief, session),
        AskReport::Locate { route, result, .. } => {
            format!("_route: {}_\n\n{}", route.route, render_locate(result))
        }
        AskReport::Sweep { route, result, .. } => {
            format!(
                "_route: {}_\n\n{}",
                route.route,
                render_sweep(result, session)
            )
        }
    }
}

fn render_brief(report: &OmniscientBrief, session: &mut SessionRuntime) -> String {
    // The router falls back to a surgical brief when Savant has no explicit primitive.
    if report.primitive == "surgical_brief"
        || report.route.as_ref().is_some_and(|route| {
            route.route == "savant_ram"
                && matches!(route.primitive.as_deref(), None | Some("surgical_brief"))
        })
    {
        session.last_task = Some(report.task.clone());
    }
    with_context_note(
        report.to_markdown(32_000),
        report.usage.prompt_tokens,
        report.usage.cached_tokens,
        report.usage.cost_usd,
        report
            .cache
            .get("needs_compaction")
            .and_then(Value::as_bool)
            == Some(true),
    )
}

fn render_warm(report: &WarmReport) -> String {
    let status = &report.status;
    let body = format!(
        "## ZeroGrep · warm\n\nWarmed `{}` at delta revision {}.\n\n- prefix_sha256: `{}`\n- prompt_cache_key: `{}`",
        status.session_id.as_str(),
        status.delta_count,
        status.prefix_sha256.as_str(),
        status.prompt_cache_key,
    );
    with_context_note(
        body,
        report.usage.prompt_tokens,
        report.usage.cached_tokens,
        report.cost_usd,
        status.needs_compaction,
    )
}

fn render_locate(report: &LocateReport) -> String {
    let (read, cached) = report
        .savant
        .as_ref()
        .map_or((0, 0), |usage| (usage.prompt_tokens, usage.cached_tokens));
    with_context_note(
        report.to_markdown(),
        report.snap.input_tokens.saturating_add(read),
        cached,
        report.cost_usd,
        false,
    )
}

fn render_sweep(report: &SweepReport, session: &mut SessionRuntime) -> String {
    let body = report.to_markdown(&report.rule, &session.listed_sweeps);
    let rendered = report.rendered_keys(&report.rule, &session.listed_sweeps);
    session.listed_sweeps.extend(rendered);
    with_context_note(
        body,
        report
            .snap
            .input_tokens
            .saturating_add(report.confirm_tokens),
        0,
        report.cost_usd,
        false,
    )
}

#[expect(
    clippy::cast_precision_loss,
    reason = "percentages and compression ratios are approximate display values"
)]
fn with_context_note(
    mut text: String,
    read: usize,
    cached: usize,
    cost: f64,
    compact: bool,
) -> String {
    if read > 0 {
        text.truncate(text.trim_end().len());
        let returned = (text.chars().count() / 4).max(1);
        let ratio = read as f64 / returned as f64;
        let hit = 100.0 * cached as f64 / read as f64;
        let _ = writeln!(
            text,
            "\n\n_Context: read {read} repository tokens ({hit:.1}% cached) → about {returned} tokens ({ratio:.1}× compression) · ${cost:.4}._"
        );
    }
    if compact {
        text.push_str(
            "\n**Large delta history.** Call `zerogrep_session_compact` to rebuild the prefix.\n",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::SessionId;
    use crate::index::FunctionUnit;
    use crate::mcp::tool_registry;
    use crate::operations::SweptFunction;
    use crate::verify::RouteInfo;
    use facet_value::value;

    #[test]
    fn verify_uses_stored_task_only_for_omitted_or_blank_input() -> eyre::Result<()> {
        let mut session = SessionRuntime::new(SessionId::new("sample")?);
        session.last_task = Some("previous".into());
        let tool = tool_registry::lookup("zerogrep_verify_change")?;
        for (args, expected) in [
            (value!({"session_id":"sample"}), "previous"),
            (value!({"session_id":"sample","task":"  "}), "previous"),
            (value!({"session_id":"sample","task":"new"}), "new"),
        ] {
            let request = verify_request(
                SessionTarget::Named(session.session_id.clone()),
                None,
                ReasoningEffort::Low,
                &ToolArguments::parse(tool, &args)?,
                &session,
            );
            assert_eq!(request.task, expected);
        }
        Ok(())
    }

    #[test]
    fn routed_brief_sets_task_and_other_queries_preserve_it() -> eyre::Result<()> {
        let mut session = SessionRuntime::new(SessionId::new("sample")?);
        for (route, primitive, task) in [
            ("savant_ram", Some("surgical_brief"), "change lookup"),
            ("local_rg", None, "lookup"),
            ("savant_ram", Some("blast_radius"), "review lookup"),
        ] {
            let report = AskReport::Brief(Box::new(OmniscientBrief {
                primitive: "smart_query".into(),
                task: task.into(),
                route: Some(RouteInfo {
                    route: route.into(),
                    primitive: primitive.map(str::to_owned),
                    ..Default::default()
                }),
                ..Default::default()
            }));
            render_query(&report, &mut session);
            assert_eq!(session.last_task.as_deref(), Some("change lookup"));
        }
        Ok(())
    }

    fn swept_function(name: &str, score: f64) -> SweptFunction {
        SweptFunction {
            unit: FunctionUnit {
                file: "lib.rs".into(),
                qualname: name.into(),
                start: 1,
                end: 2,
                kind: "function".into(),
                first: 1,
            },
            score,
            first_pass: score,
            conditions: vec![],
            confirmed: None,
            evidence: "sample evidence".into(),
        }
    }

    #[test]
    fn routed_and_direct_sweeps_share_history_only_for_the_same_rule() -> eyre::Result<()> {
        let mut session = SessionRuntime::new(SessionId::new("sample")?);
        let mut report = SweepReport {
            rule: "missing check".into(),
            flagged: vec![swept_function("lookup", 0.9)],
            ..Default::default()
        };
        let query = AskReport::Sweep {
            route: RouteInfo {
                route: "sweep".into(),
                ..Default::default()
            },
            task: "check lookup".into(),
            result: Box::new(report.clone()),
        };
        assert!(render_query(&query, &mut session).contains("sample evidence"));
        assert_eq!(session.listed_sweeps.len(), 1);
        report.rule = "  missing check\n".into();
        let next = render_sweep(&report, &mut session);
        assert!(next.contains("Flagged again"));
        assert!(!next.contains("sample evidence"));
        report.rule = "missing documentation".into();
        let different = render_sweep(&report, &mut session);
        assert!(!different.contains("Flagged again"));
        assert!(different.contains("sample evidence"));
        assert_eq!(session.listed_sweeps.len(), 2);
        Ok(())
    }

    #[test]
    fn sweep_history_leaves_unrendered_near_misses_for_the_next_call() -> eyre::Result<()> {
        let mut session = SessionRuntime::new(SessionId::new("sample")?);
        let report = SweepReport {
            rule: "missing check".into(),
            flagged: vec![swept_function("flagged", 0.9)],
            near: (1..=41)
                .map(|i| swept_function(&format!("lookup_{i}"), 0.3))
                .collect(),
            ..Default::default()
        };
        let first = render_sweep(&report, &mut session);
        assert!(first.contains("lookup_40"));
        assert!(!first.contains("lookup_41"));
        assert_eq!(session.listed_sweeps.len(), 41);
        let next = render_sweep(&report, &mut session);
        assert!(!next.contains("lookup_40"));
        assert!(next.contains("lookup_41"));
        assert_eq!(session.listed_sweeps.len(), 42);
        assert!(!render_sweep(&report, &mut session).contains("Near misses"));
        Ok(())
    }

    #[test]
    fn context_counts_unicode_and_warns_about_compaction() {
        let text = with_context_note("Ω".repeat(40), 100, 75, 0.025, true);
        assert!(text.contains("100 repository tokens (75.0% cached)"));
        assert!(text.contains("10 tokens (10.0× compression)"));
        assert!(text.contains("$0.0250"));
        assert!(text.contains("zerogrep_session_compact"));
        assert_eq!(with_context_note("local".into(), 0, 0, 0.0, false), "local");
    }
}
