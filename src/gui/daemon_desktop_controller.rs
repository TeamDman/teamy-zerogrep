use super::DaemonTray;
use super::DaemonTrayCommand;
use super::ZeroGrepRoute;
use super::ZeroGrepShellApp;
use super::ZeroGrepUiCommand;
use super::zerogrep_icon;
use crate::daemon::DaemonShowReport;
use crate::daemon::DaemonState;
use crate::daemon::DaemonUiHost;
use cloud_terrastodon_ui_shell::win32_window::DEFAULT_WINDOW_INNER_SIZE;
use cloud_terrastodon_ui_shell::win32_window::MIN_WINDOW_INNER_SIZE;
use cloud_terrastodon_ui_shell::win32_window::clear_eframe_persisted_window_geometry;
use eframe::CreationContext;
use eframe::NativeOptions;
use eframe::egui::Context;
#[cfg(windows)]
use eframe::egui::IconData;
use eframe::egui::ViewportBuilder;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::sync::mpsc::Sender;
use std::thread;
use std::thread::JoinHandle;
use teamy_cancellation::CancellationToken;

struct RunningWindow {
    sender: Sender<ZeroGrepUiCommand>,
    ctx: Arc<Mutex<Option<Context>>>,
    main_hwnd_bits: Arc<Mutex<Option<isize>>>,
    thread: Option<JoinHandle<()>>,
}

/// Manages the optional on-demand native `eframe` shell window and Windows system tray icon for a
/// running `daemon serve` process.
///
/// Headless startup does not create a window or initialize OpenGL until either the user clicks the
/// tray icon, runs `teamy-zerogrep daemon show`, or passes `--show`.
pub struct DaemonDesktopController {
    state: Arc<DaemonState>,
    shutdown: CancellationToken,
    window_visible: Arc<AtomicBool>,
    tray_active: Arc<AtomicBool>,
    window: Mutex<Option<RunningWindow>>,
    tray: Mutex<Option<DaemonTray>>,
}

impl fmt::Debug for DaemonDesktopController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonDesktopController")
            .field(
                "window_visible",
                &self.window_visible.load(Ordering::Relaxed),
            )
            .field("tray_active", &self.tray_active.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl DaemonDesktopController {
    #[must_use]
    pub fn new(state: Arc<DaemonState>, shutdown: CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            state,
            shutdown,
            window_visible: Arc::new(AtomicBool::new(false)),
            tray_active: Arc::new(AtomicBool::new(false)),
            window: Mutex::new(None),
            tray: Mutex::new(None),
        })
    }

    /// Start the platform system tray icon if supported (no-op on non-Windows).
    pub fn start_tray(self: &Arc<Self>) {
        let controller = Arc::clone(self);
        let shutdown = self.shutdown.clone();
        let tray = DaemonTray::start(Arc::new(move |command| match command {
            DaemonTrayCommand::Show(route) => {
                let slug = route.map(|r| r.route_slug());
                if let Err(error) = controller.show_window(slug) {
                    tracing::warn!(%error, "failed to open ZeroGrep daemon window from tray");
                }
            }
            DaemonTrayCommand::StopDaemon => {
                shutdown.request_cancel("daemon stop requested from system tray");
            }
        }));
        self.tray_active.store(tray.is_active(), Ordering::SeqCst);
        *self.tray.lock().unwrap_or_else(PoisonError::into_inner) = Some(tray);
    }

    /// Close any open window and remove the tray icon cleanly during daemon shutdown.
    pub fn shutdown(&self) {
        if let Some(mut tray) = self
            .tray
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            tray.shutdown();
        }
        self.tray_active.store(false, Ordering::SeqCst);

        let running = self
            .window
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut running) = running {
            let _ = running.sender.send(ZeroGrepUiCommand::Shutdown);
            if let Some(ctx) = running
                .ctx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                ctx.request_repaint();
            }
            if let Some(handle) = running.thread.take() {
                let _ = handle.join();
            }
        }
        self.window_visible.store(false, Ordering::SeqCst);
    }

    fn spawn_window(&self, initial_route: Option<ZeroGrepRoute>) -> eyre::Result<RunningWindow> {
        let (sender, receiver) = mpsc::channel::<ZeroGrepUiCommand>();
        let ctx_slot = Arc::new(Mutex::new(None::<Context>));
        let ctx_writer = Arc::clone(&ctx_slot);
        let hwnd_slot = Arc::new(Mutex::new(None::<isize>));
        let hwnd_writer = Arc::clone(&hwnd_slot);

        let state = Arc::clone(&self.state);
        let shutdown = self.shutdown.clone();
        let visible = Arc::clone(&self.window_visible);
        visible.store(true, Ordering::SeqCst);

        let persistence_path = state.app_home.0.join("egui_shell_state.ron");
        let thread = thread::Builder::new()
            .name("zerogrep-gui".to_owned())
            .spawn(move || {
                let viewport = ViewportBuilder::default()
                    .with_inner_size(DEFAULT_WINDOW_INNER_SIZE)
                    .with_min_inner_size(MIN_WINDOW_INNER_SIZE)
                    .with_title("Teamy ZeroGrep");
                // Suppress eframe's built-in default icon setter so `apply_embedded_window_icon`
                // keeps the executable's `main_icon` resource from frame 1 without being overwritten.
                #[cfg(windows)]
                let viewport = viewport.with_icon(IconData::default());
                let mut options = NativeOptions {
                    persist_window: false,
                    persistence_path: Some(persistence_path),
                    viewport,
                    window_builder: Some(Box::new(|builder| {
                        clear_eframe_persisted_window_geometry(builder, DEFAULT_WINDOW_INNER_SIZE)
                    })),
                    ..Default::default()
                };
                configure_platform_event_loop(&mut options);

                let run = eframe::run_native(
                    "Teamy ZeroGrep",
                    options,
                    Box::new(move |cc| {
                        if let Err(error) = zerogrep_icon::apply_embedded_window_icon(cc) {
                            tracing::warn!(%error, "could not apply ZeroGrep window icon");
                        }
                        *ctx_writer.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(cc.egui_ctx.clone());
                        record_hwnd_bits(&hwnd_writer, cc);
                        let mut app = ZeroGrepShellApp::new(
                            state,
                            shutdown,
                            receiver,
                            visible,
                            initial_route,
                        );
                        app.initialize_platform(cc);
                        Ok(Box::new(app))
                    }),
                );
                if let Err(error) = run {
                    tracing::warn!(%error, "ZeroGrep daemon shell window exited with error");
                }
            })?;

        Ok(RunningWindow {
            sender,
            ctx: ctx_slot,
            main_hwnd_bits: hwnd_slot,
            thread: Some(thread),
        })
    }
}

