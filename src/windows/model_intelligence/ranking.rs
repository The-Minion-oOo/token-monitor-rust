//! The table of the models.

use super::{
    NARROW, Page, Press, View, card_title, estimate, explorer, focus_ring, galley, select,
    slot_badge, text, toggle, vendor_name,
};
use crate::desktop_locale::Language;
use crate::desktop_look::{Look, bold_font, font, rows, scaled};
use crate::desktop_plugins::model_intelligence::{Metric, Ranked};
use crate::windows::search_field::clear_on_escape;
use eframe::egui::{
    self, Color32, Galley, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

const ROW: f32 = 31.7;
const HEAD: f32 = 27.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Column {
    Position,
    Name,
    Score(Metric),
    Input,
    Output,
    Price,
}

impl Column {
    const ALL: [Self; 8] = [
        Self::Position,
        Self::Name,
        Self::Score(Metric::Intelligence),
        Self::Score(Metric::Engineering),
        Self::Score(Metric::Design),
        Self::Input,
        Self::Output,
        Self::Price,
    ];

    fn title(self, page: &Page<'_>) -> String {
        let words = &page.words;
        match self {
            Self::Position => "#".into(),
            Self::Name => words.model.into(),
            Self::Score(Metric::Design) => format!("{} · Elo", words.ui),
            Self::Score(metric) => page.metric_name(metric).into(),
            Self::Input => words.input.into(),
            Self::Output => words.output.into(),
            Self::Price => words.price.into(),
        }
    }

    fn value(self, row: &Ranked<'_>) -> Option<f64> {
        match self {
            Self::Position | Self::Name => None,
            Self::Score(metric) => row.model.score(metric),
            Self::Input => Some(row.model.input),
            Self::Output => Some(row.model.output),
            Self::Price => Some(row.price),
        }
    }
}

/// Sorts by a column. Models without a value stay at the end in both directions.
fn sort(rows: &[Ranked<'_>], list: &mut [usize], column: Column, descending: bool) {
    let turn = |order: std::cmp::Ordering| if descending { order.reverse() } else { order };
    list.sort_by(|a, b| {
        let (a, b) = (&rows[*a], &rows[*b]);
        if column == Column::Name {
            let name = |row: &Ranked<'_>| row.model.name.to_lowercase();
            return turn(name(a).cmp(&name(b)));
        }
        match (column.value(a), column.value(b)) {
            (Some(a), Some(b)) => turn(a.total_cmp(&b)),
            (a, b) => a.is_none().cmp(&b.is_none()),
        }
    });
}

/// The rows of the table and the widths of its columns, with what they were made for. The page
/// drops them when the scores or the usage change.
#[derive(Clone)]
pub(super) struct List {
    search: String,
    provider: Option<String>,
    flags: [bool; 3],
    sort: Column,
    rows: Arc<[usize]>,
    widths: Option<Widths>,
}

#[derive(Clone)]
struct Widths {
    room: f32,
    language: Language,
    /// Text that is laid out again after a change of the fonts or the scale.
    sample: Arc<Galley>,
    columns: Arc<[f32; 8]>,
}

impl List {
    fn flags(page: &Page<'_>, view: &View) -> [bool; 3] {
        [view.descending, view.efficient, page.usage.is_some()]
    }

    /// The models that the filters leave.
    fn rows(page: &Page<'_>, view: &mut View) -> Arc<[usize]> {
        let flags = Self::flags(page, view);
        if let Some(list) = &view.list
            && (list.flags, list.sort) == (flags, view.sort)
            && list.search == view.search
            && list.provider == view.provider
        {
            return list.rows.clone();
        }
        let rows: Arc<[usize]> = listed(page, view).into();
        view.list = Some(Self {
            search: view.search.clone(),
            provider: view.provider.clone(),
            flags,
            sort: view.sort,
            rows: rows.clone(),
            widths: None,
        });
        rows
    }

    /// The widths of the columns for the rows that the list has now.
    fn widths(ui: &Ui, page: &Page<'_>, view: &mut View) -> Arc<[f32; 8]> {
        let room = ui.available_width();
        let sample = galley(ui, "0", 12.0, true, Color32::WHITE, f32::INFINITY);
        let rows = match &view.list {
            Some(list) => {
                if let Some(kept) = &list.widths
                    && (kept.room, kept.language) == (room, page.language)
                    && Arc::ptr_eq(&kept.sample, &sample)
                {
                    return kept.columns.clone();
                }
                list.rows.clone()
            }
            None => Arc::default(),
        };
        let columns = Arc::new(widths(ui, page, &rows, view.sort, room));
        if let Some(list) = &mut view.list {
            list.widths = Some(Widths {
                room,
                language: page.language,
                sample,
                columns: columns.clone(),
            });
        }
        columns
    }

    #[cfg(test)]
    pub(super) fn pointers(&self) -> [*const (); 2] {
        let widths = &self.widths.as_ref().unwrap().columns;
        [Arc::as_ptr(&self.rows).cast(), Arc::as_ptr(widths).cast()]
    }
}

/// The models that the filters leave, in the order of the table.
fn listed(page: &Page<'_>, view: &View) -> Vec<usize> {
    let query = view.search.trim().to_lowercase();
    let mut list: Vec<usize> = (0..page.rows.len()).collect();
    list.retain(|index| {
        let row = &page.rows[*index];
        let model = row.model;
        view.provider
            .as_deref()
            .is_none_or(|provider| provider == model.vendor())
            && (!view.efficient || row.efficient)
            && page.listed(model)
            && format!("{} {}", model.name, model.id)
                .to_lowercase()
                .contains(&query)
    });
    sort(&page.rows, &mut list, view.sort, view.descending);
    list
}

pub(super) fn draw(ui: &mut Ui, page: &Page<'_>, view: &mut View, press: &mut Option<Press>) {
    let words = &page.words;
    let list = List::rows(page, view);
    head(ui, page, view, list.len());
    ui.add_space(12.0);
    explorer::draw(ui, page, &mut view.explorer, press);
    ui.add_space(20.0);
    if let Some(profile) = &page.profile {
        estimate::draw(ui, page, profile);
        ui.add_space(10.0);
    }
    if list.is_empty() {
        let widths = List::widths(ui, page, view);
        header(ui, page, view, &widths);
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            text(ui, page.empty_text(ui), 12.0, false, page.look.readable());
            ui.add_space(6.0);
            if super::button(ui, words.reset, words.reset, None).clicked() {
                view.mine = false;
                view.reset_filters();
            }
        });
        ui.add_space(20.0);
        return;
    }
    let widths = List::widths(ui, page, view);
    let total = widths.iter().sum::<f32>();
    let mut table = |ui: &mut Ui| {
        header(ui, page, view, &widths);
        let sorted = match view.sort {
            Column::Score(metric) => metric,
            _ => page.metric,
        };
        for &index in &*list {
            row(ui, page, view, &widths, index, sorted, press);
        }
    };
    if total > ui.available_width() + 0.5 {
        egui::ScrollArea::horizontal()
            .id_salt("model-intelligence-table")
            .show(ui, |ui| {
                ui.set_width(total);
                table(ui);
            });
    } else {
        table(ui);
    }
}

