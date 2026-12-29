//! Keeps the size and the place of the main window from one start to the next.

use super::popover::{clamp, is_maximized, window_rect};
use super::profile_json;
use super::surface::{Rect, displays};
use eframe::egui::{Context, Vec2, vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
};

pub(super) const SMALLEST: [f32; 2] = [240.0, 140.0];
/// The size of a new profile, and of one from before the size was kept.
const FIRST: Vec2 = vec2(340.0, 650.0);
const EARLIER: Vec2 = vec2(430.0, 580.0);
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// The window in the pixels of its display. A maximized one keeps its normal place here.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Place {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
    maximized: bool,
}

impl Place {
    fn valid(&self) -> bool {
        (1..=32_767).contains(&self.width)
            && (1..=32_767).contains(&self.height)
            && (72..=960).contains(&self.dpi)
            && [self.x, self.y]
                .iter()
                .all(|at| at.unsigned_abs() <= 1 << 20)
    }

    /// Its size on a display with another scale, no larger than that display.
    fn size(&self, dpi: u32, work: Rect) -> (i32, i32) {
        let scale = f64::from(dpi) / f64::from(self.dpi);
        let scaled = |length: i32| (f64::from(length) * scale).round() as i32;
        (
            scaled(self.width).min(work.width),
            scaled(self.height).min(work.height),
        )
    }

    /// The work area of the display that has most of it, if one has any of it.
    fn work(&self) -> Option<Rect> {
        let bounds = Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        };
        let displays = displays().into_iter();
        displays
            .map(|display| (overlap(bounds, display.bounds), display.work))
            .filter(|(shared, _)| *shared > 0)
            .max_by_key(|(shared, _)| *shared)
            .map(|(_, work)| work)
    }
}

fn overlap(bounds: Rect, area: Rect) -> i64 {
    let span = |start: i32, length: i32, from: i32, size: i32| {
        i64::from((start + length).min(from + size) - start.max(from)).max(0)
    };
    span(bounds.x, bounds.width, area.x, area.width)
        * span(bounds.y, bounds.height, area.y, area.height)
}

/// Keeps a window that opens for the first time on a small screen, or on one with large
/// text, above the taskbar.
fn fit(window: HWND) {
    let Some(bounds) = window_rect(window) else {
        return;
    };
    let work = displays()
        .into_iter()
        .max_by_key(|display| overlap(bounds, display.bounds))
        .map(|display| display.work);
    if let Some(next) = work.map(|work| fitted(bounds, work))
        && next != bounds
    {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe {
            SetWindowPos(
                window,
                null_mut(),
                next.x,
                next.y,
                next.width,
                next.height,
                flags,
            )
        };
    }
}

fn fitted(bounds: Rect, work: Rect) -> Rect {
    let smaller = Rect {
        width: bounds.width.min(work.width),
        height: bounds.height.min(work.height),
        ..bounds
    };
    let (x, y) = clamp(smaller, work, 0);
    Rect { x, y, ..smaller }
}

pub(super) struct Placement {
    path: PathBuf,
    saved: Option<Place>,
    seen: Option<Place>,
    due: Option<Instant>,
    restored: bool,
    /// The window was maximized and is again once it shows.
    maximize: bool,
    left_alone: bool,
}

