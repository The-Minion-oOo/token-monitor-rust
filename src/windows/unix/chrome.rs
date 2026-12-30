//! The frame of a window without system decorations. Linux leaves its edges to the app, and
//! winit asks the desktop for the rest.

use super::super::native::HWND;
use super::CaptionPixels;
use eframe::egui::{
    self, Context, CursorIcon, Order, Rect, ResizeDirection, Sense, ViewportCommand,
};

/// Only Windows has a taskbar to stay above.
pub(super) mod taskbar {
    use super::HWND;

    pub(in crate::windows::chrome) struct Above(HWND);

    impl Above {
        pub(in crate::windows::chrome) fn open(_window: HWND) -> Option<Self> {
            None
        }

        pub(in crate::windows::chrome) fn window(&self) -> HWND {
            self.0
        }
    }
}

pub(in crate::windows) fn decorate(_window: HWND) {}

pub(super) fn install_frame(_window: HWND) {}

/// Returns whether the desktop can be asked for it.
pub(super) fn skip_taskbar(_frame: &eframe::Frame, _hidden: bool) -> bool {
    false
}

/// `move_handle` and [`edges`] do on Linux what Windows does with these.
pub(super) fn set_caption(_window: HWND, _caption: CaptionPixels) -> bool {
    true
}

/// Lets the pointer resize the window at its edges and corners. Goes after everything else in it.
pub(in crate::windows) fn edges(ctx: &Context) {
    use ResizeDirection::*;

    const EDGE: f32 = 5.0;
    const CORNER: f32 = 12.0;
    let zoom = ctx.zoom_factor();
    let (edge, corner) = (EDGE / zoom, CORNER / zoom);
    let window = ctx.viewport_rect();
    let fixed = ctx.input(|input| {
        let view = input.viewport();
        view.maximized == Some(true) || view.fullscreen == Some(true)
    });
    if fixed || window.width() < 4.0 * corner || window.height() < 4.0 * corner {
        return;
    }
    let Rect { min, max } = window;
    let area = |x0, y0, x1, y1| Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
    let places = [
        (
            North,
            CursorIcon::ResizeNorth,
            area(min.x + corner, min.y, max.x - corner, min.y + edge),
        ),
        (
            South,
            CursorIcon::ResizeSouth,
            area(min.x + corner, max.y - edge, max.x - corner, max.y),
        ),
        (
            West,
            CursorIcon::ResizeWest,
            area(min.x, min.y + corner, min.x + edge, max.y - corner),
        ),
        (
            East,
            CursorIcon::ResizeEast,
            area(max.x - edge, min.y + corner, max.x, max.y - corner),
        ),
        (
            NorthWest,
            CursorIcon::ResizeNorthWest,
            area(min.x, min.y, min.x + corner, min.y + corner),
        ),
        (
            NorthEast,
            CursorIcon::ResizeNorthEast,
            area(max.x - corner, min.y, max.x, min.y + corner),
        ),
        (
            SouthWest,
            CursorIcon::ResizeSouthWest,
            area(min.x, max.y - corner, min.x + corner, max.y),
        ),
        (
            SouthEast,
            CursorIcon::ResizeSouthEast,
            area(max.x - corner, max.y - corner, max.x, max.y),
        ),
    ];
    for (direction, cursor, place) in places {
        let id = egui::Id::unique("window-edge").with(cursor as u8);
        let edge = egui::Area::new(id)
            .order(Order::Tooltip)
            .fixed_pos(place.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.allocate_exact_size(place.size(), Sense::drag()).1
            })
            .inner
            .on_hover_and_drag_cursor(cursor);
        if edge.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}
