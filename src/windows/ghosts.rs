//! The outline of a list in place of its rows while there are none.

use crate::desktop_look::{Look, scaled};
use eframe::egui::{self, Align2, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// Draws the parts of a list at their distance from its left upper corner. The lower ones fade.
pub(super) struct Ghosts<'a> {
    ui: &'a Ui,
    area: Rect,
    zoom: f32,
}

impl Ghosts<'_> {
    /// The strength at this height.
    fn fade(&self, y: f32) -> f32 {
        let share = (y - self.area.top()) / self.area.height().max(1.0);
        1.0 - 0.7 * ((share - 0.35) / 0.65).clamp(0.0, 1.0)
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        let left = match x < 0.0 {
            true => self.area.right() + x * self.zoom,
            false => self.area.left() + x * self.zoom,
        };
        pos2(left, self.area.top() + y * self.zoom)
    }

    /// A text of this size. A place below zero counts from the right side to its left end.
    pub(super) fn text(&self, [x, y]: [f32; 2], [width, height]: [f32; 2]) {
        self.fill([x, y], [width, height], 4.0, 0.09);
    }

    /// The text below another one.
    pub(super) fn below(&self, [x, y]: [f32; 2], width: f32) {
        self.fill([x, y], [width, 6.0], 4.0, 0.063);
    }

    fn fill(&self, [x, y]: [f32; 2], size: [f32; 2], corner: f32, strength: f32) {
        let rect = Rect::from_min_size(self.at(x, y), vec2(size[0], size[1]) * self.zoom);
        let color = Look::of(self.ui).line(strength * self.fade(rect.center().y));
        self.ui.painter().rect_filled(rect, corner, color);
    }

    pub(super) fn dot(&self, [x, y]: [f32; 2], radius: f32) {
        let center = self.at(x, y);
        let color = Look::of(self.ui).line(0.09 * self.fade(center.y));
        self.ui
            .painter()
            .circle_filled(center, radius * self.zoom, color);
    }

    /// The bar of a row over the whole width, and the line below it.
    fn bar(&self, y: f32, line: f32) {
        let width = self.area.width() / self.zoom;
        self.fill([0.0, y], [width, 5.0], 3.0, 0.06);
        self.fill([0.0, line], [width, 1.0], 0.0, 0.06);
    }

    /// The card of a service with so many plans.
    fn service(&self, top: f32, height: f32, wide: bool, plans: usize) {
        let size = vec2(self.area.width(), height * self.zoom);
        let card = Align2::LEFT_TOP.anchor_size(self.at(0.0, top), size);
        let look = Look::of(self.ui);
        let fade = self.fade(card.top());
        let edge = Stroke::new(1.0, look.line(0.08 * fade));
        let painter = self.ui.painter();
        painter.rect(
            card,
            12,
            look.overlay(0.035 * fade),
            edge,
            StrokeKind::Inside,
        );
        let [name, about, title] = if wide {
            [92.0, 96.0, 148.0]
        } else {
            [68.0, 72.0, 112.0]
        };
        self.fill([12.0, top + 10.0], [28.0, 28.0], 8.0, 0.09);
        self.text([50.0, top + 16.5], [name, 7.0]);
        self.below([50.0, top + 25.5], about);
        self.text([-46.0, top + 16.5], [34.0, 7.0]);
        self.text([-36.0, top + 25.5], [24.0, 6.0]);
        for plan in 0..plans {
            let top = top + 56.0 + 36.0 * plan as f32;
            self.text([12.0, top], [title, 8.0]);
            self.below([12.0, top + 10.0], about);
            self.text([-76.0, top + 4.5], [34.0, 7.0]);
            let ring = self.at(-23.0, top + 8.0);
            let color = look.line(0.09 * self.fade(ring.y));
            painter.circle_stroke(ring, 9.5 * self.zoom, Stroke::new(2.0, color));
        }
    }
}

