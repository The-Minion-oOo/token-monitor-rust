use crate::desktop_ui::Compact;
use crate::edge_geometry::{Display, DockSettings, Edge, Hover, Mode, dock_frame, select_display};
use crate::scanner_report::{ModelReport, Tool};
use crate::screen_geometry::Rect;
use eframe::egui::Context;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSScreen, NSTextField};
use objc2_foundation::{NSNumber, NSString};
use objc2_quartz_core::CACornerMask;
use serde::Serialize;
use std::time::{Duration, Instant};

use super::panel::{AccessibleControl, NativePanel, bounds, rect};
use super::platform::active_app_fullscreen;
use super::readout::Usage;

const RESAMPLE: Duration = Duration::from_millis(500);
pub(super) const FIXTURE_DISPLAY: u32 = 20_002;

pub(super) struct Screen {
    pub(super) display: Display,
    pub(super) name: String,
}

pub(super) fn displays() -> Vec<Screen> {
    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let key = NSString::from_str("NSScreenNumber");
    NSScreen::screens(mtm)
        .to_vec()
        .into_iter()
        .map(|screen| {
            let id = screen
                .deviceDescription()
                .objectForKey(&key)
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .map(|value| value.unsignedIntValue());
            Screen {
                display: Display {
                    id,
                    work: bounds(screen.visibleFrame()),
                    scale: screen.backingScaleFactor(),
                },
                name: screen.localizedName().to_string(),
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
struct Reading {
    usage: Usage,
    codex: u64,
    claude: u64,
}

impl From<&ModelReport> for Reading {
    fn from(report: &ModelReport) -> Self {
        let tokens = |tool| report.tools.get(&tool).map_or(0, |row| row.tokens.total());
        Self {
            usage: report.into(),
            codex: tokens(Tool::Codex),
            claude: tokens(Tool::Claude),
        }
    }
}

struct Panel {
    native: NativePanel,
    labels: [Retained<NSTextField>; 5],
    drawn: Option<Drawn>,
}

#[derive(Clone, Copy, PartialEq)]
struct Drawn {
    frame: Rect,
    edge: Edge,
    open: bool,
    reading: Option<Reading>,
}

impl Panel {
    fn new(ctx: &Context) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let native = NativePanel::new(ctx, mtm, "Open Home from the Edge Dock");
        let labels = [11.0, 13.0, 11.0, 10.0, 10.0].map(|size| native.label(mtm, size));
        Some(Self {
            native,
            labels,
            drawn: None,
        })
    }

    fn show(&mut self, next: Drawn) -> bool {
        if self.drawn == Some(next) && self.native.window.isVisible() {
            return false;
        }
        self.native.resize(next.frame);
        for label in &self.labels {
            label.setHidden(!next.open);
        }
        if next.open {
            let [total, cost, codex, claude] = next.reading.map_or_else(
                || ["—".into(), "—".into(), "Codex —".into(), "Claude —".into()],
                |reading| {
                    [
                        Compact::default().tray_count(reading.usage.tokens),
                        reading.usage.cost_label(),
                        format!("Codex {}", Compact::default().tray_count(reading.codex)),
                        format!("Claude {}", Compact::default().tray_count(reading.claude)),
                    ]
                },
            );
            let height = (next.frame.height / 6.0).min(28.0);
            for (index, (label, text)) in self
                .labels
                .iter()
                .zip(["Today".into(), total, cost, codex, claude])
                .enumerate()
            {
                let y = (next.frame.height - 5.0 * height) / 2.0 + (4 - index) as f64 * height;
                label.setFrame(rect(1.0, y, (next.frame.width - 2.0).max(0.0), height));
                label.setStringValue(&NSString::from_str(&text));
            }
        }
        let corners = match next.edge {
            Edge::Left => CACornerMask::LayerMaxXMinYCorner | CACornerMask::LayerMaxXMaxYCorner,
            Edge::Right => CACornerMask::LayerMinXMinYCorner | CACornerMask::LayerMinXMaxYCorner,
        };
        self.native
            .show(if next.open { 12.0 } else { 5.0 }, corners, next.open);
        self.drawn = Some(next);
        true
    }
}

#[derive(Serialize)]
pub(super) struct Status {
    visible: bool,
    key_window: bool,
    expanded: bool,
    fullscreen: bool,
    preferred_display: bool,
    frame: Option<Rect>,
    today: Option<u128>,
    accessibility: Option<AccessibleControl>,
}

#[derive(Default)]
pub(super) struct Dock {
    panel: Option<Panel>,
    hover: Hover,
    screens: Vec<Screen>,
    sample_at: Option<Instant>,
    fullscreen: bool,
    preferred_display: bool,
    fake_fullscreen: Option<bool>,
    fake_second_display: Option<bool>,
}

impl Dock {
    pub(super) fn update(
        &mut self,
        ctx: &Context,
        settings: DockSettings,
        report: Option<&ModelReport>,
    ) -> (bool, bool) {
        if settings.mode == Mode::Off {
            let changed = self.panel.take().is_some();
            self.hover = Hover::default();
            self.screens.clear();
            self.sample_at = None;
            self.preferred_display = false;
            self.fullscreen = false;
            return (changed, false);
        }

        let now = Instant::now();
        let mut changed = false;
        if self.sample_at.is_none_or(|when| when <= now) {
            self.screens = displays();
            if let Some(connected) = self.fake_second_display
                && let Some(primary) = self.screens.first_mut()
            {
                primary.display.id = Some(FIXTURE_DISPLAY - 1);
                let work = primary.display.work;
                let secondary = Screen {
                    display: Display {
                        id: Some(FIXTURE_DISPLAY),
                        work: Rect {
                            x: work.x + 24.0,
                            width: (work.width - 48.0).max(1.0),
                            ..work
                        },
                        scale: primary.display.scale,
                    },
                    name: "Fixture display".into(),
                };
                self.screens.truncate(1);
                if connected {
                    self.screens.push(secondary);
                }
            }
            let fullscreen = settings.mode == Mode::FullscreenAutoHide
                && self.fake_fullscreen.unwrap_or_else(active_app_fullscreen);
            changed |= fullscreen != self.fullscreen;
            self.fullscreen = fullscreen;
            self.sample_at = Some(now + RESAMPLE);
        }
        if let Some(sample_at) = self.sample_at {
            ctx.request_repaint_after(sample_at.saturating_duration_since(now));
        }
        let selected = select_display(
            self.screens.iter().map(|screen| screen.display),
            settings.display,
        );
        let preferred = settings.display.is_some()
            && selected.is_some_and(|display| display.id == settings.display);
        changed |= preferred != self.preferred_display;
        self.preferred_display = preferred;
        let Some(display) = selected else {
            return (self.panel.take().is_some() || changed, false);
        };
        if self.panel.is_none() {
            self.panel = Panel::new(ctx);
        }
        let Some(panel) = &mut self.panel else {
            return (changed, false);
        };
        let clicked = panel.native.take_click();
        let open_home = panel.native.take_press() || (clicked && self.hover.open);
        self.hover.update(
            settings.mode.auto_hide(self.fullscreen),
            panel.native.is_hovered(),
            clicked,
            now,
        );
        if let Some((_, when)) = self.hover.next {
            ctx.request_repaint_after(when.saturating_duration_since(now));
        }
        let open = self.hover.open;
        let drawn = Drawn {
            frame: dock_frame(display, settings.edge, settings.offset, open),
            edge: settings.edge,
            open,
            reading: report.filter(|_| open).map(Reading::from),
        };
        (panel.show(drawn) || changed, open_home)
    }

    pub(super) fn test_displays(&mut self, connected: bool) {
        self.fake_second_display = Some(connected);
        self.sample_at = None;
    }

    pub(super) fn test_fullscreen(&mut self, fullscreen: bool) {
        self.fake_fullscreen = Some(fullscreen);
        self.sample_at = None;
    }

    pub(super) fn test_hover(&self, inside: bool) {
        if let Some(panel) = &self.panel {
            panel.native.hover(inside);
        }
    }

    pub(super) fn test_click(&self) {
        if let Some(panel) = &self.panel {
            panel.native.click();
        }
    }

    pub(super) fn test_press(&self) {
        if let Some(panel) = &self.panel {
            panel.native.test_press();
        }
    }

    pub(super) fn status(&self) -> Status {
        let active = self
            .panel
            .as_ref()
            .filter(|panel| panel.native.window.isVisible());
        Status {
            accessibility: active.and_then(|panel| panel.native.accessible_control()),
            visible: active.is_some(),
            key_window: active.is_some_and(|panel| panel.native.window.isKeyWindow()),
            expanded: self.hover.open,
            fullscreen: self.fullscreen,
            preferred_display: self.preferred_display,
            frame: active.map(|panel| bounds(panel.native.window.frame())),
            today: active
                .and_then(|panel| panel.drawn)
                .and_then(|drawn| drawn.reading)
                .map(|reading| reading.usage.tokens),
        }
    }
}
