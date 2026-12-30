//! Where the main window opens. A Linux desktop places windows itself and tells no app where its
//! tray icon is, so there is only the size to keep.

use super::native::{HWND, POINT};
use super::surface::Rect;
use std::time::{Duration, Instant};

/// What the preview of the bubble would do, which has no place to open here.
#[allow(dead_code)]
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Preview {
    Open,
    Focused,
    Idle,
}

#[derive(Clone, Copy)]
pub(super) enum Foreground {
    Window,
}

pub(super) fn foreground(_window: HWND) -> Foreground {
    Foreground::Window
}

#[derive(Default)]
pub(super) struct Popover {}

impl Popover {
    pub(super) fn enter_tray(&mut self, _window: HWND) {}

    pub(super) fn open_at_tray(&mut self, _window: HWND, _icon: Option<Rect>) {}

    pub(super) fn closes_in(&mut self, _foreground: Foreground, _now: Instant) -> Option<Duration> {
        None
    }

    pub(super) fn is_preview(&self) -> bool {
        false
    }

    pub(super) fn focus_lost(&mut self, _icon: Option<Rect>, _pointer: Option<POINT>) {}

    pub(super) fn hidden_by_this_click(&mut self) -> bool {
        false
    }

    pub(super) fn leave_tray(&mut self, _window: HWND) {}

    pub(super) fn take_maximized(&mut self) -> bool {
        false
    }

    pub(super) fn preview(&mut self, _window: HWND, _bubble: Rect, _floating: bool) -> bool {
        false
    }

    pub(super) fn poll_preview(&mut self, _window: HWND) -> Option<Preview> {
        None
    }

    pub(super) fn end_preview(&mut self, _window: HWND, _keep: bool) -> bool {
        false
    }
}
