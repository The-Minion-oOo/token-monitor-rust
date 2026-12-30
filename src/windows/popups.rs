//! The one look of everything that opens over a page: menus, lists, calendars and hints.
//!
//! egui draws all of them with the frame of its style. At the end of each frame of a window that
//! frame becomes a pane of frosted glass, so no popup has to ask for it.

use super::appearance::Palette;
use super::dashboard_backdrop::transparency_allowed;
use super::glass::{Glass, Pane};
use crate::desktop_look::Look;
use eframe::egui::epaint::{RectShape, RoundedRect, tessellator::path::rounded_rectangle};
use eframe::egui::{
    self, Color32, Context, Frame, LayerId, Mesh, Order, Shadow, Shape, Stroke, StrokeKind, Ui,
    lerp,
};

const RADIUS: u8 = 7;
/// The hints of the Dashboard and its largest menu are rounder.
const DASHBOARD_HINT: u8 = 11;
pub(super) const DASHBOARD_MENU: u8 = 13;
/// How strong the light is at the top and at the bottom.
const SHINE: [f32; 2] = [0.075, 0.025];
/// Nothing else has it, so it also tells the frame of a popup from any other box.
const SHADOW: Shadow = Shadow {
    offset: [0, 10],
    blur: 28,
    spread: 0,
    color: Color32::from_black_alpha(51),
};

/// Gives the frames of all popups their colours and corners.
pub(super) fn style(visuals: &mut egui::Visuals, panel: Color32, line: Color32) {
    visuals.window_fill = panel;
    visuals.window_stroke = Stroke::new(1.0, line);
    visuals.menu_corner_radius = RADIUS.into();
    visuals.popup_shadow = SHADOW;
}

/// The frame of a menu whose lines have their own room at the sides.
pub(super) fn menu_frame(ui: &Ui) -> Frame {
    Frame::popup(ui.style()).inner_margin(4)
}

pub(super) fn install(ctx: &Context) {
    ctx.add_plugin(Popups::default());
}

#[derive(Default)]
struct Popups(Pane);

impl egui::Plugin for Popups {
    fn debug_name(&self) -> &'static str {
        "popups"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let layers = ctx.memory(|memory| memory.areas().visible_layer_ids());
        let over = |layer: &LayerId| matches!(layer.order, Order::Foreground | Order::Tooltip);
        let found: Vec<_> = ctx.graphics(|graphics| {
            let layers = layers.into_iter().filter(over);
            let framed = layers.filter_map(|layer| {
                let shapes = graphics.get(layer)?.all_entries();
                let mut shapes = shapes.enumerate();
                let (index, clip, (shadow, frame)) = shapes.find_map(|(index, shape)| {
                    Some((index, shape.clip_rect, framed(&shape.shape)?))
                })?;
                Some((layer, index, clip, shadow.clone(), frame.clone()))
            });
            framed.collect()
        });
        if found.is_empty() {
            return;
        }
        let palette = Palette::workspace(ui);
        let look = Look::of(ui);
        let dashboard = ctx.viewport_id() == super::dashboard_window::id();
        for (layer, index, clip, mut shadow, mut frame) in found {
            if dashboard && layer.order == Order::Tooltip {
                shadow.corner_radius = DASHBOARD_HINT.into();
                frame.corner_radius = DASHBOARD_HINT.into();
            }
            let pane = self.pane(&ctx, shadow, &frame, palette, look);
            let index = egui::layers::ShapeIdx(index);
            ctx.graphics_mut(|graphics| graphics.entry(layer).set(index, clip, pane));
        }
    }
}

/// The shadow and the box of a popup.
fn framed(shape: &Shape) -> Option<(&RectShape, &RectShape)> {
    let Shape::Vec(parts) = shape else {
        return None;
    };
    match &parts[..] {
        [Shape::Rect(shadow), Shape::Rect(frame)]
            if shadow.blur_width == f32::from(SHADOW.blur) =>
        {
            Some((shadow, frame))
        }
        _ => None,
    }
}