/// The title with the number of models, and the filters beside or below it.
fn head(ui: &mut Ui, page: &Page<'_>, view: &mut View, count: usize) {
    let words = &page.words;
    let muted = page.look.readable();
    let toggle_width = |label: &str| {
        galley(ui, label, 12.0, false, muted, f32::INFINITY)
            .size()
            .x
            + 22.0
    };
    let search = if ui.available_width() <= 620.0 {
        120.0
    } else {
        180.0
    };
    let toggles = [words.efficient, words.mine, words.heatmap].map(toggle_width);
    let provider = view
        .provider
        .as_deref()
        .map_or(words.providers, vendor_name)
        .to_owned();
    let menu = galley(ui, &provider, 12.0, false, muted, f32::INFINITY);
    let menu = (menu.size().x + 40.0).min(155.0);
    let filters = toggles.iter().sum::<f32>() + menu + search + 24.0;
    ui.horizontal_wrapped(|ui| {
        ui.set_min_height(28.0);
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        card_title(ui, words.ranking);
        text(ui, count.to_string(), 11.0, false, muted);
        rows::push_right(ui, filters);
        toggle(ui, words.efficient, &mut view.efficient);
        toggle(ui, words.mine, &mut view.mine);
        toggle(ui, words.heatmap, &mut view.heatmap);
        let all = [(None, words.providers.to_owned())].into_iter();
        let options = all.chain(
            page.providers
                .iter()
                .map(|vendor| (Some(vendor.clone()), vendor_name(vendor).to_owned())),
        );
        if let Some(chosen) = select(ui, words.providers, &provider, menu, options) {
            view.provider = chosen;
        }
        let search_id = ui.make_persistent_id("ranking-search");
        let cleared = clear_on_escape(ui, search_id, &mut view.search);
        let field = rows::text_edit(&mut view.search)
            .id(search_id)
            .font(font(ui, 12.0))
            .hint_text(words.search)
            .desired_width(search)
            .char_limit(256);
        let field = ui.add(field);
        if cleared {
            field.request_focus();
        }
        ui.ctx()
            .accesskit_node_builder(field.id, |node| node.set_label(words.search));
    });
}

