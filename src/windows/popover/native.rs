//! What the popover asks Windows itself.

use super::{Foreground, Raise, State};
use crate::windows::dashboard_display_mode::is_dashboard;
use crate::windows::surface::Rect;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsZoomed, SW_HIDE, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

pub(in crate::windows) fn foreground(window: HWND) -> Foreground {
    let foreground = unsafe { GetForegroundWindow() };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(foreground, &mut process) };
    if foreground == window {
        Foreground::Window
    } else if foreground.is_null() {
        Foreground::Nothing
    } else if process == std::process::id() && !is_dashboard(foreground) {
        Foreground::Dialog
    } else {
        Foreground::Other
    }
}

pub(super) fn is_focused(window: HWND) -> bool {
    unsafe { GetForegroundWindow() == window }
}

pub(super) fn is_minimized(window: HWND) -> bool {
    unsafe { IsIconic(window) != 0 }
}

pub(super) fn hide(window: HWND) {
    unsafe { ShowWindow(window, SW_HIDE) };
}

pub(super) fn placement(window: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    (unsafe { GetWindowPlacement(window, &mut placement) } != 0).then_some(placement)
}

/// Whether the window is maximized or returns to that when it is restored.
pub(in crate::windows) fn is_maximized(window: HWND) -> bool {
    unsafe {
        IsZoomed(window) != 0
            || (IsIconic(window) != 0
                && placement(window)
                    .is_some_and(|placement| placement.flags & WPF_RESTORETOMAXIMIZED != 0))
    }
}

/// `ShowWindow` would maximize a minimized window again if it was before.
pub(super) fn change_state(window: HWND, state: State, maximize_later: bool) {
    let command = match state {
        State::Normal => SW_SHOWNOACTIVATE,
        State::Minimized => SW_SHOWMINNOACTIVE,
    };
    if let Some(mut placement) = placement(window) {
        placement.showCmd = command as u32;
        placement.flags = if maximize_later {
            WPF_RESTORETOMAXIMIZED
        } else {
            0
        };
        unsafe { SetWindowPlacement(window, &placement) };
    }
}

pub(super) fn place(window: HWND, raise: Raise, x: i32, y: i32) -> bool {
    let (after, flags) = match raise {
        Raise::No => (null_mut(), SWP_NOZORDER),
        Raise::Show => (HWND_TOPMOST, SWP_SHOWWINDOW),
        Raise::Lower => (HWND_NOTOPMOST, 0),
    };
    let flags = flags | SWP_NOSIZE | SWP_NOACTIVATE;
    unsafe { SetWindowPos(window, after, x, y, 0, 0, flags) != 0 }
}

pub(in crate::windows) fn window_rect(window: HWND) -> Option<Rect> {
    let mut bounds = RECT::default();
    (unsafe { GetWindowRect(window, &mut bounds) } != 0).then(|| Rect::from_native(bounds))
}
