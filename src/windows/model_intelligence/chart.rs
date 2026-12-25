//! The score of every model over its price.

use super::{Page, Press, galley};
use crate::desktop_look::{bold_font, font, rows};
use crate::desktop_plugins::model_intelligence::{Metric, Ranked};
use eframe::egui::{
    self, Align2, Color32, Key, Mesh, Modifiers, Pos2, Rect, Role, Sense, Shape, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

const HEIGHT: f32 = 280.0;

/// Where scores and prices are in the chart.
struct Scale {
    left: f32,
    right: f32,
    bottom: f32,
    score: [f64; 2],
    /// The decimal logarithms of the lowest and the highest price.
    price: [f64; 2],
}

impl Scale {
    fn new(rows: &[Ranked<'_>], metric: Metric, width: f32) -> (Self, f64) {
        let design = metric == Metric::Design;
        let step = if design { 100.0 } else { 10.0 };
        let (best, last) = (rows[0].score, rows[rows.len() - 1].score);
        let low = if design {
            (last / 100.0).floor() * 100.0
        } else {
            0.0
        };
        let prices = || rows.iter().map(|row| row.price.log10());
        let min = prices().fold(f64::INFINITY, f64::min) - 0.08;
        let max = prices().fold(f64::NEG_INFINITY, f64::max) + 0.1;
        let scale = Self {
            left: if design { 42.0 } else { 30.0 },
            right: width - 20.0,
            bottom: HEIGHT - 28.0,
            score: [low, (best / step).ceil() * step + step / 2.0],
            price: [min, max.max(min + 1.0)],
        };
        (scale, step)
    }

    fn x(&self, price: f64) -> f32 {
        let [min, max] = self.price;
        self.left + (self.right - self.left) * ((price.log10() - min) / (max - min)) as f32
    }

    fn y(&self, score: f64) -> f32 {
        let [low, high] = self.score;
        self.bottom - (self.bottom - 16.0) * ((score - low) / (high - low)) as f32
    }

    fn at(&self, row: &Ranked<'_>) -> Pos2 {
        pos2(self.x(row.price), self.y(row.score))
    }

    /// The prices on the axis, far enough apart for their labels.
    fn ticks(&self) -> Vec<f64> {
        let [min, max] = self.price;
        let mut ticks = Vec::new();
        let mut previous = -80.0;
        for exponent in min.floor() as i32..=max.floor() as i32 {
            for multiple in [1.0, 2.0, 5.0] {
                let value = if exponent < 0 {
                    multiple / 10_f64.powi(-exponent)
                } else {
                    multiple * 10_f64.powi(exponent)
                };
                let x = self.x(value);
                if x >= self.left && x <= self.right + 1.0 && x - previous >= 47.0 {
                    previous = x;
                    ticks.push(value);
                }
            }
        }
        ticks
    }
}

/// How early a model gets its label. Model A comes first, then B and the frontier.
fn priority(page: &Page<'_>, index: usize) -> u8 {
    match page.slot(index) {
        Some("A") => 3,
        Some(_) => 2,
        None => u8::from(page.rows[index].efficient),
    }
}

/// Finds room for the labels that were not placed yet. `base` is the line the text stands on.
struct Labels {
    /// The start and the end of each label, and its line.
    taken: Vec<[f32; 3]>,
    /// The points, and whether each one is model A or B.
    points: Vec<(Pos2, bool)>,
    left: f32,
    width: f32,
    bottom: f32,
}

impl Labels {
    fn place(&mut self, size: f32, candidates: &[(f32, f32)]) -> Option<Pos2> {
        if size > self.width - self.left - 5.0 {
            return None;
        }
        candidates.iter().find_map(|&(offset, base)| {
            let start = offset.min(self.width - size - 2.0).max(self.left + 2.0);
            let end = start + size;
            let covered = self.taken.iter().any(|[from, to, line]| {
                (base - line).abs() < 17.0 && start < to + 9.0 && end > from - 9.0
            });
            let crossed = self.points.iter().any(|(point, chosen)| {
                let reach = if *chosen { 16.0 } else { 11.0 };
                (point.y - base + 4.0).abs() < reach && point.x > start - 8.0 && point.x < end + 8.0
            });
            if base < 11.0 || base > self.bottom - 3.0 || covered || crossed {
                return None;
            }
            self.taken.push([start, end, base]);
            Some(pos2(start, base))
        })
    }
}

/// The offsets and lines to try for the label of a point, best first.
fn candidates(size: f32, at: Pos2, slot: Option<&str>, other: Option<Pos2>) -> Vec<(f32, f32)> {
    let (x, y) = (at.x, at.y);
    let mut places = vec![(x - size / 2.0, y - 21.0)];
    if slot == Some("A")
        && let Some(other) = other
        && (x - other.x).abs() < size + 30.0
        && (y - other.y).abs() < 20.0
    {
        let start = if x < other.x { x - size + 6.0 } else { x - 6.0 };
        places.insert(0, (start, y - 21.0));
    }
    if slot.is_some() {
        places.extend([
            (x - size, y - 21.0),
            (x, y - 21.0),
            (x - size - 17.0, y + 4.0),
            (x + 17.0, y + 4.0),
            (x - size / 2.0, y + 29.0),
            (x - size / 2.0, y - 42.0),
        ]);
    }
    places
}

pub(super) fn draw(
    ui: &mut Ui,
    page: &Page<'_>,
    provider: Option<&str>,
    press: &mut Option<Press>,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    if page.rows.is_empty() || width < 80.0 {
        return;
    }
    let look = page.look;
    let (scale, step) = Scale::new(&page.rows, page.metric, width);
    let origin = rect.min.to_vec2();
    let ink = look.line(0.55);
    let painter = ui.painter().clone();
    let small = font(ui, 10.0);
    let mut score = scale.score[0];
    while score <= scale.score[1] {
        let y = rect.top() + scale.y(score);
        let line = rect.left() + scale.left..=rect.right() - 8.0;
        painter.hline(line, y, Stroke::new(1.0, look.line(0.07)));
        let at = pos2(rect.left() + scale.left - 9.0, y);
        painter.text(at, Align2::RIGHT_CENTER, score, small.clone(), ink);
        score += step;
    }
    for value in scale.ticks() {
        let at = pos2(scale.x(value), scale.bottom + 17.5) + origin;
        painter.text(
            at,
            Align2::CENTER_CENTER,
            page.money(value),
            small.clone(),
            ink,
        );
    }
    frontier(&painter, page, &scale, origin);
    let mut order: Vec<usize> = (0..page.rows.len()).collect();
    order.sort_by_key(|index| std::cmp::Reverse(priority(page, *index)));
    draw_labels(ui, page, &scale, origin, width, &order);
    draw_points(ui, page, &scale, rect, provider, &order, press);
}

/// The line through the models that no cheaper one beats, over a fading area.
fn frontier(painter: &egui::Painter, page: &Page<'_>, scale: &Scale, origin: egui::Vec2) {
    let efficient = page.rows.iter().rev().filter(|row| row.efficient);
    let line: Vec<_> = efficient.map(|row| scale.at(row) + origin).collect();
    let bottom = scale.bottom + origin.y;
    let top = line.iter().map(|at| at.y).fold(f32::INFINITY, f32::min);
    let chart = page.palette.chart;
    let mut area = Mesh::default();
    for at in &line {
        let strength = 0.18 * (bottom - at.y) / (bottom - top).max(1.0);
        area.colored_vertex(*at, page.look.tint(chart, strength));
        area.colored_vertex(pos2(at.x, bottom), Color32::TRANSPARENT);
    }
    for left in 0..line.len().saturating_sub(1) as u32 * 2 {
        area.add_triangle(left, left + 1, left + 2);
    }
    painter.add(area);
    painter.add(Shape::line(line, Stroke::new(2.0, chart)));
}

fn draw_labels(
    ui: &Ui,
    page: &Page<'_>,
    scale: &Scale,
    origin: egui::Vec2,
    width: f32,
    order: &[usize],
) {
    let look = page.look;
    let points = page.rows.iter().enumerate();
    let points = points.map(|(index, row)| (scale.at(row), page.slot(index).is_some()));
    let mut labels = Labels {
        taken: Vec::new(),
        points: points.collect(),
        left: scale.left,
        width,
        bottom: scale.bottom,
    };
    let other = page.reference.map(|index| scale.at(&page.rows[index]));
    for &index in order {
        if priority(page, index) == 0 {
            break;
        }
        let row = &page.rows[index];
        let slot = page.slot(index);
        // Without room for the name the letter of a chosen model stays.
        for name in [Some(&row.model.name), None] {
            if name.is_none() && slot.is_none() {
                break;
            }
            let mut job = egui::text::LayoutJob::default();
            let format = |font| egui::TextFormat::simple(font, look.text);
            if let Some(slot) = slot {
                let slot = match name {
                    Some(_) => format!("{slot} · "),
                    None => slot.to_owned(),
                };
                job.append(&slot, 0.0, format(bold_font(ui, 11.0)));
            }
            if let Some(name) = name {
                job.append(name, 0.0, format(bold_font(ui, 11.0)));
            }
            let label = ui.painter().layout_job(job);
            let size = label.size();
            let places = candidates(size.x, scale.at(row), slot, other);
            if let Some(at) = labels.place(size.x, &places) {
                let at = at + origin - vec2(0.0, size.y * 0.8);
                ui.painter().galley(at, label, look.text);
                break;
            }
        }
    }
}

/// One point, which can stand for several models with the same price and score.
struct Point {
    at: Pos2,
    models: Vec<usize>,
    /// How early the first of them is labeled.
    priority: u8,
}

fn points(page: &Page<'_>, scale: &Scale, order: &[usize]) -> Vec<Point> {
    let mut points: Vec<Point> = Vec::new();
    for &index in order {
        let row = &page.rows[index];
        let same = points.iter_mut().find(|point| {
            let first = &page.rows[point.models[0]];
            (first.price, first.score) == (row.price, row.score)
        });
        match same {
            Some(point) => point.models.push(index),
            None => points.push(Point {
                at: scale.at(row),
                models: vec![index],
                priority: priority(page, index),
            }),
        }
    }
    points
}

fn draw_points(
    ui: &mut Ui,
    page: &Page<'_>,
    scale: &Scale,
    rect: Rect,
    provider: Option<&str>,
    order: &[usize],
    press: &mut Option<Press>,
) {
    let look = page.look;
    let points = points(page, scale, order);
    let ids: Vec<_> = points
        .iter()
        .map(|point| {
            let first = &page.rows[point.models[0]];
            let key = (first.price.to_bits(), first.score.to_bits());
            ui.make_persistent_id(("model-intelligence-point", key))
        })
        .collect();
    let focused = ids
        .iter()
        .position(|id| ui.memory(|memory| memory.has_focus(*id)));
    let target = focused.and_then(|focused| next_point(ui, page, &points, ids[focused], focused));
    // The chosen models are drawn last, above the others.
    for (index, point) in points.iter().enumerate().rev() {
        let first = &page.rows[point.models[0]];
        let slot = page.slot(point.models[0]);
        let color = page.color(first.model);
        let center = point.at + rect.min.to_vec2();
        // Only one point can be reached with Tab. The arrow keys move between them.
        let sense = if slot == Some("A") || focused == Some(index) || target == Some(index) {
            Sense::click()
        } else {
            Sense::CLICK | Sense::HOVER
        };
        let place = Rect::from_center_size(center, vec2(12.0, 12.0));
        let button = ui.interact(place, ids[index], sense);
        let mut models = point.models.clone();
        models.sort_by(|a, b| page.rows[*a].model.id.cmp(&page.rows[*b].model.id));
        let names: Vec<_> = models
            .iter()
            .map(|index| page.rows[*index].model.name.as_str())
            .collect();
        let names = names.join(" / ");
        let price = page.money(first.price);
        button.widget_info(|| {
            let label = format!("{names} · {} · {price}", first.score);
            WidgetInfo::selected(Role::Button, true, slot == Some("A"), label)
        });
        let lit = button.hovered() || button.has_focus();
        let elsewhere = provider.is_some_and(|provider| {
            let mut vendors = models.iter().map(|index| page.rows[*index].model.vendor());
            !vendors.any(|vendor| vendor == provider)
        });
        let used = models
            .iter()
            .any(|index| page.used(page.rows[*index].model).is_some());
        let dim = elsewhere || page.profile.is_some() && !used;
        let painter = ui.painter();
        if let Some(slot) = slot {
            let ring = Stroke::new(2.0, color);
            if slot == "A" {
                painter.circle_stroke(center, 10.0, ring);
            } else {
                rows::dashed_ring(painter, center, 10.0, ring);
            }
        }
        let prominent = point.priority > 0 || lit;
        let strength = if prominent || used { 1.0 } else { 0.65 };
        let strength = strength * if dim && !lit { 0.22 } else { 1.0 };
        let radius = if prominent { 5.5 } else { 4.0 };
        painter.circle_filled(center, radius, color.gamma_multiply(strength));
        if lit {
            painter.circle_stroke(center, 8.0, Stroke::new(2.0, look.text));
            let corner = pos2(center.x, rect.top() + scale.bottom);
            let path = [pos2(rect.left() + scale.left, center.y), center, corner];
            let line = Stroke::new(1.0, look.text.gamma_multiply(0.38));
            painter.extend(Shape::dashed_line(&path, line, 3.0, 4.0));
            egui::Tooltip::for_widget(&button)
                .gap(6.0)
                .width(270.0)
                .show(|ui| tooltip(ui, page, &models, &names, &price));
        }
        if target == Some(index) {
            button.request_focus();
        }
        if button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            // Another click goes to the next model at the same place.
            let active = models.iter().position(|index| Some(*index) == page.active);
            let next = models[active.map_or(0, |active| active + 1) % models.len()];
            *press = Some(Press::Pick(page.rows[next].model.id.clone()));
        }
    }
}

/// The point that an arrow key moves the focus to, in the order of the prices.
fn next_point(
    ui: &Ui,
    page: &Page<'_>,
    points: &[Point],
    id: egui::Id,
    focused: usize,
) -> Option<usize> {
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..Default::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
    let forward = ui.input_mut(|input| {
        let mut pressed = |key| input.consume_key(Modifiers::NONE, key);
        if pressed(Key::ArrowLeft) || pressed(Key::ArrowUp) {
            Some(false)
        } else {
            (pressed(Key::ArrowRight) || pressed(Key::ArrowDown)).then_some(true)
        }
    })?;
    let price = |point: &usize| page.rows[points[*point].models[0]].price;
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|a, b| price(a).total_cmp(&price(b)));
    let at = order.iter().position(|point| *point == focused)?;
    let step = if forward { 1 } else { order.len() - 1 };
    Some(order[(at + step) % order.len()])
}

