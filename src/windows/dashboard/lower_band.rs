use super::{Palette, Ui};
use eframe::egui::{self, Rect, pos2, vec2};
use serde::Serialize;

const GAP: f32 = 14.0;
const MINIMUM_CONTENT_HEIGHT: f32 = 288.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(in crate::windows) struct LayoutEvidence {
    pub(super) viewport: [f32; 2],
    pub(super) pixels_per_point: f32,
    pub(super) summary_bottom: Option<f32>,
    pub(super) work: [f32; 4],
    pub(super) attribution: [f32; 4],
}

pub(super) fn centered(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    let width = (ui.available_width() - GAP).clamp(0.0, 1336.0);
    ui.vertical_centered(|ui| {
        ui.allocate_ui_with_layout(
            vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            draw,
        );
    });
}

pub(super) fn draw(
    ui: &mut Ui,
    work: impl FnOnce(&mut Ui),
    attribution: impl FnOnce(&mut Ui),
) -> [Rect; 2] {
    let top = ui.available_rect_before_wrap().min;
    let side_by_side = ui.ctx().viewport_rect().width() > 960.0;
    let full_width = ui.available_width();
    let width = if side_by_side {
        (full_width - GAP) * 0.5
    } else {
        full_width
    };
    let mut first = panel_scope(
        ui,
        "work",
        Rect::from_min_size(top, vec2(width, ui.available_height())),
    );
    let mut work_panel = start(&mut first, work);
    let areas = if side_by_side {
        let start_at = top + vec2(width + GAP, 0.0);
        let right_bounds = Rect::from_min_size(start_at, vec2(width, ui.available_height()));
        let mut second = panel_scope(ui, "attribution", right_bounds);
        let mut attribution_panel = start(&mut second, attribution);
        let bottom = work_panel
            .content_ui
            .min_rect()
            .bottom()
            .max(attribution_panel.content_ui.min_rect().bottom());
        work_panel.content_ui.expand_to_include_y(bottom);
        attribution_panel.content_ui.expand_to_include_y(bottom);
        [
            work_panel.end(&mut first).rect,
            attribution_panel.end(&mut second).rect,
        ]
    } else {
        let first_rect = work_panel.end(&mut first).rect;
        let start_at = pos2(top.x, first_rect.bottom() + GAP);
        let below = Rect::from_min_max(
            start_at,
            pos2(top.x + width, ui.max_rect().bottom().max(start_at.y)),
        );
        let mut second = panel_scope(ui, "attribution", below);
        [
            first_rect,
            start(&mut second, attribution).end(&mut second).rect,
        ]
    };
    ui.advance_cursor_after_rect(areas[0].union(areas[1]));
    areas
}

fn panel_scope(ui: &mut Ui, name: &'static str, bounds: Rect) -> Ui {
    ui.new_child(
        egui::UiBuilder::new()
            .scope_id(ui.make_persistent_id(("dashboard-lower-panel", name)))
            .max_rect(bounds)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    )
}

fn start(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) -> egui::containers::frame::Prepared {
    let palette = Palette::workspace(ui);
    let frame = egui::Frame::new()
        .fill(palette.card)
        .stroke(egui::Stroke::new(
            1.0,
            palette.secondary.gamma_multiply(0.17),
        ))
        .corner_radius(9)
        .inner_margin(egui::Margin::symmetric(18, 15));
    let mut panel = frame.begin(ui);
    panel
        .content_ui
        .set_min_width(panel.content_ui.available_width());
    panel.content_ui.set_min_height(MINIMUM_CONTENT_HEIGHT);
    draw(&mut panel.content_ui);
    panel
}

impl LayoutEvidence {
    pub(super) fn capture(
        ui: &Ui,
        summary_bottom: Option<f32>,
        [work, attribution]: [Rect; 2],
    ) -> Self {
        let viewport = ui.ctx().viewport_rect();
        let dimensions = |rect: Rect| {
            [
                rect.left() - viewport.left(),
                rect.top() - viewport.top(),
                rect.width(),
                rect.height(),
            ]
        };
        Self {
            viewport: [viewport.width(), viewport.height()],
            pixels_per_point: ui.ctx().pixels_per_point(),
            summary_bottom: summary_bottom.map(|bottom| bottom - viewport.top()),
            work: dimensions(work),
            attribution: dimensions(attribution),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_reflow_without_changing_the_control_ids() {
        let ctx = egui::Context::default();
        let frame = |width| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 900.0))),
                ..Default::default()
            };
            let mut result = None;
            let mut output = ctx.run_ui(input, |ui| {
                let mut work_id = egui::Id::NULL;
                let mut attribution_id = egui::Id::NULL;
                let rects = draw(
                    ui,
                    |ui| {
                        work_id = ui.button("Open workspace").id;
                        ui.add_space(320.0);
                    },
                    |ui| attribution_id = ui.button("Open model").id,
                );
                result = Some((rects, [work_id, attribution_id]));
            });
            output.textures_delta.clear();
            result.unwrap()
        };
        let ([work, attribution], wide_ids) = frame(1120.0);
        assert_eq!(work.top(), attribution.top());
        assert_eq!(work.height(), attribution.height());
        assert_eq!(work.width(), attribution.width());
        assert_eq!(attribution.left() - work.right(), GAP);
        let ([work, attribution], compact_ids) = frame(760.0);
        assert_eq!(work.left(), attribution.left());
        assert_eq!(work.width(), attribution.width());
        assert_eq!(attribution.top() - work.bottom(), GAP);
        assert!(work.height() >= 320.0 && attribution.height() >= 320.0);
        assert_eq!(wide_ids, compact_ids);
    }
}
