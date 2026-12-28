use super::ZeroGrepRoute;
use super::zerogrep_completed_query_details::ZeroGrepCompletedQueryDetails;
use super::zerogrep_completed_query_row::ZeroGrepCompletedQueryRow;
use super::zerogrep_icon::ZeroGrepIcon;
use super::zerogrep_session_row::ZeroGrepSessionRow;
use super::zerogrep_session_row_details::ZeroGrepSessionRowDetails;
use super::zerogrep_workspace_row::ZeroGrepWorkspaceRow;
use super::zerogrep_workspace_row_details::ZeroGrepWorkspaceRowDetails;
use crate::activity::ObservedActiveRequest;
use crate::activity::ProcessLiveness;
use crate::activity::RequestActivityRecord;
use crate::activity::RequestPhase;
use crate::activity::format_compact_bytes;
use crate::daemon::DaemonObservabilitySnapshot;
use crate::daemon::DaemonSessionOverview;
use cloud_terrastodon_ui_shell::reflected_table::ReflectedTable;
use cloud_terrastodon_ui_shell::reflected_table_column::ReflectedTableColumn;
use cloud_terrastodon_ui_shell::reflected_value::ReflectedValue;
use cloud_terrastodon_ui_shell::reflected_value_presentation::ReflectedValuePresentation;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use eframe::egui::Align;
use eframe::egui::Button;
use eframe::egui::Color32;
use eframe::egui::CornerRadius;
use eframe::egui::Frame;
use eframe::egui::Id;
use eframe::egui::Layout;
use eframe::egui::Margin;
use eframe::egui::ProgressBar;
use eframe::egui::RichText;
use eframe::egui::ScrollArea;
use eframe::egui::Stroke;
use eframe::egui::Ui;
use std::collections::HashMap;

/// User interaction returned by a view body to the `ZeroGrepShellApp` host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZeroGrepViewAction {
    Open(ShellTabOpen<ZeroGrepRoute>),
    CancelQuery(u64),
    PruneStaleActivity,
    RefreshNow,
}

/// Render the `Home` overview view.
pub fn show_home(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    ScrollArea::vertical()
        .id_salt("zerogrep-home")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ZeroGrep Daemon");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Refresh").clicked() {
                        action = Some(ZeroGrepViewAction::RefreshNow);
                    }
                });
            });
            ui.weak(format!(
                "v{} ({}) · PID {} · uptime {}",
                snapshot.version.package_version,
                snapshot.version.git_revision,
                snapshot.pid,
                format_duration_ms(snapshot.uptime_ms),
            ));
            ui.add_space(10.0);

            show_home_runtime_card(ui, snapshot);
            ui.add_space(10.0);

            section_card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!(
                        "Active queries ({})",
                        snapshot.live_activity.active.len()
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let link = ui.link("Open Live Activity");
                        if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                            ZeroGrepRoute::Activity
                        }) {
                            action = Some(ZeroGrepViewAction::Open(open));
                        }
                    });
                });
                ui.add_space(4.0);
                if snapshot.live_activity.active.is_empty() {
                    ui.weak("Idle — no in-flight queries.");
                } else {
                    for entry in snapshot.live_activity.active.iter().take(4) {
                        if let Some(next) = show_active_request_card(ui, entry) {
                            action = Some(next);
                        }
                    }
                }
            });
            ui.add_space(10.0);

            if let Some(next) = show_home_sessions_card(ui, snapshot) {
                action = Some(next);
            }
        });
    action
}

fn show_home_runtime_card(ui: &mut Ui, snapshot: &DaemonObservabilitySnapshot) {
    section_card(ui, |ui| {
        ui.strong("Daemon runtime");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let auth_text = if snapshot.logged_in {
                "Authenticated"
            } else {
                "Not logged in"
            };
            let auth_color = if snapshot.logged_in {
                status_ok_color(ui)
            } else {
                ui.visuals().warn_fg_color
            };
            ui.colored_label(auth_color, auth_text);
            ui.separator();
            ui.label(format!("Provider: {:?}", snapshot.credential_provider));
            ui.separator();
            ui.monospace(
                snapshot
                    .endpoint
                    .as_deref()
                    .unwrap_or("loopback endpoint pending"),
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("Savant: {}", snapshot.savant_model));
            ui.separator();
            ui.label(format!("Snap: {}", snapshot.snap_model));
            ui.separator();
            ui.label(format!(
                "Context budget: {} tok · TPM limit: {} · First-token timeout: {}s · Calibration: {:.3}x ({})",
                format_tokens(snapshot.max_context_tokens),
                format_tokens(snapshot.max_input_tpm),
                snapshot.first_token_timeout_secs,
                snapshot.calibration_multiplier,
                snapshot.calibration_source,
            ));
        });
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("Home: {}", snapshot.app_home.display()));
            ui.separator();
            ui.weak(format!("Cache: {}", snapshot.cache_dir.display()));
        });
    });
}