impl Popups {
    fn pane(
        &self,
        ctx: &Context,
        shadow: RectShape,
        frame: &RectShape,
        palette: Palette,
        look: Look,
    ) -> Shape {
        let (rect, corner) = (frame.rect, frame.corner_radius);
        let radius = f32::from(corner.nw);
        // A popup fades in.
        let fade = f32::from(frame.fill.a()) / 255.0;
        let glass = Glass {
            tint: palette.panel.gamma_multiply(0.46),
            light: look.overlay(1.0),
            shine: SHINE,
            radius,
            fade,
        };
        let glass = transparency_allowed()
            .then(|| self.0.around(ctx, rect, glass))
            .flatten();
        let mut parts = match glass {
            Some([page, glass]) => vec![page, shadow.into(), glass],
            None => {
                let solid = Shape::rect_filled(rect, corner, palette.panel.gamma_multiply(fade));
                vec![shadow.into(), solid, light(rect, radius, look, fade).into()]
            }
        };
        let faded = |color: Color32| color.gamma_multiply(fade);
        let line = Stroke::new(1.0, faded(look.line(0.22)));
        parts.push(RectShape::stroke(rect, corner, line, StrokeKind::Inside).into());
        // Light falls on the upper edge.
        let edge = Stroke::new(1.0, faded(look.overlay(0.1)));
        let across = rect.x_range().shrink(radius);
        parts.push(Shape::hline(across, rect.top() + 1.5, edge));
        Shape::Vec(parts)
    }
}

/// The light on a popup without glass.
fn light(rect: egui::Rect, radius: f32, look: Look, fade: f32) -> Mesh {
    let mut edge = Vec::new();
    rounded_rectangle(&mut edge, RoundedRect::new(rect, radius));
    let mut mesh = Mesh::default();
    for point in std::iter::once(&rect.center()).chain(&edge) {
        let down = (point.y - rect.top()) / rect.height().max(1.0);
        let light = look.overlay(lerp(SHINE[0]..=SHINE[1], down) * fade);
        mesh.colored_vertex(*point, light);
    }
    let count = edge.len() as u32;
    for index in 0..count {
        mesh.add_triangle(0, 1 + index, 1 + (index + 1) % count);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Id, Popup, RawInput, Rect, Tooltip, pos2, vec2};

    /// The corners and the outline of every popup that a page opens.
    fn drawn(add: impl FnMut(&mut Ui)) -> Vec<(u8, Color32)> {
        let ctx = Context::default();
        ctx.all_styles_mut(|style| {
            style.animation_time = 0.0;
            style.interaction.tooltip_delay = 0.0;
        });
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let line = Color32::from_white_alpha(56);
            ctx.style_mut_of(theme, |style| {
                super::style(&mut style.visuals, Color32::BLACK, line);
            });
        }
        install(&ctx);
        let mut add = add;
        let mut shapes = Vec::new();
        for _ in 0..4 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 600.0))),
                ..RawInput::default()
            };
            let mut output = ctx.run_ui(input, &mut add);
            output.textures_delta.clear();
            shapes = output.shapes;
        }
        let parts = shapes.into_iter().filter_map(|shape| match shape.shape {
            Shape::Vec(parts) => Some(parts),
            _ => None,
        });
        let line = |parts: Vec<Shape>| {
            let [.., Shape::Rect(line), Shape::LineSegment { .. }] = &parts[..] else {
                return None;
            };
            Some((line.corner_radius.nw, line.stroke.color))
        };
        parts.filter_map(line).collect()
    }

    #[test]
    fn menus_lists_and_hints_look_the_same() {
        let menu = drawn(|ui| {
            let button = ui.button("Menu");
            Popup::from_response(&button)
                .open(true)
                .show(|ui| ui.label("One"));
        });
        let own = drawn(|ui| {
            let button = ui.button("Menu");
            let frame = menu_frame(ui);
            let popup = Popup::from_response(&button).open(true).frame(frame);
            popup.show(|ui| ui.label("One"));
        });
        let hint = drawn(|ui| {
            let button = ui.button("Hint");
            Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), Id::unique("hint"), &button)
                .show(|ui| ui.label("One"));
        });
        assert_eq!(menu.len(), 1);
        assert_eq!(menu[0].0, RADIUS);
        assert_eq!(menu, own);
        assert_eq!(menu, hint);
        assert!(drawn(|ui| _ = ui.button("Nothing open")).is_empty());
    }
}