/// The width of every column. Hidden ones have none.
fn widths(ui: &Ui, page: &Page<'_>, list: &[usize], sort: Column, room: f32) -> [f32; 8] {
    let narrow = room <= NARROW - 36.0;
    let padding = match room {
        ..444.0 => 8.0,
        _ if narrow => 12.0,
        _ => 16.0,
    };
    let widest = |values: &mut dyn Iterator<Item = String>| {
        let widths =
            values.map(|value| galley(ui, value, 12.0, true, Color32::WHITE, f32::INFINITY));
        widths.map(|text| text.size().x).fold(0.0, f32::max)
    };
    let mut widths = Column::ALL.map(|column| {
        if narrow && matches!(column, Column::Input | Column::Output) {
            return 0.0;
        }
        let mut title = column.title(page);
        if sort == column {
            title.push_str(" ↓");
        }
        let title = head_text(ui, page.look, &title, Color32::WHITE).size().x;
        let rows = list.iter().map(|index| &page.rows[*index]);
        padding
            + match column {
                Column::Position => return 40.0,
                Column::Name => {
                    let name = |row: &Ranked<'_>| {
                        let name = widest(&mut [row.model.name.clone()].into_iter());
                        let usage = page.usage_text(row.model).map_or(0.0, |usage| {
                            let usage =
                                galley(ui, usage, 11.0, false, Color32::WHITE, f32::INFINITY);
                            usage.size().x
                        });
                        if narrow {
                            name.max(usage)
                        } else {
                            name + usage + 10.0
                        }
                    };
                    let names = rows.map(name).fold(0.0, f32::max);
                    title.max(names + 21.0 + 14.0 + 48.0)
                }
                Column::Score(_) => title.max(score_width(ui)),
                _ => {
                    let prices = rows.filter_map(|row| column.value(row));
                    title.max(widest(&mut prices.map(|price| page.money(price))))
                }
            }
    });
    widths[1] = widths[1].max(room * 0.3);
    let fixed = widths[0] + widths[1];
    let rest = widths[2..].iter().sum::<f32>();
    let spread = ((room - fixed) / rest.max(1.0)).max(1.0);
    for width in &mut widths[2..] {
        *width *= spread;
    }
    widths
}

/// Scores end below each other in a box this wide, which is in the middle of the column.
fn score_width(ui: &Ui) -> f32 {
    let zeros = galley(ui, "00000", 12.0, false, Color32::WHITE, f32::INFINITY);
    zeros.size().x
}

fn head_text(ui: &Ui, look: Look, title: &str, color: Color32) -> Arc<Galley> {
    let _ = look;
    let format = egui::TextFormat {
        extra_letter_spacing: 0.6,
        ..egui::TextFormat::simple(bold_font(ui, 10.0), color)
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(&title.to_uppercase(), 0.0, format);
    ui.painter().layout_job(job)
}

/// Places for the cells of a row.
fn cells(rect: Rect, widths: &[f32; 8]) -> [Rect; 8] {
    let mut left = rect.left();
    widths.map(|width| {
        let cell = Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()));
        left += width;
        cell
    })
}

/// Where text of a `width` starts in its cell.
fn start(cell: Rect, column: Column, width: f32) -> f32 {
    let inset = 8.0_f32.min((cell.width() / 4.0).max(4.0));
    match column {
        Column::Name => cell.left() + inset,
        Column::Score(_) => cell.center().x - width / 2.0,
        _ => cell.right() - inset - width,
    }
}

