//! Windows system tray icon and context menu for `teamy-zerogrep daemon serve`.

use super::ZeroGrepRoute;
use std::fmt;
use std::sync::Arc;

/// User command originating from the system tray icon or its context menu.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DaemonTrayCommand {
    Show(Option<ZeroGrepRoute>),
    StopDaemon,
}

/// Callback invoked from the tray thread when the user selects a tray action.
pub type DaemonTrayCallback = Arc<dyn Fn(DaemonTrayCommand) + Send + Sync>;

/// Owns the background Windows system tray icon thread.
pub struct DaemonTray {
    #[cfg(windows)]
    inner: Option<platform::Win32Tray>,
}

impl fmt::Debug for DaemonTray {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DaemonTray")
            .field("active", &self.is_active())
            .finish()
    }
}

impl DaemonTray {
    /// Start the platform system tray icon, invoking `on_command` on clicks and menu actions.
    #[must_use]
    pub fn start(on_command: DaemonTrayCallback) -> Self {
        #[cfg(windows)]
        let inner = platform::Win32Tray::start(on_command);
        #[cfg(not(windows))]
        let _ = on_command;
        Self {
            #[cfg(windows)]
            inner,
        }
    }

    /// Whether the platform tray icon thread is currently active.
    #[must_use]
    pub fn is_active(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.as_ref().is_some_and(platform::Win32Tray::alive)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Remove the tray icon and join the background thread cleanly.
    pub fn shutdown(&mut self) {
        #[cfg(windows)]
        if let Some(mut inner) = self.inner.take() {
            inner.shutdown();
        }
    }
}

impl Drop for DaemonTray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(windows)]
mod platform {
    use super::DaemonTrayCallback;
    use super::DaemonTrayCommand;
    use crate::gui::ZeroGrepRoute;
    use std::ffi::c_void;
    use std::sync::mpsc::SyncSender;
    use std::sync::mpsc::sync_channel;
    use std::thread;
    use std::thread::JoinHandle;
    use tracing::warn;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::NIF_ICON;
    use windows::Win32::UI::Shell::NIF_MESSAGE;
    use windows::Win32::UI::Shell::NIF_TIP;
    use windows::Win32::UI::Shell::NIM_ADD;
    use windows::Win32::UI::Shell::NIM_DELETE;
    use windows::Win32::UI::Shell::NOTIFYICONDATAW;
    use windows::Win32::UI::Shell::Shell_NotifyIconW;
    use windows::Win32::UI::WindowsAndMessaging::AppendMenuW;
    use windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
    use windows::Win32::UI::WindowsAndMessaging::CreatePopupMenu;
    use windows::Win32::UI::WindowsAndMessaging::CreateWindowExW;
    use windows::Win32::UI::WindowsAndMessaging::DefWindowProcW;
    use windows::Win32::UI::WindowsAndMessaging::DestroyMenu;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
    use windows::Win32::UI::WindowsAndMessaging::DispatchMessageW;
    use windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    use windows::Win32::UI::WindowsAndMessaging::GetMessageW;
    use windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW;
    use windows::Win32::UI::WindowsAndMessaging::HICON;
    use windows::Win32::UI::WindowsAndMessaging::IMAGE_ICON;
    use windows::Win32::UI::WindowsAndMessaging::LR_DEFAULTSIZE;
    use windows::Win32::UI::WindowsAndMessaging::LR_SHARED;
    use windows::Win32::UI::WindowsAndMessaging::LoadImageW;
    use windows::Win32::UI::WindowsAndMessaging::MF_SEPARATOR;
    use windows::Win32::UI::WindowsAndMessaging::MF_STRING;
    use windows::Win32::UI::WindowsAndMessaging::MSG;
    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
    use windows::Win32::UI::WindowsAndMessaging::PostQuitMessage;
    use windows::Win32::UI::WindowsAndMessaging::RegisterClassW;
    use windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW;
    use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    use windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW;
    use windows::Win32::UI::WindowsAndMessaging::TPM_LEFTALIGN;
    use windows::Win32::UI::WindowsAndMessaging::TPM_RETURNCMD;
    use windows::Win32::UI::WindowsAndMessaging::TPM_RIGHTBUTTON;
    use windows::Win32::UI::WindowsAndMessaging::TPM_TOPALIGN;
    use windows::Win32::UI::WindowsAndMessaging::TrackPopupMenu;
    use windows::Win32::UI::WindowsAndMessaging::TranslateMessage;
    use windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE;
    use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
    use windows::Win32::UI::WindowsAndMessaging::WM_CREATE;
    use windows::Win32::UI::WindowsAndMessaging::WM_DESTROY;
    use windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDBLCLK;
    use windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP;
    use windows::Win32::UI::WindowsAndMessaging::WM_NCCREATE;
    use windows::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP;
    use windows::Win32::UI::WindowsAndMessaging::WM_USER;
    use windows::Win32::UI::WindowsAndMessaging::WNDCLASSW;
    use windows::Win32::UI::WindowsAndMessaging::WS_OVERLAPPEDWINDOW;
    use windows::core::PCWSTR;
    use windows::core::w;

