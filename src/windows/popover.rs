//! Opens the main window above the tray icon or beside the floating bubble.

use super::surface::{Rect, cursor, displays};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
    SW_HIDE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow,
};

const MARGIN: i32 = 4;
const COLLAPSE_DELAY: Duration = Duration::from_millis(200);
/// Focus can bounce through the shell while the tray opens the window.
const FOCUS_GRACE: Duration = Duration::from_millis(250);
/// A tray click takes focus first, so its own click must not reopen the window.
const TRAY_CLICK: Duration = Duration::from_millis(750);

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Preview {
    Open,
    Focused,
    Idle,
}

#[derive(Default)]
pub(super) struct Popover {
    home: Option<(i32, i32)>,
    bubble: Option<Rect>,
    away: Option<Instant>,
    shown: Option<Instant>,
    focused: bool,
    hidden: Option<Instant>,
}

impl Popover {
    /// Moves the hidden window above the tray icon.
    pub(super) fn open_at_tray(&mut self, window: HWND, icon: Option<Rect>) {
        self.shown = Some(Instant::now());
        self.focused = false;
        if let Some(bounds) = window_rect(window) {
            self.home.get_or_insert((bounds.x, bounds.y));
        }
        let icon = icon.unwrap_or_else(|| {
            cursor().map_or_else(Rect::default, |at| Rect {
                x: at.x,
                y: at.y,
                ..Rect::default()
            })
        });
        if let Some(work) = work_area(icon) {
            move_window(window, null_mut(), SWP_NOZORDER, |bounds| {
                above_tray(icon, work, bounds)
            });
        }
    }

    /// Whether another app took the focus from the open tray window.
    pub(super) fn lost_focus(&mut self, window: HWND) -> bool {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground == window {
            self.focused = true;
            return false;
        }
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(foreground, &mut process) };
        let lost = self.focused
            && !foreground.is_null()
            && process != std::process::id()
            && self.shown.is_none_or(|at| at.elapsed() >= FOCUS_GRACE);
        if lost {
            self.hidden = Some(Instant::now());
        }
        lost
    }

    pub(super) fn hidden_by_this_click(&mut self) -> bool {
        self.hidden
            .take()
            .is_some_and(|at| at.elapsed() < TRAY_CLICK)
    }

    /// Puts the window back where it was before the tray-only mode.
    pub(super) fn leave_tray(&mut self, window: HWND) {
        if let Some((x, y)) = self.home.take() {
            place(window, null_mut(), x, y, SWP_NOZORDER);
        }
    }

    /// Shows the hidden window beside the bubble without taking the focus.
    pub(super) fn preview(&mut self, window: HWND, bubble: Rect, floating: bool) -> bool {
        let (Some(bounds), Some(work)) = (window_rect(window), work_area(bubble)) else {
            return false;
        };
        let position = |bounds| beside_bubble(bubble, work, bounds);
        if !move_window(window, HWND_TOPMOST, SWP_SHOWWINDOW, position) {
            return false;
        }
        if !floating {
            // The first call raised it. Leave it on top of the ordinary windows.
            move_window(window, HWND_NOTOPMOST, 0, position);
        }
        self.home = Some((bounds.x, bounds.y));
        self.bubble = Some(bubble);
        self.away = None;
        true
    }

    pub(super) fn poll_preview(&mut self, window: HWND) -> Option<Preview> {
        let bubble = self.bubble?;
        if unsafe { GetForegroundWindow() } == window {
            return Some(Preview::Focused);
        }
        let inside = cursor().is_some_and(|at| {
            bubble.contains(at.x, at.y)
                || window_rect(window).is_some_and(|bounds| bounds.contains(at.x, at.y))
        });
        Some(self.track(inside, Instant::now()))
    }

    fn track(&mut self, inside: bool, now: Instant) -> Preview {
        if inside {
            self.away = None;
        } else if now - *self.away.get_or_insert(now) >= COLLAPSE_DELAY {
            return Preview::Idle;
        }
        Preview::Open
    }

    /// Ends the preview. A focused window stays open where it is.
    pub(super) fn end_preview(&mut self, window: HWND, keep: bool) {
        if self.bubble.take().is_none() {
            return;
        }
        let home = self.home.take();
        if !keep && let Some((x, y)) = home {
            // Winit still considers this window hidden, so hide it directly.
            unsafe { ShowWindow(window, SW_HIDE) };
            place(window, null_mut(), x, y, SWP_NOZORDER);
        }
    }
}