fn header(ui: &mut Ui, page: &Page<'_>, view: &mut View, widths: &[f32; 8]) {
    let look = page.look;
    let width = widths.iter().sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(vec2(width, scaled(ui, HEAD)), Sense::hover());
    let ranked = match view.sort {
        Column::Score(metric) => metric,
        _ => page.metric,
    };
    for (cell, column) in cells(rect, widths).into_iter().zip(Column::ALL) {
        if cell.width() == 0.0 {
            continue;
        }
        let sorted = view.sort == column;
        let id = ui.make_persistent_id(("model-intelligence-column", column.title(page)));
        let button = ui.interact(cell.shrink2(vec2(2.0, 3.0)), id, Sense::click());
        let color = if sorted || button.hovered() {
            look.accent
        } else {
            look.readable()
        };
        let mut title = column.title(page);
        if sorted {
            title.push_str(if view.descending { " ↓" } else { " ↑" });
        }
        let name = match column {
            Column::Position => format!("{} · {}", page.words.rank, page.metric_name(ranked)),
            _ => title.clone(),
        };
        button.widget_info(|| WidgetInfo::selected(Role::Button, true, sorted, &name));
        focus_ring(ui, &button, button.rect.shrink(2.0), 3);
        let title = head_text(ui, look, &title, color);
        let at = pos2(
            start(cell, column, title.size().x),
            cell.center().y - title.size().y / 2.0,
        );
        ui.painter().galley(at, title, color);
        if button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            let column = match column {
                Column::Position => Column::Score(ranked),
                column => column,
            };
            view.descending = if view.sort == column {
                !view.descending
            } else {
                matches!(column, Column::Score(_))
            };
            view.sort = column;
        }
    }
    let line = Stroke::new(1.0, look.line(0.06));
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, line);
}

fn row(
    ui: &mut Ui,
    page: &Page<'_>,
    view: &View,
    widths: &[f32; 8],
    index: usize,
    sorted: Metric,
    press: &mut Option<Press>,
) {
    let look = page.look;
    let row = &page.rows[index];
    let model = row.model;
    let slot = page.slot(index);
    let usage = page.usage_text(model);
    // Without the columns of the prices the tokens go below the name.
    let below = usage.is_some() && widths[5] == 0.0;
    let height = if below { ROW + 16.0 } else { ROW };
    let size = vec2(widths.iter().sum::<f32>(), scaled(ui, height));
    let (_, rect) = ui.allocate_space(size);
    let id = ui.make_persistent_id(("model-intelligence-row", &model.id));
    let button = ui.interact(rect, id, Sense::click());
    if !ui.is_rect_visible(rect) && !ui.ctx().has_accesskit_node(id) {
        return;
    }
    button.widget_info(|| {
        let price = page.money(row.price);
        let score = model
            .score(sorted)
            .map_or("—".into(), |score| score.to_string());
        let mut label = format!("{} · {score} · {price}", model.name);
        if row.efficient {
            label = format!("{label} · {}", page.words.frontier);
        }
        if let Some(usage) = &usage {
            label = format!("{label} · {usage}");
        }
        WidgetInfo::selected(Role::Button, true, slot == Some("A"), label)
    });
    let over = ui.rect_contains_pointer(rect);
    let shade = match (slot == Some("A"), over) {
        (true, true) => 0.12,
        (true, false) => 0.085,
        (false, true) => 0.045,
        _ => 0.0,
    };
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 0, look.overlay(shade));
    let middle = rect.center().y;
    let cells = cells(rect, widths);
    let scores = score_width(ui);
    let paint = |cell: Rect, column: Column, value: String, strong: bool, color: Color32| {
        let value = galley(ui, value, 12.0, strong, color, f32::INFINITY);
        let left = match column {
            Column::Score(_) => cell.center().x + scores / 2.0 - value.size().x,
            _ => start(cell, column, value.size().x),
        };
        painter.galley(pos2(left, middle - value.size().y / 2.0), value, color);
    };
    let ranks = &page.places[sorted as usize];
    let rank = model.score(sorted);
    let rank = rank.map_or("—".to_owned(), |score| ranks.of(score).to_string());
    paint(cells[0], Column::Position, rank, false, look.readable());

    for (cell, column) in cells.into_iter().zip(Column::ALL) {
        match column {
            Column::Position | Column::Name => {}
            Column::Score(metric) => {
                let ranks = &page.places[metric as usize];
                let Some(score) = model.score(metric) else {
                    let color = look.readable().gamma_multiply(0.65);
                    paint(cell, column, "—".into(), false, color);
                    continue;
                };
                if view.heatmap {
                    let strength = 0.18 * ranks.strength(score).powi(2);
                    let color = look.tint(page.palette.chart, strength);
                    painter.rect_filled(cell, 0, color);
                }
                let top = ranks.of(score) == 1;
                let color = if top || view.sort == column {
                    look.text
                } else {
                    look.text.gamma_multiply(0.82)
                };
                let strong = top || view.sort == column;
                paint(cell, column, score.to_string(), strong, color);
            }
            Column::Input | Column::Output if cell.width() == 0.0 => {}
            _ => {
                let price = page.money(column.value(row).unwrap_or_default());
                paint(cell, column, price, column == Column::Price, look.text);
            }
        }
    }

    let left = start(cells[1], Column::Name, 0.0);
    let middle = if below { middle - 8.0 } else { middle };
    page.mark(ui, model, pos2(left + 6.5, middle), 13.0, look.text);
    let color = if button.hovered() {
        look.accent
    } else {
        look.text
    };
    let name = galley(ui, &model.name, 12.0, false, color, f32::INFINITY);
    let mut left = left + 21.0;
    let width = name.size().x;
    painter.galley(pos2(left, middle - name.size().y / 2.0), name, color);
    left += width;
    if let Some(slot) = slot {
        slot_badge(ui, look, pos2(left + 16.5, middle), slot, page.color(model));
        left += 25.0;
    }
    if row.efficient {
        let badge = galley(ui, "↗", 12.0, false, look.text, f32::INFINITY);
        let at = pos2(left + 6.0, middle - badge.size().y / 2.0);
        left += 6.0 + badge.size().x;
        painter.galley(at, badge, look.text);
    }
    if let Some(usage) = usage {
        let muted = look.readable();
        let usage = galley(ui, usage, 11.0, false, muted, f32::INFINITY);
        let size = usage.size();
        let at = if below {
            pos2(cells[1].left() + 29.0, middle + 16.0)
        } else {
            left += 10.0 + size.x;
            pos2(left - size.x, middle)
        };
        painter.galley(at - vec2(0.0, size.y / 2.0), usage, muted);
    }
    if slot.is_none() {
        let pin = pin(
            ui,
            page,
            row,
            pos2(left + 10.0, middle),
            over || button.has_focus(),
        );
        if pin {
            *press = Some(Press::Compare(model.id.clone()));
        }
    }
    if button.has_focus() {
        let line = Stroke::new(1.5, look.accent);
        painter.rect_stroke(rect, 4, line, StrokeKind::Inside);
    }
    if button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        *press = Some(Press::Pick(model.id.clone()));
    }
}