fn show_home_sessions_card(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    section_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.strong(format!(
                "Persisted sessions ({}) · Workspaces ({})",
                snapshot.sessions.len(),
                snapshot.workspaces.len()
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let workspaces_link = ui.link("Workspaces");
                if let Some(open) = ShellTabOpen::from_navigation_response(&workspaces_link, || {
                    ZeroGrepRoute::Workspaces
                }) {
                    action = Some(ZeroGrepViewAction::Open(open));
                }
                ui.separator();
                let sessions_link = ui.link("All sessions");
                if let Some(open) = ShellTabOpen::from_navigation_response(&sessions_link, || {
                    ZeroGrepRoute::Sessions
                }) {
                    action = Some(ZeroGrepViewAction::Open(open));
                }
            });
        });
        ui.add_space(4.0);
        if snapshot.sessions.is_empty() {
            ui.weak("No persisted Repo-RAM sessions found yet.");
        } else {
            for session in snapshot.sessions.iter().take(5) {
                if let Some(next) = show_session_row(ui, session, snapshot.captured_at_unix_ms) {
                    action = Some(next);
                }
            }
        }
    });
    action
}

/// Render the `Live Activity & Diagnostics` view showing cross-process in-flight request cards
/// (daemon, MCP, CLI, CTMP) and a reflected history table of completed, timed-out, cancelled, and
/// failed requests.
pub fn show_activity(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    let activity = &snapshot.live_activity;
    let stale_count = activity.stale_active_count();
    let cadence_label = if activity.active.is_empty() {
        "Auto-refresh 2s (idle)"
    } else {
        "Auto-refresh 500ms (live)"
    };

    ui.horizontal(|ui| {
        ui.heading("Live Activity & Diagnostics");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Refresh").clicked() {
                action = Some(ZeroGrepViewAction::RefreshNow);
            }
            if stale_count > 0 && ui.button(format!("Prune stale ({stale_count})")).clicked() {
                action = Some(ZeroGrepViewAction::PruneStaleActivity);
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak(cadence_label);
        ui.separator();
        ui.weak(format!(
            "First-token budget: {}s",
            snapshot.first_token_timeout_secs
        ));
        ui.separator();
        ui.weak(format!("Telemetry: {}", activity.activity_dir.display()));
    });
    ui.add_space(6.0);

    section_card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("In-flight queries ({})", activity.active.len()));
            if stale_count > 0 {
                ui.separator();
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("{stale_count} stale (PID exited / expired heartbeat)"),
                );
            }
        });
        ui.add_space(4.0);
        if activity.active.is_empty() {
            ui.weak("No active requests running across daemon, MCP, or CLI processes.");
        } else {
            ScrollArea::vertical()
                .id_salt("zerogrep-active-queries")
                .max_height(260.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (idx, entry) in activity.active.iter().enumerate() {
                        if idx > 0 {
                            ui.separator();
                        }
                        if let Some(next) = show_active_request_card(ui, entry) {
                            action = Some(next);
                        }
                    }
                });
        }
    });
    ui.add_space(10.0);

    ui.strong(format!(
        "Recent completed, timed-out & failed requests ({})",
        activity.recent.len()
    ));
    ui.add_space(4.0);
    if activity.recent.is_empty() {
        ui.weak("No recent completed, timed-out, cancelled, or failed requests recorded yet.");
        return action;
    }

    let rows: Vec<ZeroGrepCompletedQueryRow> = activity
        .recent
        .iter()
        .map(ZeroGrepCompletedQueryRow::from_record)
        .collect();
    let columns = recent_query_columns();
    let mut details = ZeroGrepCompletedQueryDetails::new(&activity.recent);
    if let Some(open) = ReflectedTable::new("zerogrep-recent-queries", &columns)
        .without_selection()
        .with_result_count()
        .with_search_hint("Search status, tool, source, route, session, model, target, or error")
        .initially_sorted_by("finished_at")
        .initially_descending()
        .show_explorable_with_details(
            ui,
            &rows,
            |row| Id::new(("zerogrep-recent-query", &row.request_id)),
            &mut HashMap::new(),
            |_| {},
            &mut details,
        )
    {
        action = Some(ZeroGrepViewAction::Open(open));
    }
    action
}

