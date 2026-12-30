//! The frame of a window as Windows sees it: its edges, its title bar, its icon and its corners.

use super::super::dashboard_backdrop;
use super::super::dashboard_display_mode::is_pinned_command;
pub(in crate::windows::chrome) use super::super::surface::taskbar;
use super::{CAPTION_HEIGHT, CONTROLS_WIDTH, CaptionPixels};
use eframe::egui::Context;
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION,
    HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    IsZoomed, LoadImageW, SM_CXICON, SM_CXSMICON, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos, WM_DISPLAYCHANGE,
    WM_DPICHANGED, WM_NCDESTROY, WM_NCHITTEST, WM_SETICON, WM_SETTINGCHANGE, WS_THICKFRAME,
};
use winit::platform::windows::WindowExtWindows;

/// Windows rounds its windows itself.
pub(in crate::windows) fn corners(_ctx: &eframe::egui::Context) -> u8 {
    0
}

/// The icon and the round corners of a window that Windows gives no frame.
pub(in crate::windows) fn decorate(window: HWND) {
    set_icon(window);
    attribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND);
}

/// Windows itself resizes a window at its edges.
pub(in crate::windows) fn edges(_ctx: &Context) {}

/// Returns whether the window is there to change.
pub(super) fn skip_taskbar(frame: &eframe::Frame, hidden: bool) -> bool {
    let window = frame.winit_window();
    window.is_some_and(|window| {
        window.set_skip_taskbar(hidden);
        true
    })
}

pub(super) fn set_caption(window: HWND, caption: CaptionPixels) -> bool {
    // Updating an existing subclass replaces its reference data on this UI thread.
    unsafe { SetWindowSubclass(window, Some(frame_hit_test), 1, caption.pack()) != 0 }
}

fn attribute(window: HWND, name: i32, value: i32) -> bool {
    // The value is a four-byte DWM enum or BOOL for each attribute used here.
    unsafe { DwmSetWindowAttribute(window, name as u32, (&raw const value).cast(), 4) >= 0 }
}

/// Gives a window the icon of the exe, in the sizes for its screen. A window without one shows
/// that of Windows on the taskbar.
pub(in crate::windows) fn set_icon(window: HWND) {
    static ICONS: OnceLock<[isize; 2]> = OnceLock::new();
    // The windows share them until the app ends.
    let icons = ICONS.get_or_init(|| unsafe {
        let (exe, dpi) = (GetModuleHandleW(std::ptr::null()), GetDpiForWindow(window));
        [SM_CXSMICON, SM_CXICON].map(|metric| {
            let size = GetSystemMetricsForDpi(metric, dpi);
            // The number is the one in `build.rs`.
            LoadImageW(exe, 1 as _, IMAGE_ICON, size, size, 0) as isize
        })
    });
    for (kind, icon) in [ICON_SMALL, ICON_BIG].into_iter().zip(icons) {
        unsafe { SendMessageW(window, WM_SETICON, kind as usize, *icon) };
    }
}

pub(super) fn install_frame(window: HWND) {
    // The root window is owned by the current UI thread. Leave winit's own
    // non-client sizing procedure in the chain to keep the client frameless.
    unsafe {
        if SetWindowSubclass(window, Some(frame_hit_test), 1, 0) != 0 {
            let style = GetWindowLongPtrW(window, GWL_STYLE);
            SetWindowLongPtrW(window, GWL_STYLE, style | WS_THICKFRAME as isize);
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

unsafe extern "system" fn frame_hit_test(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass: usize,
    caption: usize,
) -> LRESULT {
    let caption = CaptionPixels::unpack(caption);
    if caption.locked {
        if is_pinned_command(message, wparam) {
            return 0;
        }
        if message == WM_NCHITTEST {
            return HTCLIENT as LRESULT;
        }
    }
    if message == WM_NCHITTEST
        && let Some(region) = hit_region(window, lparam, caption)
    {
        return region as LRESULT;
    }
    // The tray icon also follows the taskbar's colour and scale.
    if matches!(message, WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED) {
        dashboard_backdrop::settings_changed();
    }
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(window, Some(frame_hit_test), subclass) };
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

fn hit_region(window: HWND, cursor: LPARAM, caption: CaptionPixels) -> Option<u32> {
    let (POINT { x, y }, rect) = client_hit_point(window, cursor)?;
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    if unsafe { IsZoomed(window) == 0 }
        && let Some(edge) = resize_hit_region(x, y, rect.right, rect.bottom, dpi)
    {
        return Some(edge);
    }
    let px = |logical| logical * dpi as i32 / 96;
    let controls = if caption.controls == 0 {
        px(CONTROLS_WIDTH as i32 + 15)
    } else {
        i32::from(caption.controls)
    };
    let title_height = if caption.height == 0 {
        px(CAPTION_HEIGHT as i32)
    } else {
        i32::from(caption.height)
    };
    let title = i32::from(caption.mark)..rect.right - controls;
    (y < title_height && title.contains(&x)).then_some(HTCAPTION)
}

pub(in crate::windows) fn client_hit_point(window: HWND, cursor: LPARAM) -> Option<(POINT, RECT)> {
    let mut point = POINT {
        x: cursor as i16 as i32,
        y: (cursor >> 16) as i16 as i32,
    };
    let mut rect = RECT::default();
    // Both coordinates come from the same HWND and use physical Windows pixels.
    if unsafe { ScreenToClient(window, &mut point) == 0 || GetClientRect(window, &mut rect) == 0 } {
        return None;
    }
    let x = point.x;
    let y = point.y;
    if !(0..rect.right).contains(&x) || !(0..rect.bottom).contains(&y) {
        return None;
    }
    Some((point, rect))
}

pub(in crate::windows) fn resize_hit_region(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
) -> Option<u32> {
    let edge = 6 * dpi as i32 / 96;
    let corner = 13 * dpi as i32 / 96;
    let left = x < edge;
    let right = x >= width - edge;
    let top = y < edge;
    let bottom = y >= height - edge;
    if (top && x < corner) || (left && y < corner) {
        Some(HTTOPLEFT)
    } else if (top && x >= width - corner) || (right && y < corner) {
        Some(HTTOPRIGHT)
    } else if (bottom && x < corner) || (left && y >= height - corner) {
        Some(HTBOTTOMLEFT)
    } else if (bottom && x >= width - corner) || (right && y >= height - corner) {
        Some(HTBOTTOMRIGHT)
    } else if top {
        Some(HTTOP)
    } else if bottom {
        Some(HTBOTTOM)
    } else if left {
        Some(HTLEFT)
    } else if right {
        Some(HTRIGHT)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_regions_scale_with_monitor_dpi() {
        for (x, y, expected) in [
            (8, 18, Some(HTTOPLEFT)),
            (891, 18, Some(HTTOPRIGHT)),
            (8, 581, Some(HTBOTTOMLEFT)),
            (891, 581, Some(HTBOTTOMRIGHT)),
            (8, 300, Some(HTLEFT)),
            (891, 300, Some(HTRIGHT)),
            (450, 8, Some(HTTOP)),
            (450, 591, Some(HTBOTTOM)),
            (450, 300, None),
        ] {
            assert_eq!(resize_hit_region(x, y, 900, 600, 144), expected);
        }
        assert_eq!(resize_hit_region(8, 300, 900, 600, 96), None);
        assert_eq!(resize_hit_region(5, 300, 900, 600, 96), Some(HTLEFT));
    }
}
