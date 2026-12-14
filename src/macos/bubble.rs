use crate::edge_geometry::{Display, select_display};
use crate::screen_geometry::{Rect, snap};
use eframe::egui::Context;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSTextField;
use objc2_foundation::NSString;
use objc2_quartz_core::CACornerMask;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

use super::Reports;
use super::edge_dock::displays;
use super::panel::{AccessibleControl, NativePanel, bounds, rect};
use super::readout::{Content, Layout};

const RESAMPLE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Position {
    display: Option<u32>,
    x: u16,
    y: u16,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) enabled: bool,
    pub(super) layout: Layout,
    pub(super) position: Option<Position>,
}

fn placement(display: Display, content: Content, saved: Option<Position>) -> Rect {
    let work = display.work;
    let width = match content {
        Content::Icon => 18.0_f64,
        Content::Tokens | Content::Cost => 78.0,
        Content::TokensAndCost => 132.0,
    }
    .min(work.width);
    let height = 34.0_f64.min(work.height);
    let (x, y) = saved.map_or((1000, 500), |saved| (saved.x.min(1000), saved.y.min(1000)));
    let origin = |start, span, fraction| {
        snap(start + span * f64::from(fraction) / 1000.0, display.scale).clamp(start, start + span)
    };
    Rect {
        x: origin(work.x, work.width - width, x),
        y: origin(work.y, work.height - height, y),
        width,
        height,
    }
}

fn position_for(frame: Rect, displays: &[Display]) -> Option<Position> {
    let cx = frame.x + frame.width / 2.0;
    let cy = frame.y + frame.height / 2.0;
    let distance = |work: Rect| {
        let dx = cx - cx.clamp(work.x, work.right());
        let dy = cy - cy.clamp(work.y, work.top());
        dx.hypot(dy)
    };
    let chosen = displays
        .iter()
        .filter(|display| display.work.valid())
        .min_by(|a, b| distance(a.work).total_cmp(&distance(b.work)))?;
    let work = chosen.work;
    let ratio =
        |offset: f64, span: f64| (1000.0 * (offset / span.max(1.0)).clamp(0.0, 1.0)).round() as u16;
    Some(Position {
        display: chosen.id,
        x: ratio(frame.x - work.x, work.width - frame.width),
        y: ratio(frame.y - work.y, work.height - frame.height),
    })
}

struct Panel {
    native: NativePanel,
    label: Retained<NSTextField>,
    text: String,
    frame: Option<Rect>,
    drag_origin: Option<Rect>,
    drag_position: Option<Position>,
}

impl Panel {
    fn new(ctx: &Context) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let native = NativePanel::draggable(ctx, mtm, "Open Home from the floating bubble");
        let label = native.label(mtm, 11.0);
        Some(Self {
            native,
            label,
            text: String::new(),
            frame: None,
            drag_origin: None,
            drag_position: None,
        })
    }

    fn show(&mut self, frame: Rect, text: String) -> bool {
        if self.frame == Some(frame) && self.text == text && self.native.window.isVisible() {
            return false;
        }
        if self.frame != Some(frame) {
            self.native.resize(frame);
            self.label.setFrame(rect(
                0.0,
                (frame.height - 16.0).max(0.0) / 2.0,
                frame.width,
                16.0,
            ));
            self.frame = Some(frame);
        }
        if self.text != text {
            self.label.setStringValue(&NSString::from_str(&text));
            self.text = text;
        }
        self.native.show(
            frame.width.min(frame.height) / 2.0,
            CACornerMask::all(),
            true,
        );
        true
    }
}

#[derive(Default)]
pub(super) struct Bubble {
    panel: Option<Panel>,
    screens: Vec<Display>,
    sample_at: Option<Instant>,
}

#[derive(Default)]
pub(super) struct Update {
    pub(super) changed: bool,
    pub(super) opened: bool,
    pub(super) moved: Option<Position>,
}

#[derive(Serialize)]
pub(super) struct Status {
    visible: bool,
    key_window: bool,
    moving: bool,
    frame: Option<Rect>,
    text: Option<String>,
    accessibility: Option<AccessibleControl>,
}