/// Moving to a display with another DPI resizes the window, so the position is
/// worked out again for its new size.
fn move_window(
    window: HWND,
    after: HWND,
    flags: u32,
    position: impl Fn(Rect) -> (i32, i32),
) -> bool {
    let Some(before) = window_rect(window) else {
        return false;
    };
    let (x, y) = position(before);
    let placed = place(window, after, x, y, flags);
    if let Some(moved) = window_rect(window)
        && (moved.width, moved.height) != (before.width, before.height)
    {
        let (x, y) = position(moved);
        place(window, after, x, y, flags);
    }
    placed
}

fn place(window: HWND, after: HWND, x: i32, y: i32, flags: u32) -> bool {
    let flags = flags | SWP_NOSIZE | SWP_NOACTIVATE;
    unsafe { SetWindowPos(window, after, x, y, 0, 0, flags) != 0 }
}

fn window_rect(window: HWND) -> Option<Rect> {
    let mut bounds = RECT::default();
    (unsafe { GetWindowRect(window, &mut bounds) } != 0).then(|| Rect {
        x: bounds.left,
        y: bounds.top,
        width: bounds.right - bounds.left,
        height: bounds.bottom - bounds.top,
    })
}

fn work_area(anchor: Rect) -> Option<Rect> {
    let (x, y) = (anchor.x + anchor.width / 2, anchor.y + anchor.height / 2);
    let displays = displays();
    displays
        .iter()
        .find(|display| display.bounds.contains(x, y))
        .or(displays.first())
        .map(|display| display.work)
}

fn inside(value: i32, start: i32, span: i32, size: i32, margin: i32) -> i32 {
    value.min(start + span - size - margin).max(start + margin)
}

fn above_tray(icon: Rect, work: Rect, window: Rect) -> (i32, i32) {
    let x = icon.x + (icon.width - window.width) / 2;
    let mut y = icon.y - window.height - 8;
    if y < work.y + MARGIN {
        y = icon.y + icon.height + 8;
    }
    (
        inside(x, work.x, work.width, window.width, MARGIN),
        inside(y, work.y, work.height, window.height, MARGIN),
    )
}

/// The window touches the bubble so the pointer can move straight into it.
fn beside_bubble(bubble: Rect, work: Rect, window: Rect) -> (i32, i32) {
    let on_right = bubble.x + bubble.width / 2 > work.x + work.width / 2;
    let x = if on_right {
        bubble.x - window.width
    } else {
        bubble.x + bubble.width
    };
    let y = bubble.y + (bubble.height - window.height) / 2;
    (
        inside(x, work.x, work.width, window.width, 0),
        inside(y, work.y, work.height, window.height, 0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect {
        x: -1920,
        y: 0,
        width: 1920,
        height: 1040,
    };
    const WINDOW: Rect = Rect {
        x: 0,
        y: 0,
        width: 430,
        height: 580,
    };

    #[test]
    fn tray_window_opens_above_the_icon_and_stays_in_the_work_area() {
        let icon = Rect {
            x: -200,
            y: 1048,
            width: 24,
            height: 24,
        };
        assert_eq!(above_tray(icon, WORK, WINDOW), (-434, 456));
        let top = Rect { y: 0, ..icon };
        let below = Rect { y: 40, ..WORK };
        assert_eq!(above_tray(top, below, WINDOW), (-434, 44));
    }

    #[test]
    fn bubble_preview_touches_the_bubble_on_either_side() {
        for (x, expected) in [(-34, -464), (-1920, -1886)] {
            let bubble = Rect {
                x,
                y: 0,
                width: 34,
                height: 34,
            };
            assert_eq!(beside_bubble(bubble, WORK, WINDOW), (expected, 0));
        }
    }

    #[test]
    fn preview_closes_after_the_pointer_stays_away() {
        let mut popover = Popover::default();
        let start = Instant::now();
        assert_eq!(popover.track(false, start), Preview::Open);
        assert_eq!(popover.track(true, start + COLLAPSE_DELAY), Preview::Open);
        let left = start + COLLAPSE_DELAY * 2;
        assert_eq!(popover.track(false, left), Preview::Open);
        assert_eq!(popover.track(false, left + COLLAPSE_DELAY), Preview::Idle);
    }
}
