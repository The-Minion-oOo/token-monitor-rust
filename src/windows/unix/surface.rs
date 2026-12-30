//! The surface module for Linux: pictures drawn in memory, and small windows of the app through X11.

mod canvas;
#[path = "../surface/shared.rs"]
mod shared;
mod x11;

pub(super) use super::native::POINT;
pub(super) use canvas::{Canvas, Face, Font, HDC, RECT, clip, coverage, fill, pixels, rect, text};
pub(super) use shared::{
    Display, Message, Rect, Unseen, WHEEL_STEP, in_front, place_cursor, px, select_display,
    set_animations, uncovered,
};
use shared::{chosen_animations, placed_cursor};
pub(super) use x11::*;

/// For an error before there is any window.
pub(super) fn show_error(message: &str) {
    crate::warn(message);
}

pub(super) fn client_animations_enabled() -> bool {
    chosen_animations().unwrap_or(true)
}

pub(super) fn display_scale(display: &Display) -> Option<eframe::egui::Vec2> {
    Some(eframe::egui::Vec2::splat(display.dpi as f32 / 96.0))
}

pub(super) fn cursor() -> Option<POINT> {
    let placed = placed_cursor().map(|(x, y)| POINT { x, y });
    placed.or_else(x11::pointer)
}