impl Bubble {
    pub(super) fn update(
        &mut self,
        ctx: &Context,
        settings: Settings,
        reports: Option<&Reports>,
    ) -> Update {
        if !settings.enabled {
            self.screens.clear();
            self.sample_at = None;
            return Update {
                changed: self.panel.take().is_some(),
                ..Update::default()
            };
        }
        let now = Instant::now();
        let mut sample_at = self.sample_at.unwrap_or(now);
        if sample_at <= now {
            self.screens = displays()
                .into_iter()
                .map(|screen| screen.display)
                .collect();
            self.screens.retain(|screen| screen.work.valid());
            sample_at = now + RESAMPLE;
            self.sample_at = Some(sample_at);
        }
        ctx.request_repaint_after(sample_at.saturating_duration_since(now));
        if self.screens.is_empty() {
            return Update {
                changed: self.panel.take().is_some(),
                ..Update::default()
            };
        }
        if self.panel.is_none() {
            self.panel = Panel::new(ctx);
        }
        let Some(panel) = &mut self.panel else {
            return Update::default();
        };
        let mut moved = None;
        if let Some(motion) = panel.native.take_motion()
            && let Some(frame) = panel.frame
        {
            let start = *panel.drag_origin.get_or_insert(frame);
            panel.drag_position = position_for(
                Rect {
                    x: start.x + motion.dx,
                    y: start.y + motion.dy,
                    ..start
                },
                &self.screens,
            );
            if motion.finished {
                moved = panel.drag_position.take();
                panel.drag_origin = None;
            }
        }
        let position = moved.or(panel.drag_position).or(settings.position);
        let preferred = position.and_then(|position| position.display);
        let Some(display) = select_display(self.screens.iter().copied(), preferred) else {
            return Update::default();
        };
        let frame = placement(
            display,
            settings.layout.content,
            position.filter(|_| preferred.is_none() || display.id == preferred),
        );
        let text = settings.layout.text(reports).unwrap_or_else(|| "◉".into());
        let clicked = panel.native.take_click();
        Update {
            changed: panel.show(frame, text),
            opened: panel.native.take_press() || clicked,
            moved,
        }
    }

    pub(super) fn test_drag(&self, dx: f64, dy: f64, finished: bool) {
        if let Some(panel) = &self.panel {
            panel.native.test_drag(dx, dy, finished);
        }
    }

    pub(super) fn test_press(&self) {
        if let Some(panel) = &self.panel {
            panel.native.test_press();
        }
    }

    pub(super) fn status(&self) -> Status {
        let panel = self
            .panel
            .as_ref()
            .filter(|panel| panel.native.window.isVisible());
        Status {
            accessibility: panel.and_then(|panel| panel.native.accessible_control()),
            visible: panel.is_some(),
            key_window: panel.is_some_and(|panel| panel.native.window.isKeyWindow()),
            moving: panel.is_some_and(|panel| panel.drag_origin.is_some()),
            frame: panel.map(|panel| bounds(panel.native.window.frame())),
            text: panel.map(|panel| panel.label.stringValue().to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: u32, x: f64, width: f64, scale: f64) -> Display {
        Display {
            id: Some(id),
            work: Rect {
                x,
                y: -120.0,
                width,
                height: 640.0,
            },
            scale,
        }
    }

    #[test]
    fn position_stays_on_saved_display_after_readout_changes() {
        let main = display(1, 0.0, 960.0, 1.0);
        let left = display(2, -800.0, 800.0, 2.0);
        let dragged = Rect {
            x: -295.0,
            y: 20.0,
            width: 78.0,
            height: 34.0,
        };
        let position = position_for(dragged, &[main, left]).unwrap();
        assert_eq!(position.display, left.id);
        let restored = placement(left, Content::Tokens, Some(position));
        assert!((restored.x - dragged.x).abs() <= 0.5);
        assert!((restored.y - dragged.y).abs() <= 0.5);
        let wider = placement(left, Content::TokensAndCost, Some(position));
        assert!(wider.x >= left.work.x && wider.right() <= left.work.right());
    }

    #[test]
    fn outside_drag_clamps_to_nearest_display() {
        let main = display(1, 0.0, 960.0, 1.0);
        let left = display(2, -800.0, 800.0, 2.0);
        let dragged = Rect {
            x: -2000.0,
            y: 1000.0,
            width: 18.0,
            height: 34.0,
        };
        let position = position_for(dragged, &[main, left]).unwrap();
        assert_eq!(
            position,
            Position {
                display: Some(2),
                x: 0,
                y: 1000
            }
        );
        let clamped = placement(left, Content::Icon, Some(position));
        assert_eq!(clamped.x, left.work.x);
        assert_eq!(clamped.top(), left.work.top());
    }
}
