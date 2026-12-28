use super::ZeroGrepRoute;
use super::ZeroGrepUiCommand;
use super::zerogrep_icon::ZeroGrepIcon;
use super::zerogrep_shell_views;
use super::zerogrep_shell_views::ZeroGrepViewAction;
use crate::daemon::DaemonObservabilitySnapshot;
use crate::daemon::DaemonState;
use cloud_terrastodon_ui_shell::cross_window_tab_drag::CrossWindowTabDrag;
use cloud_terrastodon_ui_shell::portal_pane_id::PortalPaneId;
use cloud_terrastodon_ui_shell::portal_shell::PortalShell;
use cloud_terrastodon_ui_shell::portal_shell_host::PortalShellHost;
use cloud_terrastodon_ui_shell::portal_tab_id::PortalTabId;
use cloud_terrastodon_ui_shell::portal_tabs::PortalTabs;
use cloud_terrastodon_ui_shell::portal_typography;
use cloud_terrastodon_ui_shell::portal_window_id::PortalWindowId;
use cloud_terrastodon_ui_shell::shell_icon::ShellIcon;
use cloud_terrastodon_ui_shell::shell_nav_item::ShellNavItem;
use cloud_terrastodon_ui_shell::shell_navigation_tile::navigation_tile;
use cloud_terrastodon_ui_shell::shell_omnibar_resolution::ShellOmnibarResolution;
use cloud_terrastodon_ui_shell::shell_tab_open::ShellTabOpen;
use cloud_terrastodon_ui_shell::win32_window::MIN_WINDOW_INNER_SIZE;
use cloud_terrastodon_ui_shell::window_placement::WindowPlacement;
use cloud_terrastodon_ui_shell::window_placement_tracker::WindowPlacementTracker;
#[cfg(windows)]
use cloud_terrastodon_ui_shell::windows_focus_sync::WindowsFocusSync;
use eframe::App;
use eframe::CreationContext;
use eframe::Frame;
use eframe::egui::Context;
use eframe::egui::RawInput;
use eframe::egui::Ui;
use eframe::egui::ViewportCommand;
use eframe::egui::ViewportId;
use eframe::glow;
use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use std::time::Instant;
use teamy_cancellation::CancellationToken;

const LIVE_POLL_INTERVAL: Duration = Duration::from_millis(500);
const IDLE_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Native `eframe` shell window observing a live in-process `DaemonState` via `cloud_terrastodon_ui_shell`.
pub struct ZeroGrepShellApp {
    state: Arc<DaemonState>,
    shutdown: CancellationToken,
    commands: Receiver<ZeroGrepUiCommand>,
    window_visible: Arc<AtomicBool>,
    tabs: PortalTabs<ZeroGrepRoute>,
    cross_window_drag: Option<CrossWindowTabDrag>,
    snapshot: DaemonObservabilitySnapshot,
    last_activity_revision: u64,
    last_snapshot_at: Instant,
    pending_actions: Vec<ZeroGrepViewAction>,
    window_placement: WindowPlacementTracker,
    #[cfg(windows)]
    windows_focus_sync: WindowsFocusSync,
}

impl fmt::Debug for ZeroGrepShellApp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ZeroGrepShellApp")
            .field("active_route", self.tabs.active())
            .field("active_queries", &self.snapshot.active_queries.len())
            .field("sessions", &self.snapshot.sessions.len())
            .finish_non_exhaustive()
    }
}

