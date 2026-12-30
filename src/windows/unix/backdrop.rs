//! A Linux desktop has no materials to ask for. A window is solid there, or lets through what is
//! behind it.

use super::super::native::HWND;
use super::Surface;

pub(super) fn set_dark(_window: HWND, _dark: bool) {}

pub(super) fn remove_system_backdrop(_window: HWND) -> bool {
    true
}

pub(super) fn dwm_type(_window: HWND) -> Option<i32> {
    None
}

pub(super) fn extend_frame(_window: HWND, _size: i32) -> bool {
    true
}

pub(super) fn show_system_backdrop(_window: HWND, _kind: Surface) -> bool {
    false
}

pub(super) fn accent_api() -> Option<()> {
    None
}

pub(super) fn set_accent(_window: HWND, _call: ()) -> bool {
    false
}

pub(super) fn clear_accent(_window: HWND) -> bool {
    true
}

/// Whether the desktop mixes windows. A transparent one would be black without that.
pub(super) fn system_transparency() -> bool {
    crate::windows::surface::mixes_windows()
}