fn recent_query_columns() -> [ReflectedTableColumn<ShellTabOpen<ZeroGrepRoute>>; 18] {
    [
        ReflectedTableColumn::new("Status", "status")
            .with_width(82.0)
            .groupable(),
        ReflectedTableColumn::new("Finished", "finished_at")
            .with_key("finished_delta")
            .with_width(82.0)
            .with_presentation(ReflectedValuePresentation::RelativeTime),
        ReflectedTableColumn::new("Timestamp", "finished_at")
            .with_key("finished_at")
            .with_width(138.0)
            .with_presentation(ReflectedValuePresentation::LocalDateTime),
        ReflectedTableColumn::new("Tool", "tool_name")
            .with_width(110.0)
            .groupable(),
        ReflectedTableColumn::new("Session", "session_id")
            .with_width(112.0)
            .groupable()
            .with_navigation(open_completed_query_session),
        ReflectedTableColumn::new("Duration", "duration").with_width(68.0),
        ReflectedTableColumn::new("Cache", "cached_pct").with_width(64.0),
        ReflectedTableColumn::new("Ratio", "compression").with_width(66.0),
        ReflectedTableColumn::new("Cost", "cost_usd").with_width(66.0),
        ReflectedTableColumn::new("Error / Diagnostic", "error_reason").with_width(196.0),
        ReflectedTableColumn::new("Source", "source")
            .with_width(72.0)
            .groupable()
            .hidden_by_default(),
        ReflectedTableColumn::new("Route", "route")
            .with_width(104.0)
            .groupable()
            .hidden_by_default(),
        ReflectedTableColumn::new("Repo tok", "repo_tokens_read")
            .with_width(92.0)
            .hidden_by_default(),
        ReflectedTableColumn::new("Out tok", "compressed_output_tokens")
            .with_width(88.0)
            .hidden_by_default(),
        ReflectedTableColumn::new("Duration (ms)", "duration_ms")
            .with_width(104.0)
            .hidden_by_default(),
        ReflectedTableColumn::new("Model", "model")
            .with_width(140.0)
            .groupable()
            .hidden_by_default(),
        ReflectedTableColumn::new("Started", "started_at")
            .with_width(156.0)
            .with_presentation(ReflectedValuePresentation::LocalDateTime)
            .hidden_by_default(),
        ReflectedTableColumn::new("Target", "target_summary")
            .with_width(200.0)
            .hidden_by_default(),
    ]
}