impl ZeroGrepShellApp {
    /// Create the shell application bound directly to the running daemon's `DaemonState`.
    #[must_use]
    pub fn new(
        state: Arc<DaemonState>,
        shutdown: CancellationToken,
        commands: Receiver<ZeroGrepUiCommand>,
        window_visible: Arc<AtomicBool>,
        initial_route: Option<ZeroGrepRoute>,
    ) -> Self {
        let mut tabs = PortalTabs::default();
        if let Some(route) = initial_route
            && route != ZeroGrepRoute::Home
        {
            tabs.navigate_current(route);
        }
        let snapshot = state.observability_snapshot_sync();
        let last_activity_revision = state.activity().revision();
        let placement_path = WindowPlacement::path_in(&state.app_home.0);
        Self {
            state,
            shutdown,
            commands,
            window_visible,
            tabs,
            cross_window_drag: None,
            snapshot,
            last_activity_revision,
            last_snapshot_at: Instant::now(),
            pending_actions: Vec::new(),
            window_placement: WindowPlacementTracker::new(placement_path, MIN_WINDOW_INNER_SIZE),
            #[cfg(windows)]
            windows_focus_sync: WindowsFocusSync::default(),
        }
    }

    /// Initialize bundled typography, physical-pixel Win32 window placement, and focus sync.
    pub fn initialize_platform(&mut self, cc: &CreationContext<'_>) {
        cc.egui_ctx
            .set_fonts(portal_typography::build_font_definitions());
        self.window_placement.initialize(cc);
        self.init_windows_focus_sync(cc);
        let repaint_ctx = cc.egui_ctx.clone();
        self.state.activity().set_on_change(Some(Arc::new(move || {
            repaint_ctx.request_repaint();
        })));
    }

    #[cfg(windows)]
    fn init_windows_focus_sync(&mut self, cc: &CreationContext<'_>) {
        self.windows_focus_sync = WindowsFocusSync::from_creation_context(cc);
    }

    #[cfg(not(windows))]
    fn init_windows_focus_sync(&mut self, _cc: &CreationContext<'_>) {}

    /// Force an immediate read-only refresh from `DaemonState`.
    pub fn refresh_snapshot(&mut self) {
        self.snapshot = self.state.observability_snapshot_sync();
        self.last_activity_revision = self.state.activity().revision();
        self.last_snapshot_at = Instant::now();
    }

    fn drain_commands(&mut self, ctx: &Context) {
        while let Ok(command) = self.commands.try_recv() {
            match command {
                ZeroGrepUiCommand::Show { route } => {
                    if let Some(route) = route {
                        self.tabs.navigate_current(route);
                    }
                    self.window_visible.store(true, Ordering::SeqCst);
                    self.refresh_snapshot();
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                }
                ZeroGrepUiCommand::Shutdown => {
                    self.shutdown.request_cancel("daemon UI shutdown");
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                }
            }
        }
    }

    fn handle_close_request(&self, ctx: &Context) {
        let close_requested = ctx.input(|input| input.viewport().close_requested());
        if !close_requested {
            return;
        }
        if self.shutdown.is_cancelled() {
            self.window_visible.store(false, Ordering::SeqCst);
            return;
        }
        // Hide cleanly to the system tray without terminating the resident daemon.
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
        self.window_visible.store(false, Ordering::SeqCst);
    }

    fn apply_pending_actions(&mut self, ui: &mut Ui) {
        let actions = std::mem::take(&mut self.pending_actions);
        for action in actions {
            match action {
                ZeroGrepViewAction::Open(open) => {
                    let _ = self.apply_tab_open(ui, open);
                }
                ZeroGrepViewAction::CancelQuery(id) => {
                    let _ = self.state.cancel_active_query(id);
                    self.refresh_snapshot();
                }
                ZeroGrepViewAction::PruneStaleActivity => {
                    let _ = self.state.prune_stale_activity();
                    self.refresh_snapshot();
                }
                ZeroGrepViewAction::RefreshNow => {
                    self.refresh_snapshot();
                }
            }
        }
    }

    fn sync_snapshot_and_repaint(&mut self, ctx: &Context) {
        let current_rev = self.state.activity().revision();
        let has_active = !self.snapshot.live_activity.active.is_empty();
        let interval = if has_active {
            LIVE_POLL_INTERVAL
        } else {
            IDLE_POLL_INTERVAL
        };
        if current_rev != self.last_activity_revision || self.last_snapshot_at.elapsed() >= interval
        {
            self.refresh_snapshot();
        }
        if self.window_visible.load(Ordering::Relaxed) && !self.shutdown.is_cancelled() {
            ctx.request_repaint_after(interval);
        }
    }
}

impl App for ZeroGrepShellApp {
    fn raw_input_hook(&mut self, ctx: &Context, raw_input: &mut RawInput) {
        #[cfg(windows)]
        self.windows_focus_sync.sync(ctx, raw_input);
        #[cfg(not(windows))]
        let _ = (ctx, raw_input);
    }