    const TRAY_ICON_ID: u32 = 1;
    const WM_TRAY_CALLBACK: u32 = WM_USER + 1;
    const CMD_SHOW_HOME: usize = 0x5200;
    const CMD_SHOW_ACTIVITY: usize = 0x5201;
    const CMD_SHOW_SESSIONS: usize = 0x5202;
    const CMD_SHOW_WORKSPACES: usize = 0x5203;
    const CMD_STOP_DAEMON: usize = 0x5204;

    pub(super) struct Win32Tray {
        hwnd_bits: isize,
        thread: Option<JoinHandle<()>>,
    }

    impl Win32Tray {
        pub(super) fn start(on_command: DaemonTrayCallback) -> Option<Self> {
            let (ready_tx, ready_rx) = sync_channel::<Result<isize, String>>(1);
            let thread = thread::Builder::new()
                .name("zerogrep-tray".to_owned())
                .spawn(move || {
                    if let Err(error) = run_tray_loop(on_command, &ready_tx) {
                        let _ = ready_tx.send(Err(error));
                    }
                })
                .ok()?;

            match ready_rx.recv() {
                Ok(Ok(hwnd_bits)) => Some(Self {
                    hwnd_bits,
                    thread: Some(thread),
                }),
                Ok(Err(message)) => {
                    warn!("system tray unavailable: {message}");
                    let _ = thread.join();
                    None
                }
                Err(_) => {
                    let _ = thread.join();
                    None
                }
            }
        }

        pub(super) fn alive(&self) -> bool {
            self.thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
        }

        pub(super) fn shutdown(&mut self) {
            let hwnd = HWND(self.hwnd_bits as *mut c_void);
            // SAFETY: Posting `WM_CLOSE` to our hidden tray window triggers clean destruction.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct TrayState {
        on_command: DaemonTrayCallback,
        taskbar_created_message: u32,
    }

