use crate::desktop_locale::Text;
use eframe::egui::{Rect, ViewportBuilder, WindowLevel};
use serde::{Deserialize, Serialize};

#[cfg_attr(not(windows), path = "unix/display_mode.rs")]
mod native;

pub(super) use native::*;

pub(super) const TITLE: &str = "Token Monitor Rust Dashboard";
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    Floating,
    Desktop,
    #[default]
    #[serde(other)]
    Normal,
}

impl Mode {
    pub(super) const ALL: [Self; 3] = [Self::Floating, Self::Normal, Self::Desktop];

    pub(super) fn label(self) -> Text {
        match self {
            Self::Normal => Text::DashboardNormalWindow,
            Self::Floating => Text::DashboardFloatingWindow,
            Self::Desktop => Text::DashboardDesktopPinned,
        }
    }

    pub(super) fn level(self) -> WindowLevel {
        if self == Self::Floating {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }
    }

    pub(super) fn apply(self, builder: ViewportBuilder) -> ViewportBuilder {
        builder
            .with_decorations(false)
            .with_window_level(self.level())
            .with_resizable(self.can_maximize())
    }

    pub(super) fn can_maximize(self) -> bool {
        self != Self::Desktop
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub(super) struct Presentation {
    mode: Mode,
    topmost: bool,
    resizable: bool,
    maximizable: bool,
    move_locked: bool,
}

impl Presentation {
    pub(super) fn applied(self) -> bool {
        self.topmost == (self.mode == Mode::Floating)
            && self.resizable == (self.mode != Mode::Desktop)
            && self.maximizable == self.mode.can_maximize()
            && self.move_locked == (self.mode == Mode::Desktop)
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct PointerFrame {
    pub(super) recent_release: Option<bool>,
    pub(super) restart_at: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Caption {
    width: i32,
    height: i32,
    dpi: u32,
    excluded: [[i32; 4]; 3],
}

impl Caption {
    pub(super) fn new(
        viewport: Rect,
        bottom: f32,
        excluded: [Rect; 3],
        scale: f32,
        dpi: u32,
    ) -> Self {
        let px = |point: f32| (point * scale).round() as i32;
        Self {
            width: px(viewport.width()),
            height: px(bottom - viewport.top()),
            dpi,
            excluded: excluded.map(|rect| {
                [
                    ((rect.left() - viewport.left()) * scale).floor() as i32,
                    ((rect.top() - viewport.top()) * scale).floor() as i32,
                    ((rect.right() - viewport.left()) * scale).ceil() as i32,
                    ((rect.bottom() - viewport.top()) * scale).ceil() as i32,
                ]
            }),
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn includes(self, x: i32, y: i32, width: i32, dpi: u32) -> bool {
        self.width.abs_diff(width) <= 1
            && self.dpi == dpi
            && y < self.height
            && !self.excluded.into_iter().any(|[left, top, right, bottom]| {
                (left..right).contains(&x) && (top..bottom).contains(&y)
            })
    }
}
