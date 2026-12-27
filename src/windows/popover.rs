//! Opens the main window above the tray icon or beside the floating bubble.

use super::dashboard_display_mode::is_dashboard;
use super::surface::{Rect, cursor, displays};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsZoomed, SHOW_WINDOW_CMD, SW_HIDE, SW_SHOWMINNOACTIVE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetWindowPlacement, SetWindowPos, ShowWindow, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
};

const MARGIN: i32 = 4;
const COLLAPSE_DELAY: Duration = Duration::from_millis(200);
/// Focus can bounce through the shell while the tray opens the window.
const FOCUS_GRACE: Duration = Duration::from_millis(250);
/// Windows briefly reports no focused window during a switch.
const FOCUS_SWITCH: Duration = Duration::from_millis(50);
/// A tray click takes focus first, so its own click must not reopen the window.
const TRAY_CLICK: Duration = Duration::from_millis(750);

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Preview {
    Open,
    Focused,
    Idle,
}

#[derive(Clone, Copy)]
pub(super) enum Foreground {
    Window,
    /// A dialog of this app, such as the file picker.
    Dialog,
    Nothing,
    Other,
}

pub(super) fn foreground(window: HWND) -> Foreground {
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

struct Peek {
    bubble: Rect,
    minimized: bool,
    maximized: bool,
}

#[derive(Default)]
pub(super) struct Popover {
    home: Option<(i32, i32)>,
    /// The window was maximized before. It is again once it opens normally.
    maximized: bool,
    peek: Option<Peek>,
    away: Option<Instant>,
    shown: Option<Instant>,
    focused: bool,
    hidden: Option<Instant>,
}

impl Popover {
    pub(super) fn enter_tray(&mut self, window: HWND) {
        self.maximized |= is_maximized(window);
    }

    /// Moves the hidden window above the tray icon.
    pub(super) fn open_at_tray(&mut self, window: HWND, icon: Option<Rect>) {
        self.shown = Some(Instant::now());
        self.focused = false;
        self.away = None;
        if let Some(bounds) = restore(window) {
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

    /// How long until the open tray window closes because it lost the focus.
    pub(super) fn closes_in(&mut self, foreground: Foreground, now: Instant) -> Option<Duration> {
        match foreground {
            Foreground::Window => {
                self.focused = true;
                self.away = None;
                None
            }
            Foreground::Dialog => None,
            _ if !self.focused => None,
            Foreground::Nothing => {
                let since = *self.away.get_or_insert(now);
                Some((since + FOCUS_SWITCH).saturating_duration_since(now))
            }
            Foreground::Other => Some(self.shown.map_or(Duration::ZERO, |shown| {
                (shown + FOCUS_GRACE).saturating_duration_since(now)
            })),
        }
    }

    /// Whether the window shows beside the bubble.
    pub(super) fn is_preview(&self) -> bool {
        self.peek.is_some()
    }

    /// Remembers a focus loss that a press on the tray icon caused.
    pub(super) fn focus_lost(&mut self, icon: Option<Rect>, pointer: Option<POINT>) {
        self.hidden = icon
            .zip(pointer)
            .filter(|(icon, at)| icon.contains(at.x, at.y))
            .map(|_| Instant::now());
    }

    pub(super) fn hidden_by_this_click(&mut self) -> bool {
        self.hidden
            .take()
            .is_some_and(|at| at.elapsed() < TRAY_CLICK)
    }

    /// Puts the window back where it was before the tray-only mode.
    pub(super) fn leave_tray(&mut self, window: HWND) {
        if let Some(home) = self.home.take() {
            move_home(window, home);
        }
    }

    pub(super) fn take_maximized(&mut self) -> bool {
        std::mem::take(&mut self.maximized)
    }

    /// Shows the hidden or minimized window beside the bubble without taking
    /// the focus.
    pub(super) fn preview(&mut self, window: HWND, bubble: Rect, floating: bool) -> bool {
        let Some(work) = work_area(bubble) else {
            return false;
        };
        let peek = Peek {
            bubble,
            minimized: unsafe { IsIconic(window) } != 0,
            maximized: is_maximized(window),
        };
        let Some(bounds) = restore(window) else {
            return false;
        };
        self.home = Some((bounds.x, bounds.y));
        self.peek = Some(peek);
        self.away = None;
        let position = |bounds| beside_bubble(bubble, work, bounds);
        if !move_window(window, HWND_TOPMOST, SWP_SHOWWINDOW, position) {
            self.end_preview(window, false);
            return false;
        }
        if !floating {
            // The first call raised it. Leave it on top of the ordinary windows.
            move_window(window, HWND_NOTOPMOST, 0, position);
        }
        true
    }

    pub(super) fn poll_preview(&mut self, window: HWND) -> Option<Preview> {
        let bubble = self.peek.as_ref()?.bubble;
        if unsafe { GetForegroundWindow() } == window {
            return Some(Preview::Focused);
        }
        let hovered = cursor().is_some_and(|at| {
            bubble.contains(at.x, at.y)
                || window_rect(window).is_some_and(|bounds| bounds.contains(at.x, at.y))
        });
        Some(self.track(hovered, Instant::now()))
    }

    fn track(&mut self, hovered: bool, now: Instant) -> Preview {
        if hovered {
            self.away = None;
        } else if now - *self.away.get_or_insert(now) >= COLLAPSE_DELAY {
            return Preview::Idle;
        }
        Preview::Open
    }

    /// Ends the preview. A focused window stays open where it is. Returns
    /// whether the window went back to its minimized state.
    pub(super) fn end_preview(&mut self, window: HWND, keep: bool) -> bool {
        let Some(peek) = self.peek.take() else {
            return false;
        };
        let home = self.home.take();
        if !keep {
            // Winit still considers a hidden window hidden, so hide it directly.
            unsafe { ShowWindow(window, SW_HIDE) };
            if let Some(home) = home {
                move_home(window, home);
            }
            if peek.minimized {
                change_state(window, SW_SHOWMINNOACTIVE, peek.maximized);
                return true;
            }
        }
        self.maximized |= peek.maximized;
        false
    }
}

fn placement(window: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    (unsafe { GetWindowPlacement(window, &mut placement) } != 0).then_some(placement)
}

/// Whether the window is maximized or returns to that when it is restored.
pub(super) fn is_maximized(window: HWND) -> bool {
    unsafe {
        IsZoomed(window) != 0
            || (IsIconic(window) != 0
                && placement(window)
                    .is_some_and(|placement| placement.flags & WPF_RESTORETOMAXIMIZED != 0))
    }
}

/// Returns a minimized or maximized window to its normal size, then measures it.
fn restore(window: HWND) -> Option<Rect> {
    if unsafe { IsIconic(window) != 0 || IsZoomed(window) != 0 } {
        change_state(window, SW_SHOWNOACTIVATE, false);
    }
    window_rect(window)
}

/// `ShowWindow` would maximize a minimized window again if it was before.
fn change_state(window: HWND, command: SHOW_WINDOW_CMD, maximize_later: bool) {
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

/// The saved position, or the nearest one on a display that is still there.
fn move_home(window: HWND, (x, y): (i32, i32)) {
    move_window(window, null_mut(), SWP_NOZORDER, |bounds| {
        let home = Rect { x, y, ..bounds };
        let (center_x, center_y) = center(home);
        let displays = displays();
        let reachable =
            |display: &super::surface::Display| display.bounds.contains(center_x, center_y);
        match displays.first() {
            Some(primary) if !displays.iter().any(reachable) => clamp(home, primary.work, 0),
            _ => (x, y),
        }
    });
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

pub(super) fn window_rect(window: HWND) -> Option<Rect> {
    let mut bounds = RECT::default();
    (unsafe { GetWindowRect(window, &mut bounds) } != 0).then(|| Rect::from_native(bounds))
}

fn center(bounds: Rect) -> (i32, i32) {
    (bounds.x + bounds.width / 2, bounds.y + bounds.height / 2)
}

fn work_area(anchor: Rect) -> Option<Rect> {
    let (x, y) = center(anchor);
    let displays = displays();
    displays
        .iter()
        .find(|display| display.bounds.contains(x, y))
        .or(displays.first())
        .map(|display| display.work)
}

pub(super) fn clamp(bounds: Rect, work: Rect, margin: i32) -> (i32, i32) {
    let inside = |value: i32, start: i32, span: i32, size: i32| {
        value.min(start + span - size - margin).max(start + margin)
    };
    (
        inside(bounds.x, work.x, work.width, bounds.width),
        inside(bounds.y, work.y, work.height, bounds.height),
    )
}

fn above_tray(icon: Rect, work: Rect, window: Rect) -> (i32, i32) {
    let x = icon.x + (icon.width - window.width) / 2;
    let mut y = icon.y - window.height - 8;
    if y < work.y + MARGIN {
        y = icon.y + icon.height + 8;
    }
    clamp(Rect { x, y, ..window }, work, MARGIN)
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
    clamp(Rect { x, y, ..window }, work, 0)
}

#[cfg(test)]
pub(super) mod tests {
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

    /// A real window that stays fully transparent and never takes the focus.
    pub(in crate::windows) struct Fixture(pub(in crate::windows) HWND);

    impl Fixture {
        const HOME: (i32, i32) = (140, 120);

        pub(in crate::windows) fn open(state: u32) -> Self {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            use windows_sys::w;
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("STATIC"),
                    w!("Token Monitor popover fixture"),
                    WS_OVERLAPPEDWINDOW | state,
                    Self::HOME.0,
                    Self::HOME.1,
                    430,
                    580,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                )
            };
            assert!(!window.is_null());
            unsafe { SetLayeredWindowAttributes(window, 0, 0, LWA_ALPHA) };
            Self(window)
        }

        fn position(&self) -> (i32, i32) {
            let bounds = window_rect(self.0).unwrap();
            (bounds.x, bounds.y)
        }

        fn visible(&self) -> bool {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.0) != 0 }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
        }
    }

    fn primary_corner() -> Rect {
        let work = displays().first().unwrap().work;
        Rect {
            x: work.x + work.width - 34,
            y: work.y + work.height - 34,
            width: 34,
            height: 34,
        }
    }

    #[test]
    fn a_minimized_window_keeps_its_normal_position_through_tray_only_mode() {
        for maximized in [false, true] {
            let window = Fixture::open(0);
            change_state(window.0, SW_SHOWMINNOACTIVE, maximized);
            assert!(unsafe { IsIconic(window.0) } != 0);
            let mut popover = Popover::default();
            popover.enter_tray(window.0);
            unsafe { ShowWindow(window.0, SW_HIDE) };
            popover.open_at_tray(window.0, Some(primary_corner()));
            assert_eq!(popover.home, Some(Fixture::HOME));
            assert_ne!(window.position(), Fixture::HOME);
            assert!(!is_maximized(window.0));
            popover.leave_tray(window.0);
            assert_eq!(window.position(), Fixture::HOME);
            assert_eq!(popover.take_maximized(), maximized);
            assert!(!popover.take_maximized());
        }
    }

    /// At 125% and 150% Javis's window grew each time it opened, because it was given its rounded
    /// size again.
    #[test]
    fn opening_at_the_tray_again_never_changes_the_size() {
        let window = Fixture::open(0);
        let size = || window_rect(window.0).map(|bounds| (bounds.width, bounds.height));
        let mut popover = Popover::default();
        let first = {
            popover.open_at_tray(window.0, Some(primary_corner()));
            size()
        };
        for _ in 0..5 {
            popover.leave_tray(window.0);
            popover.enter_tray(window.0);
            popover.open_at_tray(window.0, Some(primary_corner()));
            assert_eq!(size(), first);
        }
    }

    #[test]
    fn a_position_on_a_removed_display_moves_to_a_current_one() {
        let window = Fixture::open(0);
        let mut popover = Popover {
            home: Some((-30_000, 28_000)),
            ..Popover::default()
        };
        popover.leave_tray(window.0);
        let bounds = window_rect(window.0).unwrap();
        let work = displays().first().unwrap().work;
        assert_eq!((bounds.x, bounds.y), clamp(bounds, work, 0));
        assert_eq!(bounds.x, work.x);
    }

    #[test]
    fn a_maximized_window_previews_at_its_normal_size_and_is_maximized_later() {
        let window = Fixture::open(windows_sys::Win32::UI::WindowsAndMessaging::WS_MAXIMIZE);
        assert!(is_maximized(window.0) && !window.visible());
        let bubble = primary_corner();
        let mut popover = Popover::default();
        assert!(popover.preview(window.0, bubble, false));
        assert!(window.visible() && !is_maximized(window.0));
        let bounds = window_rect(window.0).unwrap();
        assert_eq!((bounds.width, bounds.height), (430, 580));
        assert_eq!(bounds.x + bounds.width, bubble.x);
        assert!(!popover.end_preview(window.0, false));
        assert!(!window.visible());
        assert_eq!(window.position(), Fixture::HOME);
        assert!(popover.take_maximized());
    }

    #[test]
    fn a_minimized_window_previews_and_minimizes_again() {
        for maximized in [false, true] {
            let window = Fixture::open(0);
            change_state(window.0, SW_SHOWMINNOACTIVE, maximized);
            let mut popover = Popover::default();
            assert!(popover.preview(window.0, primary_corner(), false));
            assert!(window.visible() && !is_maximized(window.0));
            assert!(unsafe { IsIconic(window.0) } == 0);
            assert!(popover.end_preview(window.0, false));
            assert!(unsafe { IsIconic(window.0) } != 0);
            assert_eq!(is_maximized(window.0), maximized);
            assert!(!popover.take_maximized());
            let normal = placement(window.0).unwrap().rcNormalPosition;
            assert_eq!((normal.left, normal.top), Fixture::HOME);
        }
    }

    #[test]
    fn tray_window_closes_once_after_losing_focus_and_stays_quiet_otherwise() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut popover = Popover {
            shown: Some(start),
            ..Popover::default()
        };
        assert_eq!(popover.closes_in(Foreground::Other, start), None);
        assert_eq!(popover.closes_in(Foreground::Window, start), None);
        assert_eq!(popover.closes_in(Foreground::Dialog, start), None);
        let early = start + ms(100);
        assert_eq!(popover.closes_in(Foreground::Other, early), Some(ms(150)));
        let later = start + FOCUS_GRACE;
        assert_eq!(popover.closes_in(Foreground::Other, later), Some(ms(0)));
        assert_eq!(popover.closes_in(Foreground::Nothing, later), Some(ms(50)));
        let switched = later + FOCUS_SWITCH;
        assert_eq!(
            popover.closes_in(Foreground::Nothing, switched),
            Some(ms(0))
        );
    }

    #[test]
    fn only_a_press_on_the_tray_icon_counts_as_the_closing_click() {
        let icon = Rect {
            x: 100,
            y: 200,
            width: 24,
            height: 24,
        };
        let mut popover = Popover::default();
        popover.focus_lost(Some(icon), Some(POINT { x: 110, y: 210 }));
        assert!(popover.hidden_by_this_click());
        assert!(!popover.hidden_by_this_click());
        for (icon, pointer) in [
            (Some(icon), Some(POINT { x: 10, y: 10 })),
            (None, Some(POINT { x: 110, y: 210 })),
            (Some(icon), None),
        ] {
            popover.focus_lost(icon, pointer);
            assert!(!popover.hidden_by_this_click());
        }
    }
}