    fn run_tray_loop(
        on_command: DaemonTrayCallback,
        ready_tx: &SyncSender<Result<isize, String>>,
    ) -> Result<(), String> {
        // SAFETY: Querying the current executable module handle has no preconditions.
        let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
        let class_name = w!("teamy_zerogrep_daemon_tray");
        // SAFETY: Registering the standard Explorer taskbar restart broadcast message.
        let taskbar_created_message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let wnd_class = WNDCLASSW {
            lpfnWndProc: Some(tray_wndproc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: class_name,
            ..WNDCLASSW::default()
        };
        // SAFETY: `wnd_class` uses static UTF-16 strings and a valid `WNDPROC`.
        let _atom = unsafe { RegisterClassW(&raw const wnd_class) };

        let state = Box::new(TrayState {
            on_command,
            taskbar_created_message,
        });
        let state_ptr = Box::into_raw(state);

        // SAFETY: Creates a hidden top-level message window owning the system tray icon.
        let hwnd = match unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("Teamy ZeroGrep Daemon Tray"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(HINSTANCE(module.0)),
                Some(state_ptr.cast::<c_void>()),
            )
        } {
            Ok(hwnd) => hwnd,
            Err(error) => {
                // SAFETY: `CreateWindowExW` failed before `WM_NCCREATE` stored `state_ptr`.
                drop(unsafe { Box::from_raw(state_ptr) });
                return Err(error.to_string());
            }
        };

        if let Err(error) = add_tray_icon(hwnd) {
            // SAFETY: Destroy the hidden window if adding the notification icon fails.
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(error);
        }

        let _ = ready_tx.send(Ok(hwnd.0 as isize));

        let mut message = MSG::default();
        loop {
            // SAFETY: Standard Win32 message loop for the hidden tray window.
            let status = unsafe { GetMessageW(&raw mut message, None, 0, 0) };
            if status.0 <= 0 {
                break;
            }
            // SAFETY: Translates key messages for popup menus.
            let _ = unsafe { TranslateMessage(&raw const message) };
            // SAFETY: Dispatches messages to `tray_wndproc`.
            let _ = unsafe { DispatchMessageW(&raw const message) };
        }
        Ok(())
    }

    fn load_tray_icon() -> Result<HICON, String> {
        // SAFETY: Querying the current executable module handle has no preconditions.
        let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
        // SAFETY: Loads the shared `main_icon` resource declared in `resources/app.rc`.
        let handle = unsafe {
            LoadImageW(
                Some(HINSTANCE(module.0)),
                w!("main_icon"),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE | LR_SHARED,
            )
        }
        .map_err(|error| error.to_string())?;
        Ok(HICON(handle.0))
    }

