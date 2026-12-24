use cloud_terrastodon_ui_shell::shell_icon::ShellIcon;
use eframe::egui::Color32;
use eframe::egui::Painter;
use eframe::egui::Pos2;
use eframe::egui::Rect;
use eframe::egui::Stroke;
use eframe::egui::StrokeKind;
use eframe::egui::pos2;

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

/// Apply the executable's embedded `main_icon` resource to the native `eframe` window on Windows.
#[cfg(windows)]
pub fn apply_embedded_window_icon(cc: &eframe::CreationContext<'_>) -> eyre::Result<()> {
    use eyre::WrapErr;
    use raw_window_handle::HasWindowHandle;
    use raw_window_handle::RawWindowHandle;
    use std::ffi::c_void;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Foundation::LPARAM;
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::ICON_BIG;
    use windows::Win32::UI::WindowsAndMessaging::ICON_SMALL;
    use windows::Win32::UI::WindowsAndMessaging::IMAGE_ICON;
    use windows::Win32::UI::WindowsAndMessaging::LR_DEFAULTSIZE;
    use windows::Win32::UI::WindowsAndMessaging::LR_SHARED;
    use windows::Win32::UI::WindowsAndMessaging::LoadImageW;
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
    use windows::Win32::UI::WindowsAndMessaging::WM_SETICON;
    use windows::core::w;

    let window = cc
        .window_handle()
        .wrap_err("reading window handle for ZeroGrep window icon")?;
    let RawWindowHandle::Win32(window) = window.as_raw() else {
        eyre::bail!("expected Win32 window handle");
    };
    let hwnd = HWND(window.hwnd.get() as *mut c_void);

    // SAFETY: Null module handle queries the current process image handle.
    let module = unsafe { GetModuleHandleW(None) }
        .wrap_err("querying module handle for embedded main_icon")?;
    // SAFETY: Loads the shared `main_icon` resource declared in `resources/app.rc`.
    let icon = unsafe {
        LoadImageW(
            Some(HINSTANCE(module.0)),
            w!("main_icon"),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
    }
    .wrap_err("loading embedded main_icon resource")?;
    // SAFETY: Sets the large window icon on the live eframe root HWND.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        )
    };
    // SAFETY: Sets the small caption/taskbar icon on the live eframe root HWND.
    let _ = unsafe {
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        )
    };
    Ok(())
}

#[cfg(not(windows))]
pub fn apply_embedded_window_icon(_cc: &eframe::CreationContext<'_>) -> eyre::Result<()> {
    Ok(())
}
