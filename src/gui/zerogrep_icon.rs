use cloud_terrastodon_ui_shell::shell_icon::ShellIcon;
use eframe::egui::Color32;
use eframe::egui::Painter;
use eframe::egui::Pos2;
use eframe::egui::Rect;
use eframe::egui::Stroke;
use eframe::egui::StrokeKind;
use eframe::egui::pos2;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::HICON;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SYSTEM_METRICS_INDEX;

/// Vector icon constructors rendered via `cloud_terrastodon_ui_shell::ShellIcon::Vector`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZeroGrepIcon {
    Home,
    Activity,
    Sessions,
    Session,
    Workspaces,
}

impl ZeroGrepIcon {
    #[must_use]
    pub fn into_shell_icon(self) -> ShellIcon {
        match self {
            Self::Home => ShellIcon::from_vector(paint_home),
            Self::Activity => ShellIcon::from_vector(paint_activity),
            Self::Sessions => ShellIcon::from_vector(paint_sessions),
            Self::Session => ShellIcon::from_vector(paint_session),
            Self::Workspaces => ShellIcon::from_vector(paint_workspaces),
        }
    }
}

fn pt(rect: Rect, nx: f32, ny: f32) -> Pos2 {
    pos2(
        rect.left() + rect.width() * nx,
        rect.top() + rect.height() * ny,
    )
}

fn stroke_width(rect: Rect) -> f32 {
    (rect.width().min(rect.height()) * 0.11).clamp(1.2, 2.2)
}

fn paint_home(painter: &Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(stroke_width(rect), color);
    painter.line_segment([pt(rect, 0.14, 0.50), pt(rect, 0.50, 0.16)], s);
    painter.line_segment([pt(rect, 0.50, 0.16), pt(rect, 0.86, 0.50)], s);
    painter.line_segment([pt(rect, 0.24, 0.44), pt(rect, 0.24, 0.84)], s);
    painter.line_segment([pt(rect, 0.76, 0.44), pt(rect, 0.76, 0.84)], s);
    painter.line_segment([pt(rect, 0.24, 0.84), pt(rect, 0.76, 0.84)], s);
}

fn paint_activity(painter: &Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(stroke_width(rect), color);
    let points = [
        pt(rect, 0.10, 0.54),
        pt(rect, 0.28, 0.54),
        pt(rect, 0.40, 0.22),
        pt(rect, 0.58, 0.82),
        pt(rect, 0.72, 0.44),
        pt(rect, 0.90, 0.44),
    ];
    for pair in points.windows(2) {
        painter.line_segment([pair[0], pair[1]], s);
    }
}

fn paint_sessions(painter: &Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(stroke_width(rect), color);
    for row in [0.24_f32, 0.50, 0.76] {
        painter.line_segment([pt(rect, 0.16, row), pt(rect, 0.84, row)], s);
    }
}

fn paint_session(painter: &Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(stroke_width(rect), color);
    let box_rect = Rect::from_min_max(pt(rect, 0.18, 0.18), pt(rect, 0.82, 0.82));
    painter.rect_stroke(box_rect, 2.5, s, StrokeKind::Inside);
    painter.line_segment([pt(rect, 0.30, 0.42), pt(rect, 0.70, 0.42)], s);
    painter.line_segment([pt(rect, 0.30, 0.62), pt(rect, 0.58, 0.62)], s);
}

fn paint_workspaces(painter: &Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(stroke_width(rect), color);
    let points = [
        pt(rect, 0.14, 0.30),
        pt(rect, 0.42, 0.30),
        pt(rect, 0.50, 0.40),
        pt(rect, 0.86, 0.40),
        pt(rect, 0.86, 0.78),
        pt(rect, 0.14, 0.78),
        pt(rect, 0.14, 0.30),
    ];
    for pair in points.windows(2) {
        painter.line_segment([pair[0], pair[1]], s);
    }
}