    fn logic(&mut self, ctx: &Context, _frame: &mut Frame) {
        self.drain_commands(ctx);
        if self.shutdown.is_cancelled() {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            return;
        }
        self.handle_close_request(ctx);
        self.window_placement.sync_placement(ctx, Instant::now());
        self.sync_snapshot_and_repaint(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut Frame) {
        let ctx = ui.ctx().clone();
        self.window_placement.sync_frame(&ctx, Instant::now());
        PortalShell::draw(self, ui);
        self.apply_pending_actions(ui);
    }

    fn on_exit(&mut self, _gl: Option<&glow::Context>) {
        self.state.activity().set_on_change(None);
        self.window_visible.store(false, Ordering::SeqCst);
        self.window_placement.flush_on_exit();
    }
}

impl PortalShellHost<ZeroGrepRoute> for ZeroGrepShellApp {
    fn tabs(&self) -> &PortalTabs<ZeroGrepRoute> {
        &self.tabs
    }

    fn tabs_mut(&mut self) -> &mut PortalTabs<ZeroGrepRoute> {
        &mut self.tabs
    }

    fn cross_window_drag(&self) -> Option<&CrossWindowTabDrag> {
        self.cross_window_drag.as_ref()
    }

    fn cross_window_drag_mut(&mut self) -> &mut Option<CrossWindowTabDrag> {
        &mut self.cross_window_drag
    }

    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "PortalShellHost trait signature returns &str"
    )]
    fn app_title(&self) -> &str {
        "Teamy ZeroGrep"
    }