impl DaemonUiHost for DaemonDesktopController {
    fn show_window(&self, route: Option<String>) -> eyre::Result<DaemonShowReport> {
        let parsed_route = match route.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                let Some(parsed) = ZeroGrepRoute::parse_route(raw) else {
                    eyre::bail!(
                        "unrecognized route `{raw}`; expected one of: home, activity, sessions, session/<id>, workspaces"
                    );
                };
                Some(parsed)
            }
            _ => None,
        };
        let route_label = parsed_route.as_ref().map(ZeroGrepRoute::route_slug);

        let mut slot = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        let needs_spawn = slot
            .as_ref()
            .is_none_or(|running| running.thread.as_ref().is_none_or(JoinHandle::is_finished));
        if needs_spawn {
            if let Some(mut stale) = slot.take()
                && let Some(handle) = stale.thread.take()
            {
                let _ = handle.join();
            }
            let running = self.spawn_window(parsed_route)?;
            *slot = Some(running);
            return Ok(DaemonShowReport {
                shown: true,
                launched_window: true,
                route: route_label,
                pid: Some(std::process::id()),
                endpoint: self.state.endpoint(),
                note: "Opened Teamy ZeroGrep daemon window.".to_owned(),
            });
        }

        if let Some(running) = slot.as_ref() {
            let _ = running.sender.send(ZeroGrepUiCommand::Show {
                route: parsed_route,
            });
            if let Some(hwnd_bits) = *running
                .main_hwnd_bits
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
            {
                restore_platform_window(hwnd_bits);
            }
            if let Some(ctx) = running
                .ctx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
            {
                ctx.request_repaint();
            }
        }
        self.window_visible.store(true, Ordering::SeqCst);

        Ok(DaemonShowReport {
            shown: true,
            launched_window: false,
            route: route_label,
            pid: Some(std::process::id()),
            endpoint: self.state.endpoint(),
            note: "Restored and focused Teamy ZeroGrep daemon window.".to_owned(),
        })
    }

    fn window_visible(&self) -> bool {
        self.window_visible.load(Ordering::Relaxed)
    }

    fn tray_active(&self) -> bool {
        self.tray_active.load(Ordering::Relaxed)
    }
}

#[cfg(windows)]
fn configure_platform_event_loop(options: &mut NativeOptions) {
    use winit::platform::windows::EventLoopBuilderExtWindows;

    options.event_loop_builder = Some(Box::new(|builder| {
        builder.with_any_thread(true);
    }));
}

#[cfg(not(windows))]
fn configure_platform_event_loop(_options: &mut NativeOptions) {}

fn record_hwnd_bits(slot: &Mutex<Option<isize>>, cc: &CreationContext<'_>) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = extract_hwnd_bits(cc);
}

#[cfg(windows)]
fn extract_hwnd_bits(cc: &CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::HasWindowHandle;
    use raw_window_handle::RawWindowHandle;

    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(window) => Some(window.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
fn extract_hwnd_bits(_cc: &CreationContext<'_>) -> Option<isize> {
    None
}

#[cfg(windows)]
fn restore_platform_window(hwnd_bits: isize) {
    use cloud_terrastodon_ui_shell::win32_window::ensure_window_on_screen;
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::SW_RESTORE;
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    use windows::Win32::UI::WindowsAndMessaging::ShowWindow;

    let hwnd = HWND(hwnd_bits as *mut c_void);
    // SAFETY: Restores the daemon's own live root window handle from hidden/minimized state.
    let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    if let Err(error) = ensure_window_on_screen(hwnd_bits) {
        tracing::warn!(%error, "failed to clamp restored ZeroGrep window onto attached displays");
    }
    // SAFETY: Brings the daemon's own restored root window to the foreground.
    let _ = unsafe { SetForegroundWindow(hwnd) };
}

#[cfg(not(windows))]
fn restore_platform_window(_hwnd_bits: isize) {}