/// Render the `Sessions` catalogue view using the shared Facet-reflected table.
pub fn show_sessions(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading("Sessions");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Refresh").clicked() {
                action = Some(ZeroGrepViewAction::RefreshNow);
            }
        });
    });
    ui.add_space(6.0);
    if snapshot.sessions.is_empty() {
        section_card(ui, |ui| {
            ui.weak("No persisted Repo-RAM sessions found in this cache directory.");
        });
        return action;
    }

    let rows: Vec<ZeroGrepSessionRow> = snapshot
        .sessions
        .iter()
        .map(ZeroGrepSessionRow::from_overview)
        .collect();
    let columns = [
        ReflectedTableColumn::new("Session", "session_id")
            .with_width(190.0)
            .with_shell_icon(|_, _| Some(ZeroGrepIcon::Session.into_shell_icon()))
            .with_navigation(open_session_row),
        ReflectedTableColumn::new("Cache", "cache_state")
            .with_width(96.0)
            .groupable(),
        ReflectedTableColumn::new("Health", "health")
            .with_width(136.0)
            .groupable(),
        ReflectedTableColumn::new("Roots", "roots").with_width(200.0),
        ReflectedTableColumn::new("Base tok", "base_tokens").with_width(104.0),
        ReflectedTableColumn::new("Delta tok", "delta_tokens").with_width(104.0),
        ReflectedTableColumn::new("Active", "active_queries").with_width(84.0),
        ReflectedTableColumn::new("Calls", "calls").with_width(84.0),
        ReflectedTableColumn::new("Est cost", "cost_usd").with_width(96.0),
        ReflectedTableColumn::new("Last used", "last_used_at")
            .with_key("last_used_delta")
            .with_width(116.0)
            .with_presentation(ReflectedValuePresentation::RelativeTime),
        ReflectedTableColumn::new("Last used at", "last_used_at")
            .with_key("last_used_at")
            .with_width(156.0)
            .with_presentation(ReflectedValuePresentation::LocalDateTime)
            .hidden_by_default(),
    ];
    let mut details = ZeroGrepSessionRowDetails::new(&snapshot.sessions);
    if let Some(open) = ReflectedTable::new("zerogrep-sessions", &columns)
        .without_selection()
        .with_result_count()
        .with_search_hint("Search sessions, cache state, health, or roots")
        .initially_sorted_by("session_id")
        .show_explorable_with_details(
            ui,
            &rows,
            |row| Id::new(("zerogrep-session", &row.session_id)),
            &mut HashMap::new(),
            |_| {},
            &mut details,
        )
    {
        action = Some(ZeroGrepViewAction::Open(open));
    }
    action
}

/// Render the detail inspector for one persisted session (`ZeroGrepRoute::Session(id)`).
pub fn show_session_detail(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
    session_id: &str,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    let session = snapshot
        .sessions
        .iter()
        .find(|entry| entry.session_id.as_str() == session_id);

    ScrollArea::vertical()
        .id_salt(("zerogrep-session-detail", session_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(format!("Session · {session_id}"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Refresh").clicked() {
                        action = Some(ZeroGrepViewAction::RefreshNow);
                    }
                });
            });
            ui.add_space(8.0);

            let Some(session) = session else {
                section_card(ui, |ui| {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("Session `{session_id}` was not found in persisted or in-memory daemon state."),
                    );
                    let link = ui.link("Return to Sessions");
                    if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                        ZeroGrepRoute::Sessions
                    }) {
                        action = Some(ZeroGrepViewAction::Open(open));
                    }
                });
                return;
            };

            show_session_budget_card(ui, session, snapshot.captured_at_unix_ms);
            ui.add_space(10.0);
            show_session_roots_card(ui, session);
            ui.add_space(10.0);
            if let Some(next) = show_session_activity_card(ui, snapshot, session_id) {
                action = Some(next);
            }
        });
    action
}

fn show_session_budget_card(
    ui: &mut Ui,
    session: &DaemonSessionOverview,
    captured_at_unix_ms: u64,
) {
    section_card(ui, |ui| {
        ui.strong("Cache & token budget");
        ui.add_space(4.0);
        let total_tokens = session.base_tokens.saturating_add(session.delta_tokens);
        #[expect(
            clippy::cast_precision_loss,
            reason = "token budget ratio only needs f32 precision for a progress bar"
        )]
        let ratio = if session.max_tokens > 0 {
            (total_tokens as f32 / session.max_tokens as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ui.add(ProgressBar::new(ratio).text(format!(
            "{} / {} tokens ({} base + {} delta across {} deltas)",
            format_tokens(total_tokens as u64),
            format_tokens(session.max_tokens),
            format_tokens(session.base_tokens as u64),
            format_tokens(session.delta_tokens as u64),
            session.delta_count,
        )));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let warm_label = if session.warmed {
                "Prompt cache warm"
            } else {
                "Cold (needs warm)"
            };
            let warm_color = if session.warmed {
                status_ok_color(ui)
            } else {
                ui.visuals().warn_fg_color
            };
            ui.colored_label(warm_color, warm_label);
            if session.needs_compaction {
                ui.separator();
                ui.colored_label(ui.visuals().warn_fg_color, "Needs compaction");
            }
            if !session.prompt_version_matches {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, "Prompt version mismatch");
            }
            ui.separator();
            ui.label(format!(
                "Calls: {} · Prompt: {} · Cached: {} · Completion: {} · Est cost: ${:.4}",
                session.calls,
                format_tokens(session.prompt_tokens as u64),
                format_tokens(session.cached_tokens as u64),
                format_tokens(session.completion_tokens as u64),
                session.cost_usd,
            ));
        });
        if let Some(key) = &session.prompt_cache_key {
            ui.monospace(format!("prompt_cache_key: {key}"));
        }
        if let Some(sha) = &session.prefix_sha256 {
            ui.weak(format!("prefix_sha256: {sha}"));
        }
        if let Some(last_used) = session.last_used_unix_ms {
            ui.weak(format!(
                "Last used: {}",
                format_age_ms(captured_at_unix_ms.saturating_sub(last_used))
            ));
        }
    });
}