/// Load the executable's shared `main_icon` PE resource at exact Win32 system metrics.
///
/// The returned `HICON` uses `LR_SHARED` and remains owned by Windows for the module lifetime;
/// callers must not pass it to `DestroyIcon`.
///
/// # Errors
/// Returns an error if the current module handle or embedded `main_icon` resource cannot be loaded.
#[cfg(windows)]
pub fn load_embedded_icon_metric(
    width_metric: SYSTEM_METRICS_INDEX,
    height_metric: SYSTEM_METRICS_INDEX,
) -> eyre::Result<HICON> {
    use eyre::WrapErr;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::GetSystemMetrics;
    use windows::Win32::UI::WindowsAndMessaging::IMAGE_ICON;
    use windows::Win32::UI::WindowsAndMessaging::LR_SHARED;
    use windows::Win32::UI::WindowsAndMessaging::LoadImageW;
    use windows::core::w;

    // SAFETY: Null module handle queries the current process image handle.
    let module = unsafe { GetModuleHandleW(None) }
        .wrap_err("querying module handle for embedded main_icon")?;
    // SAFETY: `GetSystemMetrics` reads immutable Win32 icon dimensions.
    let width = unsafe { GetSystemMetrics(width_metric) };
    // SAFETY: `GetSystemMetrics` reads immutable Win32 icon dimensions.
    let height = unsafe { GetSystemMetrics(height_metric) };
    // SAFETY: Loads the shared `main_icon` resource declared in `resources/app.rc` at exact metrics.
    let handle = unsafe {
        LoadImageW(
            Some(HINSTANCE(module.0)),
            w!("main_icon"),
            IMAGE_ICON,
            width,
            height,
            LR_SHARED,
        )
    }
    .wrap_err("loading embedded main_icon resource")?;
    Ok(HICON(handle.0))
}

/// Apply the executable's embedded `main_icon` resource to both `ICON_BIG` and `ICON_SMALL`
/// on the native `eframe` window on Windows.
///
/// # Errors
/// Returns an error if the Win32 window handle or embedded icon resource cannot be loaded.
#[cfg(windows)]
pub fn apply_embedded_window_icon(cc: &eframe::CreationContext<'_>) -> eyre::Result<()> {
    use eyre::WrapErr;
    use raw_window_handle::HasWindowHandle;
    use raw_window_handle::RawWindowHandle;
    use std::ffi::c_void;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::ICON_BIG;
    use windows::Win32::UI::WindowsAndMessaging::ICON_SMALL;
    use windows::Win32::UI::WindowsAndMessaging::SM_CXICON;
    use windows::Win32::UI::WindowsAndMessaging::SM_CXSMICON;
    use windows::Win32::UI::WindowsAndMessaging::SM_CYICON;
    use windows::Win32::UI::WindowsAndMessaging::SM_CYSMICON;
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
    use windows::Win32::UI::WindowsAndMessaging::WM_SETICON;

    let window = cc
        .window_handle()
        .wrap_err("reading window handle for ZeroGrep window icon")?;
    let RawWindowHandle::Win32(window) = window.as_raw() else {
        eyre::bail!("expected Win32 window handle");
    };
    let hwnd = HWND(window.hwnd.get() as *mut c_void);

    let big = load_embedded_icon_metric(SM_CXICON, SM_CYICON)?;
    let small = load_embedded_icon_metric(SM_CXSMICON, SM_CYSMICON)?;

    // SAFETY: Sets the large taskbar/Alt+Tab icon on the live eframe root HWND.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(big.0 as isize)),
        )
    };
    // SAFETY: Sets the small title-bar icon on the live eframe root HWND.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(small.0 as isize)),
        )
    };
    Ok(())
}

#[cfg(not(windows))]
pub fn apply_embedded_window_icon(_cc: &eframe::CreationContext<'_>) -> eyre::Result<()> {
    Ok(())
}
