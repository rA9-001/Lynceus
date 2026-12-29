//! The frame of the window: Windows still moves, resizes and arranges it, but the title bar is
//! drawn here, because the buttons and what there is to say about the picture are in it.

use super::{App, CLASS, Hit, module, procedure, with};
use crate::gfx::colorref;
use std::cell::Cell;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{BOOL, PCWSTR, w},
};

thread_local! {
    /// Where the window was before it filled the screen.
    static BEFORE: Cell<Option<WINDOWPLACEMENT>> = const { Cell::new(None) };
}

pub fn create(app: &App) -> Option<HWND> {
    unsafe {
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(procedure),
            hInstance: module(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            // What a window shows that is being enlarged, before it is drawn.
            hbrBackground: CreateSolidBrush(colorref(app.theme.page)),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Asked before there is a window of this program.
        let other = FindWindowW(CLASS, None).ok();
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            w!("Lynceus"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(module()),
            None,
        )
        .ok()?;
        place(window, app, other);
        Some(window)
    }
}

/// Gives the window the icon that is embedded at build time. Windows takes a while to unpack it,
/// which it can do while the window is made.
pub fn load_icon() -> isize {
    let icon = unsafe { LoadIconW(Some(module()), PCWSTR(1 as _)) };
    icon.map_or(0, |icon| icon.0 as isize)
}

pub fn set_icon(window: HWND, icon: isize) {
    unsafe { SetClassLongPtrW(window, GCLP_HICON, icon) };
}

/// Puts the window where the last one was. If that is off the screen now, Windows moves it.
fn place(window: HWND, app: &App, other: Option<HWND>) {
    let dpi = unsafe { GetDpiForWindow(window) } as i32;
    let screen = screen(window).rcWork;
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let area = match app.settings.window {
        Some([left, top, width, height]) => {
            // Two windows in the same place look like one.
            let shift = if other.is_some() { 28 * dpi / 96 } else { 0 };
            RECT {
                left: left + shift,
                top: top + shift,
                right: left + shift + width,
                bottom: top + shift + height,
            }
        }
        // Three quarters of the screen, in its middle.
        None => {
            let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
            RECT {
                left: width / 8,
                top: height / 8,
                right: width - width / 8,
                bottom: height - height / 8,
            }
        }
    };
    placement.showCmd = SW_HIDE.0 as u32;
    placement.rcNormalPosition = area;
    let _ = unsafe { SetWindowPlacement(window, &placement) };
}

fn screen(window: HWND) -> MONITORINFO {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        let _ = GetMonitorInfoW(monitor, &mut info);
    }
    info
}

fn current(window: HWND) -> WINDOWPLACEMENT {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetWindowPlacement(window, &mut placement) };
    placement
}

/// Position and size when not maximised, and whether the window is.
pub fn placement(window: HWND) -> ([i32; 4], bool) {
    let placement = BEFORE.get().unwrap_or_else(|| current(window));
    let area = placement.rcNormalPosition;
    let maximised = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || placement.flags.contains(WPF_RESTORETOMAXIMIZED);
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    ([area.left, area.top, width, height], maximised)
}

/// Shows the window once it is complete, instead of an empty one that is then filled.
pub fn show(window: HWND) {
    let cloak = |on: bool| {
        let on = BOOL::from(on);
        let _ = unsafe { DwmSetWindowAttribute(window, DWMWA_CLOAK, (&raw const on).cast(), 4) };
    };
    let maximised = with(|app| app.settings.maximized) == Some(true);
    let how = if maximised {
        SW_SHOWMAXIMIZED
    } else {
        SW_SHOWNORMAL
    };
    cloak(true);
    unsafe {
        let _ = ShowWindow(window, how);
        let _ = UpdateWindow(window);
    }
    cloak(false);
}

pub fn is_full() -> bool {
    BEFORE.get().is_some()
}

/// Fills the whole screen, or goes back to how it was before.
pub fn toggle_full(window: HWND) {
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    let border = WS_OVERLAPPEDWINDOW.0 as isize;
    let flags = SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
    unsafe {
        if let Some(before) = BEFORE.take() {
            SetWindowLongPtrW(window, GWL_STYLE, style | border);
            let _ = SetWindowPlacement(window, &before);
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
            let _ = SetWindowPos(window, None, 0, 0, 0, 0, flags | keep);
        } else {
            BEFORE.set(Some(current(window)));
            SetWindowLongPtrW(window, GWL_STYLE, style & !border);
            let r = screen(window).rcMonitor;
            let (width, height) = (r.right - r.left, r.bottom - r.top);
            let _ = SetWindowPos(window, Some(HWND_TOP), r.left, r.top, width, height, flags);
        }
    }
}

/// Takes the title bar away from Windows and leaves the borders to it.
pub fn client_area(window: HWND, lparam: LPARAM) -> LRESULT {
    if is_full() {
        return LRESULT(0);
    }
    unsafe {
        let area = &mut (*(lparam.0 as *mut NCCALCSIZE_PARAMS)).rgrc[0];
        let top = area.top;
        DefWindowProcW(window, WM_NCCALCSIZE, WPARAM(1), lparam);
        area.top = top;
        // A maximised window is larger than the screen by its borders.
        if IsZoomed(window).as_bool() {
            area.top += border(window);
        }
        LRESULT(0)
    }
}

fn border(window: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(window);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

pub fn hit_test(window: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let client = LRESULT(HTCLIENT as isize);
    if is_full() {
        return client;
    }
    let result = unsafe { DefWindowProcW(window, WM_NCHITTEST, wparam, lparam) };
    if result != client {
        return result;
    }
    let mut point = POINT {
        x: lparam.0 as i16 as i32,
        y: (lparam.0 >> 16) as i16 as i32,
    };
    let zoomed = unsafe {
        let _ = ScreenToClient(window, &mut point);
        IsZoomed(window).as_bool()
    };
    // The upper border went away together with the title bar.
    if !zoomed && point.y < border(window) / 2 {
        return LRESULT(HTTOP as isize);
    }
    let hit = with(|app| app.hit(point.x, point.y)).flatten();
    LRESULT(match hit {
        Some(Hit::Title) => HTCAPTION,
        Some(Hit::Maximise) => HTMAXBUTTON,
        _ => HTCLIENT,
    } as isize)
}

pub fn toggle_maximised(window: HWND) {
    unsafe {
        let zoomed = IsZoomed(window).as_bool();
        let _ = ShowWindow(window, if zoomed { SW_RESTORE } else { SW_MAXIMIZE });
    }
}