fn show_session_roots_card(ui: &mut Ui, session: &DaemonSessionOverview) {
    section_card(ui, |ui| {
        ui.strong(format!("Workspace roots ({})", session.roots.len()));
        ui.add_space(4.0);
        if session.roots.is_empty() {
            ui.weak("No roots recorded on this session entry.");
        } else {
            for root in &session.roots {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&root.alias);
                    ui.weak(format!("{:?}", root.role));
                    ui.monospace(root.path.display().to_string());
                    if !root.exists_on_disk {
                        ui.colored_label(ui.visuals().error_fg_color, "missing on disk");
                    }
                });
            }
        }
    });
}

fn show_session_activity_card(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
    session_id: &str,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    let session_active: Vec<_> = snapshot
        .live_activity
        .active
        .iter()
        .filter(|entry| {
            entry
                .record
                .session_id
                .as_ref()
                .is_some_and(|id| id.as_str() == session_id)
        })
        .collect();
    let session_recent: Vec<_> = snapshot
        .live_activity
        .recent
        .iter()
        .filter(|record| {
            record
                .session_id
                .as_ref()
                .is_some_and(|id| id.as_str() == session_id)
        })
        .collect();

    section_card(ui, |ui| {
        ui.strong(format!(
            "Session activity ({} active · {} recent)",
            session_active.len(),
            session_recent.len()
        ));
        ui.add_space(4.0);
        if session_active.is_empty() && session_recent.is_empty() {
            ui.weak("No queries recorded for this session yet.");
        }
        for entry in session_active {
            if let Some(next) = show_active_request_card(ui, entry) {
                action = Some(next);
            }
        }
        for record in session_recent {
            if let Some(next) =
                show_completed_request_row(ui, record, snapshot.live_activity.captured_at_unix_ms)
            {
                action = Some(next);
            }
        }
    });
    action
}

/// Render the `Workspaces` catalogue aggregating unique repository roots across sessions.
pub fn show_workspaces(
    ui: &mut Ui,
    snapshot: &DaemonObservabilitySnapshot,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading("Workspaces");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Refresh").clicked() {
                action = Some(ZeroGrepViewAction::RefreshNow);
            }
        });
    });
    ui.add_space(6.0);
    if snapshot.workspaces.is_empty() {
        section_card(ui, |ui| {
            ui.weak("No workspace roots indexed in any persisted session yet.");
        });
        return action;
    }

    let rows: Vec<ZeroGrepWorkspaceRow> = snapshot
        .workspaces
        .iter()
        .map(ZeroGrepWorkspaceRow::from_summary)
        .collect();
    let columns = [
        ReflectedTableColumn::new("Aliases", "aliases")
            .with_width(120.0)
            .with_shell_icon(|_, _| Some(ZeroGrepIcon::Workspaces.into_shell_icon())),
        ReflectedTableColumn::new("Path", "path").with_width(280.0),
        ReflectedTableColumn::new("Status", "disk_status")
            .with_width(96.0)
            .groupable(),
        ReflectedTableColumn::new("Sessions", "sessions")
            .with_width(170.0)
            .with_navigation(open_workspace_primary_session),
        ReflectedTableColumn::new("Session count", "session_count").with_width(108.0),
        ReflectedTableColumn::new("Base tok", "total_base_tokens").with_width(104.0),
    ];
    let mut details = ZeroGrepWorkspaceRowDetails::new(&snapshot.workspaces);
    if let Some(open) = ReflectedTable::new("zerogrep-workspaces", &columns)
        .without_selection()
        .with_result_count()
        .with_search_hint("Search aliases, paths, disk status, or sessions")
        .initially_sorted_by("aliases")
        .show_explorable_with_details(
            ui,
            &rows,
            |row| Id::new(("zerogrep-workspace", &row.path)),
            &mut HashMap::new(),
            |_| {},
            &mut details,
        )
    {
        action = Some(ZeroGrepViewAction::Open(open));
    }
    action
}

