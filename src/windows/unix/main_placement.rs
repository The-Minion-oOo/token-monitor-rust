//! Keeps the size of the main window from one start to the next. X11 also gives its place back,
//! which Wayland tells no app.

use super::native::HWND;
use super::profile_json;
use eframe::egui::{Context, Vec2, ViewportCommand, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const SMALLEST: [f32; 2] = [240.0, 140.0];
/// The size of a new profile, and of one from before the size was kept.
const FIRST: Vec2 = vec2(340.0, 650.0);
const EARLIER: Vec2 = vec2(430.0, 580.0);
const SAVE_DELAY: Duration = Duration::from_millis(400);

/// The window in points. A maximized one keeps its normal size here.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Place {
    at: Option<[f32; 2]>,
    size: [f32; 2],
    #[serde(default)]
    maximized: bool,
}

impl Place {
    fn valid(&self) -> bool {
        let far = |at: &f32| at.is_finite() && at.abs() <= 1_048_576.0;
        self.size
            .iter()
            .all(|length| length.is_finite() && (1.0..=32_767.0).contains(length))
            && self.at.is_none_or(|at| at.iter().all(far))
    }
}

pub(super) struct Placement {
    path: PathBuf,
    saved: Option<Place>,
    seen: Option<Place>,
    due: Option<Instant>,
    maximize: bool,
    restored: bool,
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
            maximize: saved.is_some_and(|saved| saved.maximized),
            restored: false,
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
            Some(saved) => saved.size.into(),
            None if new_profile => FIRST,
            None => EARLIER,
        }
    }

    pub(super) fn restore(&mut self, _window: HWND) {}

    pub(super) fn reopen_normal(&self, _window: HWND) {}

    /// Whether to maximize the window, which has just become visible.
    pub(super) fn take_maximized(&mut self, _window: HWND) -> bool {
        !self.left_alone && std::mem::take(&mut self.maximize)
    }

    /// Notes the size of the window and saves it once that rests.
    pub(super) fn follow(&mut self, ctx: &Context, _window: HWND, _at_tray: bool) {
        if self.left_alone {
            return;
        }
        if !std::mem::replace(&mut self.restored, true)
            && let Some([x, y]) = self.saved.and_then(|saved| saved.at)
        {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(x, y)));
            return;
        }
        let (size, at, maximized, minimized) = ctx.input(|input| {
            let view = input.viewport();
            let size = view.inner_rect.map(|rect| rect.size());
            let at = view.outer_rect.map(|rect| [rect.left(), rect.top()]);
            let is = |state: Option<bool>| state == Some(true);
            (size, at, is(view.maximized), is(view.minimized))
        });
        // Wayland names no rectangle, and there the content is as large as the window.
        let size = size.unwrap_or_else(|| ctx.content_rect().size());
        if !minimized {
            let place = match maximized {
                true => self.seen.map(|seen| Place {
                    maximized: true,
                    ..seen
                }),
                false => Some(Place {
                    at,
                    size: size.into(),
                    maximized: false,
                }),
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
