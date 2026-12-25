//! Cheaper alternatives, a shortlist and the score history of the chosen models.

use super::{Page, Press, button, galley, percentage, select, text};
use crate::desktop_plugins::model_intelligence::{Metric, Ranked, Scores, alternatives};
use crate::windows::activity_home::chart_key_delta;
use eframe::egui::{
    self, Align, Color32, Layout, Mesh, Rect, Role, Sense, Shape, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};

/// Models A and B and three more.
const SHORTLIST: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Alternatives,
    Shortlist,
    History,
}

#[derive(Default)]
pub(super) struct View {
    mode: Option<Mode>,
    /// The models of the shortlist after A and B.
    pins: Vec<String>,
}

/// The models of the shortlist, as places in the ranking.
fn shortlist(page: &Page<'_>, pins: &[String]) -> Vec<usize> {
    let mut picked: Vec<usize> = [page.active, page.reference]
        .into_iter()
        .flatten()
        .collect();
    for pin in pins {
        let row = page.rows.iter().position(|row| row.model.id == *pin);
        if let Some(row) = row.filter(|row| !picked.contains(row)) {
            picked.push(row);
        }
    }
    picked.truncate(SHORTLIST);
    picked
}

pub(super) fn draw(ui: &mut Ui, page: &Page<'_>, view: &mut View, press: &mut Option<Press>) {
    let Some(active) = page.active else {
        return;
    };
    let words = &page.words;
    let picked = shortlist(page, &view.pins);
    let modes = [
        (Mode::Alternatives, words.alternatives.to_owned()),
        (
            Mode::Shortlist,
            format!("{}  {}/{SHORTLIST}", words.shortlist, picked.len()),
        ),
        (Mode::History, words.history.to_owned()),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for (mode, label) in modes {
            let open = view.mode == Some(mode);
            let tab = button(ui, &label, &label, Some(open));
            ui.ctx()
                .accesskit_node_builder(tab.id, |node| node.set_expanded(open));
            if tab.clicked() {
                view.mode = (!open).then_some(mode);
            }
        }
    });
    let Some(mode) = view.mode else {
        return;
    };
    ui.add_space(14.0);
    match mode {
        Mode::Alternatives => cheaper(ui, page, &page.rows[active], press),
        Mode::Shortlist => cards(ui, page, &picked, &mut view.pins),
        Mode::History => history(ui, page, &page.rows[active]),
    }
    ui.add_space(6.0);
}

/// The logo and the name of a model in at most `width`.
fn model_name(ui: &mut Ui, page: &Page<'_>, row: &Ranked<'_>, width: f32) {
    let look = page.look;
    let room = (width - 21.0).max(40.0);
    let name = galley(ui, &row.model.name, 12.0, true, look.text, room);
    let size = name.size() + vec2(21.0, 0.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &row.model.name));
    let at = pos2(rect.left() + 7.0, rect.center().y);
    page.mark(ui, row.model, at, 14.0, page.color(row.model));
    ui.painter()
        .galley(rect.min + vec2(21.0, 0.0), name, look.text);
}

/// The top line of a mode, with the model on the left and a note on the right.
fn head(ui: &mut Ui, page: &Page<'_>, row: &Ranked<'_>, note: &str) {
    let muted = page.look.readable();
    let note_width = galley(ui, note, 11.0, false, muted, f32::INFINITY).size().x;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 6.0);
        let room = ui.available_width();
        let beside = room - note_width - 10.0;
        model_name(ui, page, row, if beside >= 120.0 { beside } else { room });
        super::rows::push_right(ui, note_width);
        text(ui, note, 11.0, false, muted);
    });
    ui.add_space(12.0);
}

fn line(ui: &mut Ui, page: &Page<'_>) {
    super::hairline(ui, page.look);
}

/// A number at the right of a column.
fn amount(ui: &mut Ui, value: &str, color: Color32) {
    let value = galley(ui, value, 12.0, true, color, f32::INFINITY);
    let size = vec2(value.size().x.max(68.0), value.size().y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, value.text()));
    let at = pos2(rect.right() - value.size().x, rect.top());
    ui.painter().galley(at, value, color);
}