fn open_session_row(row: ReflectedValue<'_>) -> Option<ShellTabOpen<ZeroGrepRoute>> {
    let entry = row.get::<ZeroGrepSessionRow>()?;
    Some(ShellTabOpen::Current(ZeroGrepRoute::Session(
        entry.session_id.clone(),
    )))
}

fn open_completed_query_session(row: ReflectedValue<'_>) -> Option<ShellTabOpen<ZeroGrepRoute>> {
    let entry = row.get::<ZeroGrepCompletedQueryRow>()?;
    let session_id = entry.session_id.as_ref()?;
    Some(ShellTabOpen::Current(ZeroGrepRoute::Session(
        session_id.clone(),
    )))
}

fn open_workspace_primary_session(row: ReflectedValue<'_>) -> Option<ShellTabOpen<ZeroGrepRoute>> {
    let entry = row.get::<ZeroGrepWorkspaceRow>()?;
    let session_id = entry.primary_session_id.as_ref()?;
    Some(ShellTabOpen::Current(ZeroGrepRoute::Session(
        session_id.clone(),
    )))
}

#[expect(
    clippy::too_many_lines,
    reason = "Renders one cohesive live active-request card with phase badge, liveness, SSE activity, wait countdown, and streaming metrics"
)]
fn show_active_request_card(
    ui: &mut Ui,
    entry: &ObservedActiveRequest,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    let record = &entry.record;
    let phase_color = if entry.liveness.is_stale() {
        ui.visuals().error_fg_color
    } else {
        match record.phase {
            RequestPhase::Streaming => status_ok_color(ui),
            RequestPhase::WaitingForFirstToken => ui.visuals().warn_fg_color,
            _ => ui.visuals().hyperlink_color,
        }
    };
    let phase_badge = if entry.liveness.is_stale() {
        "STALE"
    } else {
        record.phase.badge()
    };

    ui.horizontal_wrapped(|ui| {
        ui.colored_label(phase_color, RichText::new(phase_badge).strong());
        ui.strong(&record.tool_name);
        if let Some(session_id) = &record.session_id {
            let link = ui.link(session_id.as_str());
            if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                ZeroGrepRoute::Session(session_id.as_str().to_owned())
            }) {
                action = Some(ZeroGrepViewAction::Open(open));
            }
        }
        if let Some(route) = &record.route {
            ui.monospace(route);
        }
        ui.weak(format!("[{} · PID {}]", record.source.label(), record.pid));
        if let Some(model) = &record.model {
            ui.weak(model);
        }
        ui.weak(format!(
            "elapsed {} · attempt {}",
            format_duration_ms(entry.live_elapsed_ms),
            record.attempt
        ));
        if entry.cancellable_in_daemon
            && let Some(daemon_id) = record.daemon_query_id
        {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if record.cancelling {
                    "Cancelling…"
                } else {
                    "Cancel"
                };
                if ui
                    .add_enabled(!record.cancelling, Button::new(label))
                    .clicked()
                {
                    action = Some(ZeroGrepViewAction::CancelQuery(daemon_id));
                }
            });
        }
    });

    ui.horizontal_wrapped(|ui| {
        let liveness_color = match entry.liveness {
            ProcessLiveness::Alive => status_ok_color(ui),
            ProcessLiveness::StalePidExited => ui.visuals().error_fg_color,
            ProcessLiveness::StaleHeartbeatExpired => ui.visuals().warn_fg_color,
        };
        ui.colored_label(liveness_color, entry.liveness_summary());
        ui.separator();
        ui.weak(record.phase.subtitle());
        if let Some(detail) = &record.phase_detail {
            ui.weak(format!("({detail})"));
        }
        if let Some(sse_age_ms) = entry.last_sse_age_ms {
            ui.separator();
            ui.label(format!("SSE {} ago", format_duration_ms(sse_age_ms)));
        } else if matches!(
            record.phase,
            RequestPhase::WaitingForFirstToken | RequestPhase::SendingRequest
        ) {
            ui.separator();
            ui.weak("no SSE bytes yet");
        }
    });

    if !record.target_summary.is_empty() {
        ui.weak(&record.target_summary);
    }

    ui.horizontal_wrapped(|ui| {
        if record.est_input_tokens > 0 {
            ui.label(format!(
                "est input {} tok",
                format_tokens(record.est_input_tokens as u64)
            ));
        }
        if record.chunks_received > 0 || record.bytes_received > 0 {
            ui.label(format!(
                "{} chunks · {}",
                record.chunks_received,
                format_compact_bytes(record.bytes_received)
            ));
        }
        if record.reasoning_chars > 0 || record.content_chars > 0 {
            ui.label(format!(
                "streamed {} reasoning / {} content chars",
                record.reasoning_chars, record.content_chars
            ));
        }
        if let Some(tps) = record.tokens_per_sec
            && tps > 0.0
        {
            ui.label(format!("~{tps:.1} tok/s"));
        }
        if let Some(ttft_ms) = record.ttft_ms {
            ui.label(format!("TTFT {}", format_duration_ms(ttft_ms)));
        }
        if let Some(endpoint) = &record.endpoint {
            ui.weak(endpoint);
        }
    });

    if record.ttft_ms.is_none()
        && let (Some(wait_ms), Some(timeout_ms)) = (
            entry.live_first_token_wait_ms,
            record.first_token_timeout_ms,
        )
        && timeout_ms > 0
    {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "progress bar ratio only requires f32 precision"
        )]
        let wait_ratio = (wait_ms as f64 / timeout_ms as f64).clamp(0.0, 1.0) as f32;
        let remaining_ms = timeout_ms.saturating_sub(wait_ms);
        ui.add(
            ProgressBar::new(wait_ratio)
                .desired_width(340.0)
                .text(format!(
                    "first-token wait: {} / {} ({} left)",
                    format_duration_ms(wait_ms),
                    format_duration_ms(timeout_ms),
                    format_duration_ms(remaining_ms),
                )),
        );
    }

    if let (Some(deadline_ms), Some(remaining_ms)) =
        (record.stall_deadline_ms, record.stall_remaining_ms)
        && deadline_ms > 0
    {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            reason = "progress bar ratio only requires f32 precision"
        )]
        let remaining_ratio = (remaining_ms as f64 / deadline_ms as f64).clamp(0.0, 1.0) as f32;
        #[expect(
            clippy::cast_precision_loss,
            reason = "whole-second stall watchdog display label"
        )]
        let deadline_s = deadline_ms as f64 / 1000.0;
        ui.add(
            ProgressBar::new(remaining_ratio)
                .desired_width(300.0)
                .text(format!(
                    "stall watchdog: {} left of {:.0}s",
                    format_duration_ms(remaining_ms),
                    deadline_s
                )),
        );
    }

    action
}

