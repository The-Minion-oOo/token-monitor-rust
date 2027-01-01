//! What the windows of the app know about displays and motion on every system.

use crate::desktop_locale::Language;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::HMONITOR;

/// The choice in Appearance: 0 follows the system, 1 shows animations, 2 doesn't.
static ANIMATIONS: AtomicU8 = AtomicU8::new(0);

/// `None` follows the system.
pub(in crate::windows) fn set_animations(shown: Option<bool>) {
    let choice = shown.map_or(0, |shown| if shown { 1 } else { 2 });
    ANIMATIONS.store(choice, Ordering::Relaxed);
}

pub(super) fn chosen_animations() -> Option<bool> {
    match ANIMATIONS.load(Ordering::Relaxed) {
        0 => None,
        choice => Some(choice == 1),
    }
}

/// Whether the window is in use, so that something may move in it.
pub(in crate::windows) fn in_front(ui: &eframe::egui::Ui) -> bool {
    ui.input(|input| input.focused && input.viewport().visible() != Some(false))
}

/// Whether a place in the window can be seen: the window isn't hidden, and no window of another
/// program lies over it. macOS and Linux tell the first when the second is so.
pub(in crate::windows) fn uncovered(ui: &eframe::egui::Ui, at: eframe::egui::Pos2) -> bool {
    let (visible, inner) = ui.input(|input| {
        let viewport = input.viewport();
        (viewport.visible() != Some(false), viewport.inner_rect)
    });
    #[cfg(windows)]
    if let Some(inner) = inner.filter(|_| visible) {
        use windows_sys::Win32::Foundation::POINT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetWindowThreadProcessId, WindowFromPoint,
        };
        let place = (inner.min + at.to_vec2()) * ui.pixels_per_point();
        let point = POINT {
            x: place.x as i32,
            y: place.y as i32,
        };
        let mut process = 0;
        // SAFETY: Both only answer. Without a window there is none in the way.
        let found = unsafe {
            let window = WindowFromPoint(point);
            !window.is_null() && GetWindowThreadProcessId(window, &mut process) != 0
        };
        return !found || process == std::process::id();
    }
    #[cfg(not(windows))]
    let _ = (inner, at);
    visible
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::windows) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn values(self) -> [i32; 4] {
        [self.x, self.y, self.width, self.height]
    }

    /// The same with its sides changed over.
    pub fn turned(self) -> Self {
        Self {
            x: self.y,
            y: self.x,
            width: self.height,
            height: self.width,
        }
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

pub(in crate::windows) fn px(points: i32, dpi: u32) -> i32 {
    (points * dpi as i32 + 48) / 96
}

#[derive(Debug)]
pub(in crate::windows) struct Display {
    pub(super) name: String,
    pub(super) ids: BTreeSet<String>,
    pub primary: bool,
    pub work: Rect,
    pub bounds: Rect,
    #[cfg(windows)]
    pub monitor: HMONITOR,
    pub dpi: u32,
}

impl Display {
    pub fn matches(&self, stored: &str) -> bool {
        self.name.eq_ignore_ascii_case(stored)
            || self.ids.iter().any(|id| id.eq_ignore_ascii_case(stored))
    }

    pub fn preferred_id(&self) -> &str {
        self.ids.first().map_or(&self.name, String::as_str)
    }

    /// What a place for this display can be saved under. The number that Windows gives a
    /// display can move to another one, so it only counts without an ID.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let name = self.ids.is_empty().then_some(self.name.as_str());
        self.ids.iter().map(String::as_str).chain(name)
    }

    #[cfg(test)]
    pub fn fixture(
        name: &str,
        ids: &[&str],
        primary: bool,
        bounds: Rect,
        work: Rect,
        dpi: u32,
    ) -> Self {
        Self {
            name: name.into(),
            ids: ids.iter().map(|&id| id.to_owned()).collect(),
            primary,
            work,
            bounds,
            #[cfg(windows)]
            monitor: std::ptr::null_mut(),
            dpi,
        }
    }

    pub fn label(&self, language: Language) -> String {
        let name = self
            .name
            .rsplit_once("DISPLAY")
            .map_or(self.name.as_str(), |(_, id)| id);
        let text = if self.primary {
            "Display {name} (primary)"
        } else {
            "Display {name}"
        };
        language.fill(text, &[("name", &name)])
    }
}

pub(in crate::windows) fn select_display<'a>(
    list: &'a [Display],
    target: Option<&str>,
) -> Option<&'a Display> {
    list.iter()
        .find(|item| target.is_some_and(|target| item.matches(target)))
        .or_else(|| list.iter().find(|item| item.primary))
        .or_else(|| list.first())
}

/// Where a check with generated data puts the pointer. The real one is elsewhere then.
static PLACED: Mutex<Option<(i32, i32)>> = Mutex::new(None);

pub(in crate::windows) fn place_cursor(at: (i32, i32)) {
    *PLACED.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
}

pub(super) fn placed_cursor() -> Option<(i32, i32)> {
    *PLACED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a small window of the app is told. Not every system says all of it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(in crate::windows) enum Message {
    /// The displays or their scale changed.
    LayoutChanged,
    /// Another window can fill a display now, or no longer.
    VisibilityChanged,
    Timer(usize),
    /// The pointer moved in the window, with its main button `held` or not.
    Moved {
        held: bool,
    },
    Left,
    /// A step of the wheel is [`WHEEL_STEP`].
    Wheel(i16),
    Pressed,
    Released,
    Cancelled,
    /// Another window has the pointer now.
    PointerLost,
    Paint,
    Locked(bool),
    Dark(bool),
}

pub(in crate::windows) const WHEEL_STEP: i32 = 120;

/// Whether nobody can see the windows now.
#[derive(Default)]
pub(in crate::windows) struct Unseen {
    pub locked: bool,
    pub dark: bool,
}

impl Unseen {
    pub fn is_now(&self) -> bool {
        self.locked || self.dark
    }
}