fn tooltip(ui: &mut Ui, page: &Page<'_>, models: &[usize], names: &str, price: &str) {
    let look = page.look;
    let first = &page.rows[models[0]];
    let words = &page.words;
    ui.spacing_mut().item_spacing.y = 4.0;
    let mark = if models.len() == 1 { 20.0 } else { 0.0 };
    let title = galley(ui, names, 12.0, true, look.text, 250.0 - mark);
    let size = title.size() + vec2(mark, 0.0);
    let (rect, label) = ui.allocate_exact_size(size, Sense::hover());
    label.widget_info(|| WidgetInfo::labeled(Role::Label, true, names));
    if mark > 0.0 {
        let at = pos2(rect.left() + 6.0, rect.top() + title.rows[0].height() / 2.0);
        page.mark(ui, first.model, at, 12.0, page.color(first.model));
    }
    let title: Arc<_> = title;
    ui.painter()
        .galley(rect.min + vec2(mark, 0.0), title, look.text);
    let unit = if page.metric == Metric::Design {
        "Elo"
    } else {
        words.score
    };
    let details = format!(
        "#{}  ·  {unit} {}  ·  {} {price}",
        first.position, first.score, words.price
    );
    super::text(ui, details, 12.0, false, look.readable());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::{rank, tests::models};

    #[test]
    fn prices_are_spread_evenly_by_their_logarithm() {
        let models = models();
        let rows = rank(&models, Metric::Intelligence);
        let (scale, step) = Scale::new(&rows, Metric::Intelligence, 600.0);
        assert_eq!((step, scale.score), (10.0, [0.0, 65.0]));
        assert_eq!(scale.y(0.0), 252.0);
        assert_eq!(scale.y(65.0), 16.0);
        let step = scale.x(0.4) - scale.x(0.2);
        assert!((scale.x(8.0) - scale.x(4.0) - step).abs() < 0.01);
        let ticks = scale.ticks();
        assert_eq!(ticks, [0.2, 0.5, 1.0, 2.0, 5.0, 10.0]);

        let rows = rank(&models, Metric::Design);
        let (scale, step) = Scale::new(&rows, Metric::Design, 600.0);
        assert_eq!(
            (step, scale.score, scale.left),
            (100.0, [1200.0, 1450.0], 42.0)
        );
    }

    #[test]
    fn labels_keep_clear_of_each_other_and_of_the_points() {
        let points = vec![(pos2(100.0, 100.0), true), (pos2(110.0, 80.0), false)];
        let mut labels = Labels {
            taken: Vec::new(),
            points,
            left: 30.0,
            width: 400.0,
            bottom: 252.0,
        };
        // The second point is in the way above the first one, so the label moves to the left.
        let places = candidates(60.0, pos2(100.0, 100.0), Some("A"), None);
        assert_eq!(labels.place(60.0, &places), Some(pos2(40.0, 79.0)));
        // A label without a letter has one place only.
        let places = candidates(60.0, pos2(110.0, 80.0), None, None);
        assert_eq!(places.len(), 1);
        assert!(labels.place(60.0, &places).is_some());
        assert!(labels.place(60.0, &places).is_none());
        assert!(labels.place(500.0, &places).is_none());
    }
}
