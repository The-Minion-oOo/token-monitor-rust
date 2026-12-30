//! What the system calls a window and a point.

#[cfg(windows)]
pub(crate) use windows_sys::Win32::Foundation::HWND;

#[cfg(not(windows))]
pub(crate) type HWND = usize;

/// winit does everything with the windows here, so they need no handles of their own.
#[cfg(not(windows))]
pub(super) const WINDOW: HWND = 1;

#[cfg(not(windows))]
#[derive(Clone, Copy, Debug, Default)]
#[allow(clippy::upper_case_acronyms)]
pub(super) struct POINT {
    pub(super) x: i32,
    pub(super) y: i32,
}

/// No window, for a test that draws without one.
#[cfg(all(test, windows))]
pub(super) const NO_WINDOW: HWND = std::ptr::null_mut();
#[cfg(all(test, not(windows)))]
pub(super) const NO_WINDOW: HWND = 0;