fn show_completed_request_row(
    ui: &mut Ui,
    record: &RequestActivityRecord,
    captured_at_unix_ms: u64,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let color = match record.phase {
            RequestPhase::Completed => status_ok_color(ui),
            RequestPhase::Cancelled => ui.visuals().warn_fg_color,
            _ => ui.visuals().error_fg_color,
        };
        ui.colored_label(color, RichText::new(record.phase.badge()).strong());
        ui.strong(&record.tool_name);
        ui.weak(format!("[{}]", record.source.label()));
        if let Some(session_id) = &record.session_id {
            let link = ui.link(session_id.as_str());
            if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
                ZeroGrepRoute::Session(session_id.as_str().to_owned())
            }) {
                action = Some(ZeroGrepViewAction::Open(open));
            }
        }
        if let Some(route) = &record.route {
            ui.monospace(route);
        }
        if let Some(model) = &record.model {
            ui.weak(model);
        }
        ui.weak(format!(
            "{} · {}",
            format_duration_ms(record.elapsed_ms),
            format_age_ms(captured_at_unix_ms.saturating_sub(record.recency_unix_ms())),
        ));
        if let Some(read) = record.repo_tokens_read
            && read > 0
        {
            let hit = record
                .cached_pct
                .map_or_else(String::new, |pct| format!(" ({pct:.1}% cached)"));
            let ratio = record
                .compression_ratio
                .map_or_else(String::new, |r| format!(" · {r:.1}×"));
            ui.weak(format!("{} tok{hit}{ratio}", format_tokens(read as u64)));
        }
        if let Some(cost) = record.cost_usd
            && cost > 0.0
        {
            ui.weak(format!("${cost:.4}"));
        }
    });
    if !record.target_summary.is_empty() {
        ui.weak(&record.target_summary);
    }
    if let Some(error_reason) = &record.error_reason {
        ui.colored_label(
            if record.phase == RequestPhase::Cancelled {
                ui.visuals().warn_fg_color
            } else {
                ui.visuals().error_fg_color
            },
            error_reason,
        );
    }
    action
}