/// The button that makes a model B. It shows on the row under the pointer or the focus.
fn pin(ui: &mut Ui, page: &Page<'_>, row: &Ranked<'_>, at: egui::Pos2, over: bool) -> bool {
    let look = page.look;
    let id = ui.make_persistent_id(("model-intelligence-pin", &row.model.id));
    if !over && !ui.memory(|memory| memory.has_focus(id)) {
        return false;
    }
    let label = galley(ui, "+ B", 11.0, false, look.text, f32::INFINITY);
    let size = label.size() + vec2(14.0, 4.0);
    let rect = Rect::from_min_size(at - vec2(0.0, size.y / 2.0), size);
    let pin = ui.interact(rect, id, Sense::click());
    let name = format!("{} · {}", page.words.set_b, row.model.name);
    pin.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
    let color = if pin.hovered() || pin.has_focus() {
        look.accent
    } else {
        look.text
    };
    let line = if color == look.accent {
        color
    } else {
        look.line(0.06)
    };
    let line = Stroke::new(1.0, line);
    let painter = ui.painter();
    crate::desktop_look::bordered(painter, rect, 6, look.overlay(0.045), line);
    painter.galley_with_override_text_color(rect.min + vec2(7.0, 2.0), label, color);
    pin.on_hover_text(&name).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_plugins::model_intelligence::{rank, tests::models};

    #[test]
    fn a_column_sorts_both_ways_and_missing_scores_stay_last() {
        let models = models();
        let rows = rank(&models, Metric::Intelligence);
        let sorted = |column, descending| {
            let mut list: Vec<usize> = (0..rows.len()).collect();
            sort(&rows, &mut list, column, descending);
            list.iter()
                .map(|index| rows[*index].model.name.as_str())
                .collect::<Vec<_>>()
        };
        let design = Column::Score(Metric::Design);
        assert_eq!(sorted(design, true)[0], "Claude Opus 7");
        assert_eq!(sorted(design, false)[0], "Claude Haiku 7");
        for descending in [true, false] {
            assert_eq!(sorted(design, descending)[4..], ["GPT-6.2 mini", "Open 1"]);
        }
        assert_eq!(sorted(Column::Name, false)[0], "Claude Haiku 7");
        assert_eq!(sorted(Column::Price, true)[0], "Claude Opus 7");
        assert_eq!(sorted(Column::Input, false)[0], "Open 1");
    }
}