/// Room for a list this high, drawn by `paint`.
pub(super) fn list(ui: &mut Ui, height: f32, paint: impl FnOnce(&Ghosts<'_>)) {
    let zoom = scaled(ui, 1.0);
    let size = vec2(ui.available_width(), height * zoom);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(area) {
        paint(&Ghosts { ui, area, zoom });
    }
}

/// The width of a part in every second row.
fn even(index: usize, wide: f32, short: f32) -> f32 {
    if index.is_multiple_of(2) { wide } else { short }
}

/// Tools or models on Home.
pub(super) fn home_usage(ui: &mut Ui) {
    list(ui, 51.6, |ghosts| {
        for index in 0..3 {
            let top = 19.2 * index as f32;
            ghosts.dot([5.0, top + 6.6], 4.0);
            ghosts.text([18.0, top + 3.8], [even(index, 92.0, 68.0), 7.0]);
            ghosts.text([-73.0, top + 3.9], [34.0, 7.0]);
            ghosts.text([-24.0, top + 4.1], [24.0, 6.0]);
        }
    });
}

pub(super) fn home_sessions(ui: &mut Ui) {
    list(ui, 51.6, |ghosts| {
        for index in 0..3 {
            let top = 19.2 * index as f32;
            ghosts.dot([5.0, top + 6.6], 4.0);
            ghosts.text([34.0, top + 3.3], [even(index, 148.0, 112.0), 8.0]);
            ghosts.text([-73.0, top + 4.2], [24.0, 6.0]);
            ghosts.text([-34.0, top + 3.9], [34.0, 7.0]);
        }
    });
}

pub(super) fn projects(ui: &mut Ui) {
    list(ui, 234.0, |ghosts| {
        for index in 0..4 {
            let top = 61.0 * index as f32;
            ghosts.dot([4.0, top + 14.0], 4.0);
            ghosts.text([16.0, top + 4.6], [even(index, 92.0, 68.0), 7.0]);
            ghosts.below([16.0, top + 19.5], even(index, 96.0, 72.0));
            ghosts.text([-34.0, top + 4.6], [34.0, 7.0]);
            ghosts.text([-24.0, top + 19.5], [24.0, 6.0]);
            ghosts.bar(top + 35.0, top + 50.0);
        }
    });
}

pub(super) fn sessions(ui: &mut Ui) {
    list(ui, 266.0, |ghosts| {
        for index in 0..4 {
            let top = 69.0 * index as f32;
            ghosts.dot([4.0, top + 4.0], 4.0);
            ghosts.text([15.0, top + 4.6], [even(index, 92.0, 68.0), 7.0]);
            for line in [18.5, 31.5] {
                ghosts.below([15.0, top + line], even(index, 96.0, 72.0));
            }
            ghosts.text([-34.0, top + 3.6], [34.0, 7.0]);
            ghosts.text([-24.0, top + 18.3], [24.0, 6.0]);
            ghosts.bar(top + 44.0, top + 58.0);
        }
    });
}

/// The place of a chart: a shade that gets stronger towards its lower edge.
pub(super) fn plot(ui: &Ui, rect: Rect) {
    let look = Look::of(ui);
    let mut fade = egui::Mesh::default();
    let top = rect.bottom() - rect.height() * 0.7;
    fade.colored_vertex(pos2(rect.left(), top), egui::Color32::TRANSPARENT);
    fade.colored_vertex(pos2(rect.right(), top), egui::Color32::TRANSPARENT);
    fade.colored_vertex(rect.right_bottom(), look.line(0.06));
    fade.colored_vertex(rect.left_bottom(), look.line(0.06));
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(fade));
    let line = Stroke::new(1.0, look.line(0.12));
    ui.painter().hline(rect.x_range(), rect.bottom(), line);
}

/// The trend on Home with the dates below it.
pub(super) fn trend(ui: &mut Ui) {
    list(ui, 82.0, |ghosts| {
        let end = ghosts.at(0.0, 70.0).y;
        plot(ghosts.ui, ghosts.area.with_max_y(end));
        let middle = ghosts.area.width() / ghosts.zoom / 2.0;
        for x in [0.0, middle - 12.0, -24.0] {
            ghosts.text([x, 76.0], [24.0, 6.0]);
        }
    });
}

pub(super) fn services(ui: &mut Ui) {
    list(ui, 216.0, |ghosts| {
        ghosts.service(0.0, 122.0, true, 2);
        ghosts.service(130.0, 86.0, false, 1);
    });
}