fn cheaper(ui: &mut Ui, page: &Page<'_>, base: &Ranked<'_>, press: &mut Option<Press>) {
    let words = &page.words;
    let look = page.look;
    let metric = page.metric_name(page.metric);
    let tolerance = page.metric.tolerance();
    let note = format!(
        "{metric} ≥ {} · {} < {}",
        base.score - tolerance,
        page.cost_unit(),
        page.cost_text(base)
    );
    head(ui, page, base, &note);
    let found = alternatives(&page.rows, base, tolerance, |row| page.cost(row));
    if found.is_empty() {
        text(ui, words.no_alternative, 11.0, false, look.readable());
        return;
    }
    for row in found {
        line(ui, page);
        ui.add_space(9.0);
        let score = format!("{metric} {}", row.score);
        let score_width = galley(ui, &score, 12.0, false, look.text, f32::INFINITY)
            .size()
            .x;
        let set_width = galley(ui, words.set_b, 12.0, false, look.text, f32::INFINITY)
            .size()
            .x;
        let rest = score_width + set_width + 20.0 + 2.0 * 68.0 + 3.0 * 16.0;
        let share = percentage(page.language, page.cost(&row) / page.cost(base) - 1.0);
        ui.push_id(&row.model.id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16.0, 6.0);
                let room = ui.available_width();
                let beside = room - rest - 16.0;
                model_name(ui, page, &row, if beside >= 120.0 { beside } else { room });
                super::rows::push_right(ui, rest);
                text(ui, score, 12.0, false, look.text);
                amount(ui, &page.cost_text(&row), look.text);
                amount(ui, &share, look.success);
                let name = format!("{} · {}", words.set_b, row.model.name);
                if button(ui, words.set_b, &name, None).clicked() {
                    *press = Some(Press::Compare(row.model.id.clone()));
                }
            });
        });
        ui.add_space(9.0);
    }
}

/// Places `count` boxes beside each other, as many as fit, each row as high as its highest box.
fn deck(ui: &mut Ui, page: &Page<'_>, count: usize, mut add: impl FnMut(&mut Ui, usize)) {
    const GAP: f32 = 10.0;
    let room = ui.available_width();
    let columns = (((room + GAP) / (190.0 + GAP)) as usize).clamp(1, count.max(1));
    let width = (room - GAP * (columns - 1) as f32) / columns as f32;
    for start in (0..count).step_by(columns) {
        if start > 0 {
            ui.add_space(GAP);
        }
        let corner = ui.cursor().min;
        let mut boxes = Vec::new();
        let mut bottom = corner.y;
        for index in start..(start + columns).min(count) {
            let left = corner.x + (index - start) as f32 * (width + GAP);
            let shape = ui.painter().add(Shape::Noop);
            let inside = Rect::from_min_size(pos2(left, corner.y), vec2(width, 1e5)).shrink(13.0);
            let builder = UiBuilder::new().id_salt(("deck", index)).max_rect(inside);
            let mut child = ui.new_child(builder.layout(Layout::top_down(Align::Min)));
            child.spacing_mut().item_spacing = vec2(7.0, 0.0);
            add(&mut child, index);
            bottom = bottom.max(child.min_rect().bottom() + 13.0);
            boxes.push((shape, left));
        }
        for (shape, left) in boxes {
            let place = Rect::from_min_max(pos2(left, corner.y), pos2(left + width, bottom));
            let fill = Shape::rect_filled(place, 12, page.look.overlay(0.045));
            ui.painter().set(shape, fill);
        }
        let size = vec2(room, bottom - corner.y);
        ui.allocate_rect(Rect::from_min_size(corner, size), Sense::hover());
    }
}

/// A label at the left and a value at the right.
fn stat(ui: &mut Ui, page: &Page<'_>, label: &str, value: &str, best: bool) {
    let muted = page.look.readable();
    line(ui, page);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        text(ui, label, 12.0, false, muted);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let color = if best { page.look.text } else { muted };
            text(ui, value, 12.0, best, color);
        });
    });
    ui.add_space(6.0);
}

fn cards(ui: &mut Ui, page: &Page<'_>, picked: &[usize], pins: &mut Vec<String>) {
    let words = &page.words;
    let look = page.look;
    let muted = look.readable();
    let mut added = None;
    let mut removed = None;
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        text(ui, page.cost_unit(), 11.0, false, muted);
        let others = page.rows.iter().enumerate();
        let others = others.filter(|(index, _)| !picked.contains(index));
        let mut others: Vec<_> = others.map(|(_, row)| row.model).collect();
        others.sort_by_cached_key(|model| model.name.to_lowercase());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let room = picked.len() < SHORTLIST && !others.is_empty();
            ui.add_enabled_ui(room, |ui| {
                let options = others
                    .iter()
                    .map(|model| (Some(model.id.clone()), model.name.clone()));
                let width = 210.0_f32.min(ui.available_width());
                added = select(ui, words.add, words.add, width, options).flatten();
            });
        });
    });
    ui.add_space(12.0);
    deck(ui, page, picked.len(), |ui, place| {
        let row = &page.rows[picked[place]];
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            let letter = char::from(b'A' + place as u8);
            text(ui, letter, 12.0, true, muted);
            let extra = if place >= 2 { 34.0 } else { 0.0 };
            model_name(ui, page, row, ui.available_width() - extra);
            if place >= 2 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let name = format!("{} · {}", words.remove, row.model.name);
                    if button(ui, "×", &name, None).clicked() {
                        removed = Some(row.model.id.clone());
                    }
                });
            }
        });
        ui.add_space(6.0);
        text(ui, page.cost_text(row), 19.0, true, look.text);
        ui.add_space(10.0);
        for metric in Metric::ALL {
            let score = row.model.score(metric);
            let mut others = picked.iter().map(|index| page.rows[*index].model);
            let best = score.is_some_and(|score| {
                others.all(|other| other.score(metric).is_none_or(|other| other <= score))
            });
            let value = score.map_or("—".to_owned(), |score| score.to_string());
            stat(ui, page, page.metric_name(metric), &value, best);
        }
    });
    if added.is_some() || removed.is_some() {
        // Models that lost their place are forgotten, as the list now shows.
        let extras = picked
            .iter()
            .skip(2)
            .map(|index| &page.rows[*index].model.id);
        *pins = extras
            .filter(|id| Some(*id) != removed.as_ref())
            .cloned()
            .collect();
        pins.extend(added);
        ui.ctx().request_repaint();
    }
}