impl Placement {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("main-window.json");
        let saved = profile_json::read::<Option<Place>>(&path);
        let saved = saved.ok().flatten().filter(Place::valid);
        Self {
            path,
            saved,
            seen: saved,
            due: None,
            restored: false,
            maximize: false,
            left_alone: false,
        }
    }

    /// Neither moves the window nor saves its place.
    pub(super) fn leave(&mut self) {
        self.left_alone = true;
    }

    /// The size to create the window with.
    pub(super) fn size(&self, new_profile: bool) -> Vec2 {
        match self.saved {
            Some(saved) => vec2(saved.width as f32, saved.height as f32) * 96.0 / saved.dpi as f32,
            None if new_profile => FIRST,
            None => EARLIER,
        }
    }

    /// Puts the window back once, while it is still hidden. Without a display that shows any
    /// of its old place it stays where Windows opened it.
    pub(super) fn restore(&mut self, window: HWND) {
        if self.left_alone || std::mem::replace(&mut self.restored, true) {
            return;
        }
        let Some(saved) = self.saved else {
            fit(window);
            return;
        };
        self.maximize = saved.maximized;
        let Some(work) = saved.work() else {
            return;
        };
        let set = |x, y, width, height, flags| unsafe {
            let flags = flags | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(window, null_mut(), x, y, width, height, flags)
        };
        // The display decides the scale, so the window has to be there first.
        set(saved.x, saved.y, 0, 0, SWP_NOSIZE);
        let (width, height) = saved.size(unsafe { GetDpiForWindow(window) }.max(72), work);
        let bounds = Rect {
            x: saved.x,
            y: saved.y,
            width,
            height,
        };
        let (x, y) = clamp(bounds, work, 0);
        set(x, y, width, height, 0);
    }

    /// A display can go away while the window is hidden.
    pub(super) fn reopen_normal(&self, window: HWND) {
        if self.left_alone || is_maximized(window) || unsafe { IsIconic(window) } != 0 {
            return;
        }
        let Some(bounds) = window_rect(window) else {
            return;
        };
        let screens = displays();
        if screens
            .iter()
            .any(|display| overlap(bounds, display.bounds) > 0)
        {
            return;
        }
        let screen = screens
            .iter()
            .find(|display| display.primary)
            .or(screens.first());
        if let Some(screen) = screen {
            let (x, y) = clamp(bounds, screen.work, 0);
            unsafe {
                SetWindowPos(
                    window,
                    null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
        }
    }

    /// Whether to maximize the window, which has just become visible.
    pub(super) fn take_maximized(&mut self, window: HWND) -> bool {
        self.maximize
            && unsafe { IsWindowVisible(window) } != 0
            && std::mem::take(&mut self.maximize)
    }

    /// Notes where the window is and saves that once it rests. Above the tray icon its place
    /// isn't the user's choice, only its size.
    pub(super) fn follow(&mut self, ctx: &Context, window: HWND, at_tray: bool) {
        if self.left_alone {
            return;
        }
        if (!self.maximize || at_tray)
            && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
        {
            let place = if is_maximized(window) {
                self.seen.map(|seen| Place {
                    maximized: true,
                    ..seen
                })
            } else {
                window_rect(window).map(|bounds| {
                    let own = self.seen.filter(|_| at_tray);
                    Place {
                        x: own.map_or(bounds.x, |own| own.x),
                        y: own.map_or(bounds.y, |own| own.y),
                        width: bounds.width,
                        height: bounds.height,
                        dpi: unsafe { GetDpiForWindow(window) }.max(72),
                        maximized: false,
                    }
                })
            };
            if place != self.seen {
                self.seen = place;
                self.due = Some(Instant::now() + SAVE_DELAY);
            }
        }
        if let Some(due) = self.due {
            match due.checked_duration_since(Instant::now()) {
                Some(wait) if !wait.is_zero() => ctx.request_repaint_after(wait),
                _ => self.flush(),
            }
        }
    }

    pub(super) fn flush(&mut self) {
        self.due = None;
        if self.seen != self.saved && profile_json::write(&self.path, &self.seen).is_ok() {
            self.saved = self.seen;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_window_stays_above_the_taskbar_of_a_small_screen() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        let work = rect(0, 0, 1366, 720);
        // 340 x 650 points at 125%.
        let small = fitted(rect(100, 80, 425, 813), work);
        assert_eq!(small, rect(100, 0, 425, 720));
        let fits = rect(100, 10, 425, 700);
        assert_eq!(fitted(fits, work), fits);
        assert_eq!(
            fitted(rect(100, 80, 425, 700), work),
            rect(100, 20, 425, 700)
        );
    }
    use crate::windows::popover::tests::Fixture;

    fn place(x: i32, y: i32) -> Place {
        Place {
            x,
            y,
            width: 400,
            height: 300,
            dpi: 96,
            maximized: false,
        }
    }

    #[test]
    fn a_window_comes_back_where_it_was_and_never_off_screen() {
        let root = tempfile::tempdir().unwrap();
        let mut placement = Placement::open(root.path());
        assert_eq!(placement.size(true), FIRST);
        assert_eq!(placement.size(false), EARLIER);
        // Nothing is to the left of the first one.
        let displays = displays().into_iter();
        let work = displays.min_by_key(|display| display.bounds.x).unwrap();
        let work = work.work;

        let window = Fixture::open(0);
        let dpi = unsafe { GetDpiForWindow(window.0) };
        let near = Place {
            dpi,
            ..place(work.x + 30, work.y + 40)
        };
        for (saved, expected) in [
            (near, Some((near.x, near.y))),
            // Partly outside: moved in. Fully outside: left where it opened.
            (
                Place {
                    x: work.x - 100,
                    ..near
                },
                Some((work.x, near.y)),
            ),
            (Place { x: -90_000, ..near }, None),
        ] {
            placement.seen = Some(saved);
            placement.flush();
            let mut next = Placement::open(root.path());
            let before = window_rect(window.0).unwrap();
            next.restore(window.0);
            let after = window_rect(window.0).unwrap();
            let (at, size) = ((after.x, after.y), (after.width, after.height));
            match expected {
                Some(expected) => assert_eq!((at, size), (expected, (400, 300))),
                None => assert_eq!((at, size), ((before.x, before.y), (400, 300))),
            }
        }
    }

    #[test]
    fn review_a_tray_only_can_save_a_size_after_reopening_a_maximized_profile() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, WS_VISIBLE};

        let root = tempfile::tempdir().unwrap();
        let mut placement = Placement::open(root.path());
        placement.seen = Some(Place {
            maximized: true,
            ..place(120, 130)
        });
        placement.flush();
        let mut reopened = Placement::open(root.path());
        let window = Fixture::open(WS_VISIBLE);
        reopened.restore(window.0);
        let bounds = window_rect(window.0).unwrap();
        unsafe {
            SetWindowPos(
                window.0,
                null_mut(),
                0,
                0,
                bounds.width + 33,
                bounds.height,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        let resized = window_rect(window.0).unwrap();
        assert_ne!(bounds.width, resized.width);
        reopened.follow(&Context::default(), window.0, true);
        reopened.flush();
        assert_eq!(
            Placement::open(root.path()).saved.unwrap().width,
            resized.width
        );
    }

    #[test]
    fn review_a_reopening_a_hidden_window_recovers_its_offscreen_position() {
        let root = tempfile::tempdir().unwrap();
        let placement = Placement::open(root.path());
        let window = Fixture::open(0);
        let before = window_rect(window.0).unwrap();
        let moved = unsafe {
            SetWindowPos(
                window.0,
                null_mut(),
                -30_000,
                -30_000,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
        };
        assert_ne!(moved, 0);
        let lost = window_rect(window.0).unwrap();
        assert_eq!((lost.x, lost.y), (-30_000, -30_000));
        placement.reopen_normal(window.0);
        let restored = window_rect(window.0).unwrap();
        assert!(
            displays()
                .iter()
                .any(|display| display.work.contains(restored.x, restored.y))
        );
        assert_eq!(
            (restored.width, restored.height),
            (before.width, before.height)
        );
    }

    #[test]
    fn the_size_follows_the_scale_of_the_display() {
        let work = Rect {
            x: 0,
            y: 0,
            width: 1000,
            height: 400,
        };
        assert_eq!(place(0, 0).size(96, work), (400, 300));
        assert_eq!(place(0, 0).size(144, work), (600, 400));
    }

    #[test]
    fn a_damaged_file_counts_as_none() {
        let root = tempfile::tempdir().unwrap();
        let write = |text: &str| std::fs::write(root.path().join("main-window.json"), text);
        for text in [
            "{",
            r#"{"x":-2147483648,"y":0,"width":400,"height":300,"dpi":96,"maximized":false}"#,
            r#"{"x":0,"y":0,"width":0,"height":300,"dpi":96,"maximized":false}"#,
            r#"{"x":0,"y":0,"width":400,"height":300,"dpi":0,"maximized":true}"#,
        ] {
            write(text).unwrap();
            assert_eq!(Placement::open(root.path()).saved, None);
        }
    }
}