    fn route_title<'a>(
        &'a self,
        _tab: Option<PortalTabId>,
        route: &'a ZeroGrepRoute,
    ) -> Cow<'a, str> {
        match route {
            ZeroGrepRoute::Home => Cow::Borrowed("Home"),
            ZeroGrepRoute::Activity => {
                let count = self.snapshot.live_activity.active.len();
                if count == 0 {
                    Cow::Borrowed("Live Activity")
                } else {
                    Cow::Owned(format!("Live Activity ({count})"))
                }
            }
            ZeroGrepRoute::Sessions => Cow::Borrowed("Sessions"),
            ZeroGrepRoute::Session(id) => Cow::Borrowed(id.as_str()),
            ZeroGrepRoute::Workspaces => Cow::Borrowed("Workspaces"),
        }
    }

    fn route_icon(&self, _tab: Option<PortalTabId>, route: &ZeroGrepRoute) -> ShellIcon {
        match route {
            ZeroGrepRoute::Home => ZeroGrepIcon::Home.into_shell_icon(),
            ZeroGrepRoute::Activity => ZeroGrepIcon::Activity.into_shell_icon(),
            ZeroGrepRoute::Sessions => ZeroGrepIcon::Sessions.into_shell_icon(),
            ZeroGrepRoute::Session(_) => ZeroGrepIcon::Session.into_shell_icon(),
            ZeroGrepRoute::Workspaces => ZeroGrepIcon::Workspaces.into_shell_icon(),
        }
    }

    fn route_hierarchy(&self, route: &ZeroGrepRoute) -> Vec<ZeroGrepRoute> {
        route.hierarchy()
    }

    fn history_route(&self) -> Option<ZeroGrepRoute> {
        Some(ZeroGrepRoute::Activity)
    }

    fn route_address(&self, route: &ZeroGrepRoute) -> String {
        route.cli_address()
    }

    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "PortalShellHost trait signature returns &str"
    )]
    fn omnibar_hint(&self) -> &str {
        "Open route or session (home, activity, sessions, workspaces, <session-id>)…"
    }

    fn resolve_omnibar(&mut self, query: &str) -> ShellOmnibarResolution<ZeroGrepRoute> {
        let known: Vec<String> = self
            .snapshot
            .sessions
            .iter()
            .map(|session| session.session_id.as_str().to_owned())
            .collect();
        ZeroGrepRoute::resolve_omnibar(query, &known)
    }

    fn can_refresh(&self, _tab: PortalTabId, _route: &ZeroGrepRoute) -> bool {
        true
    }

    fn refresh(&mut self, _ui: &mut Ui, _tab: PortalTabId, _route: &ZeroGrepRoute) {
        self.refresh_snapshot();
    }

    fn main_nav_items(
        &self,
        _ui: &Ui,
        _window: PortalWindowId,
        pane: PortalPaneId,
    ) -> Vec<ShellNavItem<ZeroGrepRoute>> {
        let active = self
            .tabs
            .iter_in_pane(pane)
            .find_map(|(_, tab, is_active)| is_active.then_some(tab.target()));
        let active_count = self.snapshot.live_activity.active.len();
        let activity_label = if active_count == 0 {
            "Live Activity".to_owned()
        } else {
            format!("Live Activity ({active_count})")
        };
        let sessions_label = if self.snapshot.sessions.is_empty() {
            "Sessions".to_owned()
        } else {
            format!("Sessions ({})", self.snapshot.sessions.len())
        };
        vec![
            ShellNavItem::new(
                "home",
                "Home",
                ZeroGrepIcon::Home.into_shell_icon(),
                ZeroGrepRoute::Home,
                matches!(active, Some(ZeroGrepRoute::Home)),
            ),
            ShellNavItem::new(
                "activity",
                activity_label,
                ZeroGrepIcon::Activity.into_shell_icon(),
                ZeroGrepRoute::Activity,
                matches!(active, Some(ZeroGrepRoute::Activity)),
            ),
            ShellNavItem::new(
                "sessions",
                sessions_label,
                ZeroGrepIcon::Sessions.into_shell_icon(),
                ZeroGrepRoute::Sessions,
                matches!(
                    active,
                    Some(ZeroGrepRoute::Sessions | ZeroGrepRoute::Session(_))
                ),
            ),
            ShellNavItem::new(
                "workspaces",
                "Workspaces",
                ZeroGrepIcon::Workspaces.into_shell_icon(),
                ZeroGrepRoute::Workspaces,
                matches!(active, Some(ZeroGrepRoute::Workspaces)),
            ),
        ]
    }

    fn has_resource_nav(&self, route: &ZeroGrepRoute) -> bool {
        matches!(route, ZeroGrepRoute::Session(_)) && !self.snapshot.sessions.is_empty()
    }

    fn show_resource_nav(
        &mut self,
        ui: &mut Ui,
        _window: PortalWindowId,
        pane: PortalPaneId,
        route: &ZeroGrepRoute,
    ) -> Option<ShellTabOpen<ZeroGrepRoute>> {
        let ZeroGrepRoute::Session(selected_id) = route else {
            return None;
        };
        let show_label = self.tabs.pane_resource_navigation(pane).expanded;
        let mut open = None;
        for session in &self.snapshot.sessions {
            let id = session.session_id.as_str();
            let title = if session.active_query_count > 0 {
                format!("{id} ({})", session.active_query_count)
            } else {
                id.to_owned()
            };
            if let Some(next) = navigation_tile(
                ui,
                &title,
                ZeroGrepIcon::Session.into_shell_icon(),
                id == selected_id,
                show_label,
                || ZeroGrepRoute::Session(id.to_owned()),
            ) {
                open = Some(next);
            }
        }
        open
    }

    fn show_view(
        &mut self,
        ui: &mut Ui,
        _window: PortalWindowId,
        _pane: PortalPaneId,
        _tab: PortalTabId,
        route: &ZeroGrepRoute,
    ) {
        let action = match route {
            ZeroGrepRoute::Home => zerogrep_shell_views::show_home(ui, &self.snapshot),
            ZeroGrepRoute::Activity => zerogrep_shell_views::show_activity(ui, &self.snapshot),
            ZeroGrepRoute::Sessions => zerogrep_shell_views::show_sessions(ui, &self.snapshot),
            ZeroGrepRoute::Session(id) => {
                zerogrep_shell_views::show_session_detail(ui, &self.snapshot, id)
            }
            ZeroGrepRoute::Workspaces => zerogrep_shell_views::show_workspaces(ui, &self.snapshot),
        };
        if let Some(action) = action {
            self.pending_actions.push(action);
        }
    }

    fn show_status_bar_items(
        &mut self,
        ui: &mut Ui,
        _window: PortalWindowId,
        _pane: Option<PortalPaneId>,
    ) {
        let alive_count = self.snapshot.live_activity.alive_active_count();
        let stale_count = self.snapshot.live_activity.stale_active_count();
        let active_text = if alive_count == 0 && stale_count == 0 {
            "Idle".to_owned()
        } else if stale_count == 0 {
            if alive_count == 1 {
                "1 active query".to_owned()
            } else {
                format!("{alive_count} active queries")
            }
        } else {
            format!("{alive_count} active · {stale_count} stale")
        };
        let link = ui.link(active_text);
        if let Some(open) =
            ShellTabOpen::from_navigation_response(&link, || ZeroGrepRoute::Activity)
        {
            self.pending_actions.push(ZeroGrepViewAction::Open(open));
        }
        ui.separator();
        ui.label(if self.snapshot.logged_in {
            "Auth: ready"
        } else {
            "Auth: logged out"
        });
        ui.separator();
        ui.label(format!("{} sessions", self.snapshot.sessions.len()));
        if let Some(endpoint) = &self.snapshot.endpoint {
            ui.separator();
            ui.weak(endpoint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::domain::NamedRoot;
    use crate::domain::RootRole;
    use crate::domain::RootSet;
    use crate::domain::SessionId;
    use crate::packer::PackConfig;
    use crate::paths::AppHome;
    use crate::paths::CacheHome;
    use crate::session::SessionStore;
    use crate::subq::SubqProgressEvent;
    use cloud_terrastodon_ui_shell::portal_split_side::PortalSplitSide;
    use eframe::egui::FullOutput;
    use eframe::egui::Rect;
    use eframe::egui::Shape;
    use eframe::egui::pos2;
    use std::fs;
    use std::sync::mpsc;

    fn texts(output: &FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn render_frame(ctx: &Context, app: &mut ZeroGrepShellApp) -> String {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(1280.0, 800.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            PortalShell::draw(app, ui);
            app.apply_pending_actions(ui);
        });
        let joined = texts(&output).join("\n");
        output.textures_delta.clear();
        joined
    }

    fn seed_demo_state()
    -> eyre::Result<(tempfile::TempDir, Arc<DaemonState>, u64, CancellationToken)> {
        let temp = tempfile::tempdir()?;
        let home = AppHome(temp.path().join("home"));
        let cache = CacheHome(temp.path().join("cache"));
        let repo = temp.path().join("demo-repo");
        fs::create_dir_all(&repo)?;
        fs::write(repo.join("lib.rs"), "pub fn answer() -> u32 { 42 }\n")?;

        let store = SessionStore::new(&cache, None)?;
        let roots = RootSet::new(vec![NamedRoot::parse_cli_spec(
            &format!("demo={}", repo.display()),
            RootRole::Peer,
        )?])?;
        let token = CancellationToken::new();
        let session_id = SessionId::new("demo-session")?;
        token.with_scope(|scope| {
            store.create(
                session_id.clone(),
                PackConfig::new("demo".into(), roots),
                &scope,
            )
        })?;

        let state = Arc::new(DaemonState::new(
            home,
            cache,
            None,
            &AppConfig::default(),
            "test-instance".to_owned(),
        )?);
        state.set_endpoint("127.0.0.1:45123".to_owned());

        let query_token = CancellationToken::new();
        let query_id = state.activity().begin(
            "brief",
            Some(session_id),
            "demo-session · trace routing",
            query_token.clone(),
        );
        state.activity().apply_progress(
            query_id,
            SubqProgressEvent {
                phase: "streaming".to_owned(),
                route: Some("savant_ram".to_owned()),
                phase_detail: Some("receiving streamed tokens".to_owned()),
                model: Some("subq/savant-1.5".to_owned()),
                endpoint: Some("https://api.subq.ai/v1/chat/completions".to_owned()),
                tag: Some("brief".to_owned()),
                attempt: 1,
                received_headers: true,
                sse_activity: true,
                est_input_tokens: 42_000,
                chunks_delta: 6,
                bytes_delta: 2_048,
                reasoning_chars: 300,
                content_chars: 120,
                ttft_s: Some(0.8),
                deadline_s: Some(110.0),
                deadline_at: Some(Instant::now() + Duration::from_secs(95)),
                prompt_tokens: None,
                cached_tokens: None,
                completion_tokens: None,
            },
        );
        Ok((temp, state, query_id, query_token))
    }

    #[test]
    fn shared_shell_renders_all_five_routes_live_activity_cancel_and_omnibar() -> eyre::Result<()> {
        let (_temp, state, query_id, query_token) = seed_demo_state()?;

        let (_tx, rx) = mpsc::channel();
        let visible = Arc::new(AtomicBool::new(true));
        let mut app = ZeroGrepShellApp::new(
            Arc::clone(&state),
            CancellationToken::new(),
            rx,
            visible,
            None,
        );
        let ctx = Context::default();

        // 1. Home
        let home_text = render_frame(&ctx, &mut app);
        assert!(home_text.contains("ZeroGrep Daemon"), "{home_text}");
        assert!(home_text.contains("1 active query"), "{home_text}");
        assert!(home_text.contains("demo-session"), "{home_text}");

        // 2. Activity
        app.tabs_mut().navigate_current(ZeroGrepRoute::Activity);
        let activity_text = render_frame(&ctx, &mut app);
        assert!(
            activity_text.contains("In-flight queries (1)"),
            "{activity_text}"
        );
        assert!(activity_text.contains("streaming"), "{activity_text}");
        assert!(activity_text.contains("stall watchdog"), "{activity_text}");

        // Trigger cancellation through the state hook and confirm completion moves to Recent.
        assert!(state.cancel_active_query(query_id));
        assert!(query_token.is_cancelled());
        state.activity().finish(
            query_id,
            false,
            true,
            Some("cancelled from daemon UI".to_owned()),
        );
        app.refresh_snapshot();
        let after_cancel = render_frame(&ctx, &mut app);
        assert!(after_cancel.contains("CANCELLED"), "{after_cancel}");
        assert!(
            after_cancel.contains("cancelled from daemon UI"),
            "{after_cancel}"
        );
        assert!(after_cancel.contains("Group by · None"), "{after_cancel}");
        assert!(after_cancel.contains("Columns"), "{after_cancel}");
        assert!(after_cancel.contains("Timestamp"), "{after_cancel}");
        assert!(after_cancel.contains("+ Add filter"), "{after_cancel}");
        assert!(
            after_cancel.contains("Showing 1 of 1 entries"),
            "{after_cancel}"
        );

        // Verify Home is at the top of Main Nav and reorderable (no fixed-bottom separator).
        let first_nav = app
            .main_nav_items(
                &eframe::egui::Ui::new(
                    ctx.clone(),
                    eframe::egui::Id::new("nav-check"),
                    eframe::egui::UiBuilder::new(),
                ),
                PortalWindowId::ROOT,
                app.tabs().active_pane(),
            )
            .into_iter()
            .next()
            .expect("main nav should have items");
        assert_eq!(first_nav.key, "home");
        assert!(first_nav.reorderable);

        // 3. Sessions reflected table + Omnibar resolution into Session detail
        app.tabs_mut().navigate_current(ZeroGrepRoute::Sessions);
        let sessions_text = render_frame(&ctx, &mut app);
        assert!(sessions_text.contains("demo-session"), "{sessions_text}");
        assert!(sessions_text.contains("Group by · None"), "{sessions_text}");
        assert!(sessions_text.contains("+ Add filter"), "{sessions_text}");
        assert!(
            sessions_text.contains("Showing 1 of 1 entries"),
            "{sessions_text}"
        );

        assert_eq!(
            app.resolve_omnibar("demo-session"),
            ShellOmnibarResolution::Navigate(ZeroGrepRoute::Session("demo-session".to_owned()))
        );
        app.tabs_mut()
            .navigate_current(ZeroGrepRoute::Session("demo-session".to_owned()));
        let detail_text = render_frame(&ctx, &mut app);
        assert!(
            detail_text.contains("Session · demo-session"),
            "{detail_text}"
        );
        assert!(
            detail_text.contains("Cache & token budget"),
            "{detail_text}"
        );

        // 4. Workspaces reflected table + split pane
        let pane = app.tabs().active_pane();
        app.tabs_mut()
            .open_in_split(ZeroGrepRoute::Workspaces, pane, PortalSplitSide::Right);
        let split_text = render_frame(&ctx, &mut app);
        assert!(split_text.contains("Workspaces"), "{split_text}");
        assert!(split_text.contains("demo-repo"), "{split_text}");
        assert!(split_text.contains("Group by · None"), "{split_text}");
        assert!(split_text.contains("+ Add filter"), "{split_text}");
        Ok(())
    }

    fn seed_external_activity_records(state: &DaemonState) -> eyre::Result<()> {
        use crate::activity::ActivitySource;
        use crate::activity::RequestActivityRecord;
        use crate::activity::RequestPhase;
        use crate::credentials::AuthSessionStore;

        let now_ms = AuthSessionStore::now_unix_ms();

        let mut live_mcp = RequestActivityRecord::new_active(
            "mcp-live-1".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            Some(SessionId::new("teamy-ui-core")?),
            "teamy-ui-core · trace layout",
            now_ms.saturating_sub(42_000),
        );
        live_mcp.phase = RequestPhase::WaitingForFirstToken;
        live_mcp.phase_detail = Some("SSE keepalive while waiting for first token".into());
        live_mcp.route = Some("savant_ram".into());
        live_mcp.model = Some("subq-savant-1.5".into());
        live_mcp.first_token_wait_started_unix_ms = Some(now_ms.saturating_sub(40_000));
        live_mcp.first_token_timeout_ms = Some(300_000);
        live_mcp.last_heartbeat_unix_ms = now_ms.saturating_sub(1_200);
        live_mcp.last_sse_activity_unix_ms = Some(now_ms.saturating_sub(1_500));
        live_mcp.est_input_tokens = 3_060_000;
        live_mcp.bytes_received = 512;
        state.activity_store().write_active(&live_mcp);

        let mut stale_cli = RequestActivityRecord::new_active(
            "cli-stale-1".into(),
            ActivitySource::Cli,
            "warm",
            None,
            "stale-repo",
            now_ms.saturating_sub(90_000),
        );
        stale_cli.pid = 0;
        stale_cli.elapsed_ms = 12_000;
        stale_cli.last_heartbeat_unix_ms = now_ms.saturating_sub(78_000);
        state.activity_store().write_active(&stale_cli);

        let mut ok_rec = RequestActivityRecord::new_active(
            "done-ok-1".into(),
            ActivitySource::Mcp,
            "surgical_brief",
            Some(SessionId::new("teamy-ui-apps")?),
            "teamy-ui-apps · inspect shell",
            now_ms.saturating_sub(200_000),
        );
        ok_rec.phase = RequestPhase::Completed;
        ok_rec.route = Some("savant_ram".into());
        ok_rec.elapsed_ms = 12_400;
        ok_rec.finished_at_unix_ms = Some(now_ms.saturating_sub(187_600));
        ok_rec.repo_tokens_read = Some(200_000);
        ok_rec.cached_tokens = Some(180_000);
        ok_rec.compressed_output_tokens = Some(2_000);
        ok_rec.cost_usd = Some(0.0082);
        ok_rec.recompute_ratios();
        state.activity_store().finish_record(&ok_rec);

        let mut timeout_rec = RequestActivityRecord::new_active(
            "done-timeout-1".into(),
            ActivitySource::Mcp,
            "smart_query",
            Some(SessionId::new("teamy-ui-core")?),
            "teamy-ui-core · analyze core",
            now_ms.saturating_sub(120_000),
        );
        timeout_rec.phase = RequestPhase::TimedOut;
        timeout_rec.route = Some("savant_ram".into());
        timeout_rec.elapsed_ms = 186_400;
        timeout_rec.finished_at_unix_ms = Some(now_ms.saturating_sub(60_000));
        timeout_rec.error_reason =
            Some("Savant opened stream without sending tokens within 180.0s".into());
        state.activity_store().finish_record(&timeout_rec);
        Ok(())
    }

    #[test]
    fn live_activity_view_renders_external_mcp_wait_sse_stale_pid_and_recent_history()
    -> eyre::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AppHome(temp.path().join("home"));
        let cache = CacheHome(temp.path().join("cache"));
        let state = Arc::new(DaemonState::new(
            home,
            cache,
            None,
            &AppConfig::default(),
            "diag-instance".to_owned(),
        )?);
        seed_external_activity_records(&state)?;

        let (_tx, rx) = mpsc::channel();
        let visible = Arc::new(AtomicBool::new(true));
        let mut app = ZeroGrepShellApp::new(
            Arc::clone(&state),
            CancellationToken::new(),
            rx,
            visible,
            Some(ZeroGrepRoute::Activity),
        );
        let ctx = Context::default();

        let text = render_frame(&ctx, &mut app);
        assert!(text.contains("Live Activity & Diagnostics"), "{text}");
        assert!(text.contains("In-flight queries (2)"), "{text}");
        assert!(text.contains("WAIT TTFT"), "{text}");
        assert!(text.contains("surgical_brief"), "{text}");
        assert!(text.contains("first-token wait:"), "{text}");
        assert!(text.contains("SSE "), "{text}");
        assert!(text.contains("Stale (PID exited)"), "{text}");
        assert!(text.contains("Prune stale (1)"), "{text}");
        assert!(text.contains("TIMED OUT"), "{text}");
        assert!(text.contains("90.0%"), "{text}");
        assert!(text.contains("100.0×"), "{text}");
        assert!(text.contains("$0.0082"), "{text}");

        assert_eq!(state.prune_stale_activity(), 1);
        app.refresh_snapshot();
        let after_prune = render_frame(&ctx, &mut app);
        assert!(
            after_prune.contains("In-flight queries (1)"),
            "{after_prune}"
        );
        assert!(!after_prune.contains("Stale (PID exited)"), "{after_prune}");
        Ok(())
    }
}