/// What one publication said about a model.
struct Point {
    day: chrono::NaiveDate,
    score: Option<f64>,
    price: f64,
}

/// The model in every kept publication, the oldest first.
fn points<'a>(
    publications: impl Iterator<Item = &'a Scores>,
    row: &Ranked<'_>,
    metric: Metric,
) -> Vec<Point> {
    publications
        .filter_map(|scores| {
            let mut models = scores.models.iter();
            let same = models.find(|m| m.id == row.model.id && m.slug == row.model.slug)?;
            Some(Point {
                day: scores.day(),
                score: same.score(metric),
                price: same.price(),
            })
        })
        .collect()
}

fn history(ui: &mut Ui, page: &Page<'_>, row: &Ranked<'_>) {
    let words = &page.words;
    let muted = page.look.readable();
    head(ui, page, row, words.local_history);
    let status = page.status;
    let publications = status.history.iter().chain([&status.scores]);
    let points = points(publications.map(|scores| &**scores), row, page.metric);
    let metric = page.metric_name(page.metric);
    let price_label = format!("{} · {}", words.price, words.unit);
    deck(ui, page, 2, |ui, place| {
        if place == 0 {
            let values = points.iter().filter_map(|p| Some((p.day, p.score?)));
            trend(ui, page, metric, &values.collect::<Vec<_>>(), &|score| {
                score.to_string()
            });
        } else {
            let values = points.iter().map(|point| (point.day, point.price));
            trend(
                ui,
                page,
                &price_label,
                &values.collect::<Vec<_>>(),
                &|price| page.money(price),
            );
        }
    });
    ui.add_space(9.0);
    if points.len() < 2 {
        text(ui, words.history_empty, 11.0, false, muted);
        return;
    }
    let title = format!("{} · {}", words.history, points.len());
    let title = egui::RichText::new(title).font(super::font(ui, 12.0));
    egui::CollapsingHeader::new(title.color(muted))
        .id_salt("model-intelligence-observations")
        .show_unindented(ui, |ui| {
            for point in points.iter().rev() {
                line(ui, page);
                let (rect, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 33.0), Sense::hover());
                let score = point
                    .score
                    .map_or("—".to_owned(), |score| score.to_string());
                let cells = [point.day.to_string(), score, page.money(point.price)];
                response.widget_info(|| WidgetInfo::labeled(Role::Label, true, cells.join(" · ")));
                for (index, cell) in cells.into_iter().enumerate() {
                    let cell = galley(ui, cell, 12.0, index == 1, page.look.text, f32::INFINITY);
                    let spare = rect.width() - cell.size().x;
                    let left = rect.left() + spare * index as f32 / 2.0;
                    let at = pos2(left, rect.center().y - cell.size().y / 2.0);
                    ui.painter().galley(at, cell, page.look.text);
                }
            }
        });
}

/// Where the values of a series are in a box of 320 by 52.
fn trace(values: &[(chrono::NaiveDate, f64)]) -> Vec<[f32; 2]> {
    let (Some((first, _)), Some((last, _))) = (values.first(), values.last()) else {
        return Vec::new();
    };
    let days = (*last - *first).num_days().max(1) as f32;
    let all = || values.iter().map(|(_, value)| *value);
    let low = all().fold(f64::INFINITY, f64::min);
    let high = all().fold(f64::NEG_INFINITY, f64::max);
    let place = |(day, value): &(chrono::NaiveDate, f64)| {
        let x = 3.0 + 314.0 * (*day - *first).num_days() as f32 / days;
        let y = if high == low {
            26.0
        } else {
            48.0 - 44.0 * ((value - low) / (high - low)) as f32
        };
        [x, y]
    };
    values.iter().map(place).collect()
}