fn show_session_row(
    ui: &mut Ui,
    session: &DaemonSessionOverview,
    captured_at_unix_ms: u64,
) -> Option<ZeroGrepViewAction> {
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        let link = ui.link(RichText::new(session.session_id.as_str()).strong());
        if let Some(open) = ShellTabOpen::from_navigation_response(&link, || {
            ZeroGrepRoute::Session(session.session_id.as_str().to_owned())
        }) {
            action = Some(ZeroGrepViewAction::Open(open));
        }
        let cache_badge = if session.warmed { "warm" } else { "cold" };
        let cache_color = if session.warmed {
            status_ok_color(ui)
        } else {
            ui.visuals().warn_fg_color
        };
        ui.colored_label(cache_color, cache_badge);
        if session.active_query_count > 0 {
            ui.colored_label(
                ui.visuals().hyperlink_color,
                format!("{} active", session.active_query_count),
            );
        }
        if session.needs_compaction {
            ui.colored_label(ui.visuals().warn_fg_color, "compact");
        }
        ui.weak(format!(
            "{} base + {} delta ({} deltas) · {} calls",
            format_tokens(session.base_tokens as u64),
            format_tokens(session.delta_tokens as u64),
            session.delta_count,
            session.calls,
        ));
        if let Some(last_used) = session.last_used_unix_ms {
            ui.weak(format_age_ms(captured_at_unix_ms.saturating_sub(last_used)));
        }
    });
    if !session.roots.is_empty() {
        let roots = session
            .roots
            .iter()
            .map(|r| r.alias.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        ui.weak(format!("Roots ({}): {roots}", session.roots.len()));
    }
    action
}

fn section_card(ui: &mut Ui, add_contents: impl FnOnce(&mut Ui)) {
    let visuals = ui.visuals();
    Frame::new()
        .fill(visuals.faint_bg_color)
        .stroke(Stroke::new(
            1.0,
            visuals.widgets.noninteractive.bg_stroke.color,
        ))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 2.0).max(160.0));
            add_contents(ui);
        });
}

fn status_ok_color(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(92, 214, 138)
    } else {
        Color32::from_rgb(20, 125, 62)
    }
}

/// Format an elapsed duration compactly (`420ms`, `12.4s`, `3m 18s`).
#[must_use]
pub fn format_duration_ms(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "sub-minute durations convert to seconds cleanly in f64"
        )]
        let seconds = ms as f64 / 1000.0;
        format!("{seconds:.1}s")
    } else {
        let total_s = ms / 1000;
        let hours = total_s / 3600;
        let minutes = (total_s % 3600) / 60;
        let seconds = total_s % 60;
        if hours > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{minutes}m {seconds}s")
        }
    }
}

pub(super) fn format_age_ms(age_ms: u64) -> String {
    if age_ms < 5_000 {
        "just now".to_owned()
    } else {
        format!("{} ago", format_duration_ms(age_ms))
    }
}

pub(super) fn format_tokens(count: u64) -> String {
    if count >= 1_000_000 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "display formatting of million-scale token counts"
        )]
        let millions = count as f64 / 1_000_000.0;
        format!("{millions:.2}M")
    } else if count >= 1_000 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "display formatting of thousand-scale token counts"
        )]
        let thousands = count as f64 / 1_000.0;
        format!("{thousands:.1}k")
    } else {
        count.to_string()
    }
}