    fn build_notify_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
        let cb_size = u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0);
        let mut data = NOTIFYICONDATAW {
            cbSize: cb_size,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: icon,
            ..NOTIFYICONDATAW::default()
        };
        let tip: Vec<u16> = "Teamy ZeroGrep Daemon"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let len = tip.len().min(data.szTip.len());
        data.szTip[..len].copy_from_slice(&tip[..len]);
        data
    }

    fn add_tray_icon(hwnd: HWND) -> Result<(), String> {
        let icon = load_tray_icon()?;
        let data = build_notify_data(hwnd, icon);
        // SAFETY: Registers the notification icon for `hwnd`.
        unsafe { Shell_NotifyIconW(NIM_ADD, &raw const data) }
            .ok()
            .map_err(|error| error.to_string())
    }

    fn delete_tray_icon(hwnd: HWND) {
        let cb_size = u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0);
        let data = NOTIFYICONDATAW {
            cbSize: cb_size,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            ..NOTIFYICONDATAW::default()
        };
        // SAFETY: Removes our previously added notification icon.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &raw const data) };
    }

    fn show_context_menu(hwnd: HWND) {
        // SAFETY: Creates a popup menu destroyed unconditionally below.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };
        // SAFETY: Appends static UTF-16 menu string to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_SHOW_HOME, w!("Open ZeroGrep Daemon")) };
        // SAFETY: Appends a separator to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
        // SAFETY: Appends static UTF-16 menu string to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_SHOW_ACTIVITY, w!("Activity")) };
        // SAFETY: Appends static UTF-16 menu string to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_SHOW_SESSIONS, w!("Sessions")) };
        // SAFETY: Appends static UTF-16 menu string to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_SHOW_WORKSPACES, w!("Workspaces")) };
        // SAFETY: Appends a separator to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
        // SAFETY: Appends static UTF-16 menu string to the valid popup menu handle.
        let _ = unsafe { AppendMenuW(menu, MF_STRING, CMD_STOP_DAEMON, w!("Stop Daemon")) };
        // SAFETY: Microsoft docs require `SetForegroundWindow` before `TrackPopupMenu`.
        let _ = unsafe { SetForegroundWindow(hwnd) };

        let mut cursor = POINT::default();
        // SAFETY: `cursor` is a valid writable stack `POINT`.
        let _ = unsafe { GetCursorPos(&raw mut cursor) };
        // SAFETY: Displays the popup menu at the cursor and returns the chosen command ID.
        let selection = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_TOPALIGN | TPM_LEFTALIGN | TPM_RETURNCMD,
                cursor.x,
                cursor.y,
                Some(0),
                hwnd,
                None,
            )
        };
        // SAFETY: Destroys the popup menu created above.
        let _ = unsafe { DestroyMenu(menu) };

        if selection.0 == 0 {
            return;
        }
        let Ok(cmd) = usize::try_from(selection.0) else {
            return;
        };
        let command = match cmd {
            CMD_SHOW_HOME => DaemonTrayCommand::Show(None),
            CMD_SHOW_ACTIVITY => DaemonTrayCommand::Show(Some(ZeroGrepRoute::Activity)),
            CMD_SHOW_SESSIONS => DaemonTrayCommand::Show(Some(ZeroGrepRoute::Sessions)),
            CMD_SHOW_WORKSPACES => DaemonTrayCommand::Show(Some(ZeroGrepRoute::Workspaces)),
            CMD_STOP_DAEMON => DaemonTrayCommand::StopDaemon,
            _ => return,
        };
        with_state(hwnd, |state| (state.on_command)(command));
    }

    fn with_state(hwnd: HWND, f: impl FnOnce(&mut TrayState)) {
        // SAFETY: Reads the `TrayState` pointer stored during `WM_NCCREATE`.
        let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if pointer == 0 {
            return;
        }
        // SAFETY: `pointer` is a live `Box<TrayState>` owned by `hwnd` until `WM_DESTROY`.
        let state = unsafe { &mut *(pointer as *mut TrayState) };
        f(state);
    }

    fn taskbar_created_message(hwnd: HWND) -> u32 {
        // SAFETY: Reads the `TrayState` pointer stored during `WM_NCCREATE`.
        let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        if pointer == 0 {
            return 0;
        }
        // SAFETY: `pointer` is a live `Box<TrayState>` owned by `hwnd` until `WM_DESTROY`.
        unsafe { (*(pointer as *const TrayState)).taskbar_created_message }
    }

    unsafe extern "system" fn tray_wndproc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_NCCREATE => {
                // SAFETY: `lparam` points to `CREATESTRUCTW` during `WM_NCCREATE`.
                let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
                // SAFETY: Stores our boxed `TrayState` pointer in `GWLP_USERDATA`.
                let _ = unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize)
                };
                LRESULT(1)
            }
            WM_CREATE => LRESULT(0),
            WM_TRAY_CALLBACK => {
                let event = u32::try_from(lparam.0).unwrap_or(0);
                match event {
                    WM_RBUTTONUP => show_context_menu(hwnd),
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        with_state(hwnd, |state| {
                            (state.on_command)(DaemonTrayCommand::Show(None));
                        });
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                // SAFETY: Destroying the hidden tray window triggers `WM_DESTROY`.
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DESTROY => {
                delete_tray_icon(hwnd);
                // SAFETY: Clears `GWLP_USERDATA` and returns the previously stored pointer.
                let pointer = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                if pointer != 0 {
                    // SAFETY: Reclaims the `Box<TrayState>` allocated in `run_tray_loop`.
                    drop(unsafe { Box::from_raw(pointer as *mut TrayState) });
                }
                // SAFETY: Signals the tray message loop to exit cleanly.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => {
                let recreated = taskbar_created_message(hwnd);
                if recreated != 0 && message == recreated {
                    let _ = add_tray_icon(hwnd);
                    LRESULT(0)
                } else {
                    // SAFETY: Delegates unhandled messages to the default window procedure.
                    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
                }
            }
        }
    }
}