/// One value over time. The pointer or the arrow keys show the value of a day.
fn trend(
    ui: &mut Ui,
    page: &Page<'_>,
    label: &str,
    values: &[(chrono::NaiveDate, f64)],
    format: &dyn Fn(f64) -> String,
) {
    let look = page.look;
    let muted = look.readable();
    text(ui, label, 12.0, false, muted);
    ui.add_space(2.0);
    let Some(last) = values.len().checked_sub(1) else {
        text(ui, "—", 19.0, true, look.text);
        return;
    };
    let id = ui.scope_id().with("trace");
    let kept = ui.data(|data| data.get_temp::<usize>(id));
    let shown = kept.unwrap_or(last).min(last);
    let (day, value) = values[shown];
    ui.horizontal(|ui| {
        text(ui, format(value), 19.0, true, look.text);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            text(ui, day.to_string(), 11.0, false, muted);
        });
    });
    if values.len() < 2 {
        return;
    }
    ui.add_space(10.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    let chart = ui.interact(rect, id, Sense::click());
    let scale = vec2(rect.width() / 320.0, rect.height() / 52.0);
    let line: Vec<_> = trace(values)
        .into_iter()
        .map(|[x, y]| rect.min + vec2(x, y) * scale)
        .collect();
    let color = page.palette.chart;
    let mut area = Mesh::default();
    for at in &line {
        area.colored_vertex(*at, look.tint(color, 0.09));
        area.colored_vertex(pos2(at.x, rect.bottom()), look.tint(color, 0.09));
    }
    for left in 0..(line.len() as u32 - 1) * 2 {
        area.add_triangle(left, left + 1, left + 2);
    }
    let painter = ui.painter();
    painter.add(area);
    painter.add(Shape::line(line.clone(), Stroke::new(2.0, color)));
    painter.circle_filled(line[shown], 3.5, color);
    super::focus_ring(ui, &chart, rect, 0);
    let mut next = shown;
    if chart.has_focus() {
        let moved = chart_key_delta(ui, id, |key| match key {
            egui::Key::ArrowLeft => Some(shown.saturating_sub(1)),
            egui::Key::ArrowRight => Some((shown + 1).min(last)),
            egui::Key::Home => Some(0),
            egui::Key::End => Some(last),
            _ => None,
        });
        next = moved.unwrap_or(shown);
    }
    if let Some(pointer) = chart.hover_pos() {
        let distance = |index: &usize| (line[*index].x - pointer.x).abs();
        let nearest = (0..line.len()).min_by(|a, b| distance(a).total_cmp(&distance(b)));
        next = nearest.unwrap_or(last);
    } else if !chart.has_focus() {
        next = last;
    }
    if next != shown {
        ui.data_mut(|data| data.insert_temp(id, next));
        ui.ctx().request_repaint();
    }
    chart.widget_info(|| {
        let mut info = WidgetInfo::slider(true, shown as f64, label);
        info.current_text_value = Some(format!("{day} · {}", format(value)));
        info
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        text(ui, values[0].0.to_string(), 11.0, false, muted);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            text(ui, values[last].0.to_string(), 11.0, false, muted);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::{rank, tests::scores};

    #[test]
    fn a_series_spans_its_days_and_a_flat_one_stays_in_the_middle() {
        let day = |day| chrono::NaiveDate::from_ymd_opt(2026, 12, day).unwrap();
        let line = trace(&[(day(1), 40.0), (day(2), 50.0), (day(5), 45.0)]);
        assert_eq!(line, [[3.0, 48.0], [81.5, 4.0], [317.0, 26.0]]);
        let line = trace(&[(day(1), 5.0), (day(5), 5.0)]);
        assert_eq!(line, [[3.0, 26.0], [317.0, 26.0]]);
        assert!(trace(&[]).is_empty());
    }

    #[test]
    fn history_follows_one_revision_of_a_model() {
        let mut old = scores("2026-12-01");
        let mut other = scores("2026-12-02");
        let new = scores("2026-12-03");
        old.models[0].input = 9.0;
        other.models[0].slug = "openai/gpt-6.2-preview".into();
        let rows = rank(&new.models, Metric::Intelligence);
        let points = points([&old, &other, &new].into_iter(), &rows[0], Metric::Design);
        let days: Vec<_> = points.iter().map(|point| point.day.to_string()).collect();
        assert_eq!(days, ["2026-12-01", "2026-12-03"]);
        assert_eq!([points[0].price, points[1].price], [11.75, 8.75]);
        assert_eq!(points[1].score, Some(1300.0));
    }
}
