//! What the system calls a window and a point.

#[cfg(windows)]
pub(crate) use windows_sys::Win32::Foundation::HWND;
#[cfg(windows)]
pub(super) use windows_sys::Win32::Foundation::POINT;

#[cfg(not(windows))]
pub(crate) type HWND = usize;

#[cfg(windows)]
pub(super) fn handle(raw: raw_window_handle::RawWindowHandle) -> Option<HWND> {
    match raw {
        raw_window_handle::RawWindowHandle::Win32(raw) => Some(raw.hwnd.get() as HWND),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
#[path = "mac/native.rs"]
mod appkit;
#[cfg(target_os = "macos")]
pub(super) use appkit::{handle, handle_of, titled, window};

/// winit does everything with the windows here, so they need no handles of their own.
#[cfg(target_os = "linux")]
pub(super) fn handle(raw: raw_window_handle::RawWindowHandle) -> Option<HWND> {
    use raw_window_handle::RawWindowHandle::{Wayland, Xcb, Xlib};
    matches!(raw, Wayland(_) | Xcb(_) | Xlib(_)).then_some(1)
}

#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default)]
#[allow(clippy::upper_case_acronyms)]
pub(super) struct POINT {
    pub(super) x: i32,
    pub(super) y: i32,
}

#[cfg(windows)]
pub(super) const NO_WINDOW: HWND = std::ptr::null_mut();
#[cfg(not(windows))]
pub(super) const NO_WINDOW: HWND = 0;
