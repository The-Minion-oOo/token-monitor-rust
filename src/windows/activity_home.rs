use super::{
    ChartDay,
    appearance::Palette,
    currency, dashboard_drawer as drawer,
    detail_tokens::compact,
    ghosts,
    home::{ActiveDaysRange, jump_mark, usage_lines::heading_line},
    scroll_fade::{Fade, Side},
};
use crate::calendar::home_activity_start;
use crate::desktop_locale::{self, Text, fill, phrase};
use crate::desktop_look::{self, Look, bold, icons, scaled};
use crate::desktop_ui::Compact;
use crate::usage::ActivityDayPrice;
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Color32, Pos2, Rect, Response, RichText, Ui};
use std::collections::BTreeMap;

pub(super) const TILE: f32 = 9.0;
const PITCH: f32 = 12.0;
const GRID_HEIGHT: f32 = 7.0 * PITCH - (PITCH - TILE);
const TREND_DAYS: usize = 45;

#[derive(Clone, Copy)]
pub(super) enum CalendarMetric<'a> {
    Tokens,
    Cost(Option<&'a BTreeMap<NaiveDate, ActivityDayPrice>>),
}

impl CalendarMetric<'_> {
    fn cost(self, day: &ChartDay) -> f64 {
        self.known_cost(day).map_or(0.0, |(cost, _)| cost)
    }

    pub(super) fn known_cost(self, day: &ChartDay) -> Option<(f64, u128)> {
        let Self::Cost(Some(prices)) = self else {
            return None;
        };
        let price = prices.get(&day.date)?;
        (day.tokens == Some(price.tokens) && day.other_tokens == 0)
            .then_some((price.usd, price.unpriced))
    }
}

pub(super) struct HomeActivity {
    pub(super) days: Vec<ChartDay>,
    peak: u128,
    pub(super) ready: bool,
    loading: bool,
    pub(super) warning: Option<&'static str>,
    lifetime_days: Option<usize>,
}

impl HomeActivity {
    pub(super) fn new(
        days: Vec<ChartDay>,
        ready: bool,
        loading: bool,
        warning: Option<&'static str>,
        lifetime_days: Option<usize>,
    ) -> Self {
        let peak = days.iter().filter_map(ChartDay::total).max().unwrap_or(0);
        Self {
            days,
            peak,
            ready,
            loading,
            warning,
            lifetime_days,
        }
    }

    pub(super) fn grid(
        &self,
        ui: &mut Ui,
        today: NaiveDate,
        selected: &mut Option<NaiveDate>,
        range: ActiveDaysRange,
        metric: CalendarMetric<'_>,
    ) -> bool {
        let palette = Palette::workspace(ui);
        let mut open = false;
        let days = self
            .days
            .partition_point(|day| day.date < home_activity_start(today));
        let days = &self.days[days..];
        heading_line(ui, |ui| {
            section_label(ui, "Activity", palette.text);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                jump_mark(ui, icons::TRENDS, palette.secondary);
                let label = match self.count(days, range) {
                    Some((_, 0)) => phrase(ui, "No usage history yet").into(),
                    Some((ActiveDaysRange::AllTime, count)) => {
                        fill(ui, "{count} active days", &[("count", &count)])
                    }
                    Some((ActiveDaysRange::Last12Months, count)) => fill(
                        ui,
                        "{count} active days in the last 12 months",
                        &[("count", &count)],
                    ),
                    None => phrase(ui, "Open calendar").into(),
                };
                open = ui
                    .add(
                        egui::Button::new(
                            RichText::new(label)
                                .size(scaled(ui, 10.0))
                                .color(palette.secondary),
                        )
                        .frame(false)
                        .small(),
                    )
                    .on_hover_text(phrase(ui, "Open activity calendar"))
                    .clicked();
            });
        });
        if let Some(warning) = self.warning {
            ui.small(RichText::new(phrase(ui, warning)).color(palette.warning));
        }
        if self.peak == 0 && self.loading {
            ui.small(phrase(ui, "Checking activity…"));
        }
        ui.add_space(1.0);
        if let Some(date) = draw_grid(ui, days, metric, palette) {
            *selected = (date != today).then_some(date);
            open = true;
        }
        open
    }

    pub(super) fn count(
        &self,
        days: &[ChartDay],
        range: ActiveDaysRange,
    ) -> Option<(ActiveDaysRange, usize)> {
        if range == ActiveDaysRange::AllTime
            && let Some(count) = self.lifetime_days
        {
            return Some((range, count));
        }
        self.ready.then(|| {
            let count = days
                .iter()
                .filter(|day| day.total().unwrap_or(0) > 0)
                .count();
            (ActiveDaysRange::Last12Months, count)
        })
    }

    pub(super) fn trend(
        &self,
        ui: &mut Ui,
        exact: bool,
        prices: Option<&BTreeMap<NaiveDate, ActivityDayPrice>>,
        display: currency::Display,
    ) -> bool {
        let palette = Palette::workspace(ui);
        let points = trend_points(&self.days);
        heading_line(ui, |ui| {
            section_label(ui, "Trend", palette.text);
            if points.is_empty() {
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let peak = compact(ui.ctx()).count(self.peak);
                let peak = fill(ui, "Peak {value}", &[("value", &peak)]);
                ui.label(RichText::new(peak).small().color(palette.secondary));
            });
        });
        // Closer than below the name of a section.
        ui.add_space(-3.0);
        if points.is_empty() {
            let checking = self.loading.then_some("Checking activity…");
            if let Some(status) = checking.or(self.warning) {
                ui.small(RichText::new(phrase(ui, status)).color(palette.secondary));
            } else {
                ghosts::trend(ui);
            }
            return false;
        }
        let language = desktop_locale::language(ui);
        let cost = |date| {
            let day = self.days.iter().rev().find(|day| day.date == date)?;
            let total = day.total()?;
            let (usd, unpriced) = CalendarMetric::Cost(prices)
                .known_cost(day)
                .unwrap_or((0.0, total));
            Some(display.localized_cost(language, usd, total, unpriced))
        };
        draw_trend(ui, &points, &cost, palette, exact)
    }
}

fn section_label(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(
        bold(ui, phrase(ui, text).to_uppercase())
            .size(scaled(ui, 11.0))
            .color(color),
    );
}

pub(super) fn tile_level(total: u128, peak: u128) -> usize {
    if total == 0 {
        0
    } else if total * 4 >= peak * 3 {
        4
    } else if total * 2 >= peak {
        3
    } else if total * 4 >= peak {
        2
    } else {
        1
    }
}

pub(super) fn cost_tile_level(cost: f64, peak: f64) -> usize {
    if cost <= 0.0 || peak <= 0.0 {
        return 0;
    }
    let ratio = cost / peak;
    if ratio >= 0.75 {
        4
    } else if ratio >= 0.5 {
        3
    } else if ratio >= 0.25 {
        2
    } else {
        1
    }
}

/// The week that the activity grid shows. A resize can hide it for a moment, but only the
/// user moves it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    /// `None` follows the latest week.
    week: Option<f32>,
    shown: f32,
    limit: f32,
    /// Where on the page it is.
    area: egui::Id,
    /// The scroll area only accepts a place beyond its last limit in the frame after.
    settled: bool,
}

impl Place {
    fn id() -> egui::Id {
        egui::Id::unique("home-activity-place")
    }

    /// Where the grid belongs in a view of this size, once that changed.
    fn restore(last: Option<Self>, limit: f32, area: egui::Id) -> (Self, bool) {
        let week = last.and_then(|last| last.week);
        let place = Self {
            week,
            shown: week.map_or(limit, |week| week.min(limit)),
            limit,
            area,
            settled: last.is_some_and(|last| last.limit == limit),
        };
        match last {
            Some(last) if last.limit == limit && last.settled => (last, false),
            _ => (place, true),
        }
    }

    fn scrolled(&mut self, offset: f32) {
        if self.settled && (offset - self.shown).abs() > 0.5 {
            self.shown = offset;
            self.week = (offset < self.limit - 2.0).then_some(offset);
        }
    }
}

fn draw_grid(
    ui: &mut Ui,
    days: &[ChartDay],
    metric: CalendarMetric<'_>,
    palette: Palette,
) -> Option<NaiveDate> {
    let first = days.first()?;
    let peak_tokens = days.iter().filter_map(ChartDay::total).max().unwrap_or(0);
    let peak_cost = if matches!(metric, CalendarMetric::Cost(Some(_))) {
        days.iter().map(|day| metric.cost(day)).fold(0.0, f64::max)
    } else {
        0.0
    };
    // Without a single price every day would look empty.
    let priced = matches!(metric, CalendarMetric::Cost(_)) && peak_cost > 0.0;
    let language = desktop_locale::language(ui);
    let lead = first.date.weekday().num_days_from_sunday() as usize;
    let width = (days.len() + lead).div_ceil(7) as f32 * PITCH - (PITCH - TILE);
    // A window that is wider than a year of days gets larger days.
    let year = 53.0 * PITCH - (PITCH - TILE);
    let zoom = (ui.available_width() / width.max(year)).max(1.0);
    let [pitch, tile, grid_height] = [PITCH, TILE, GRID_HEIGHT].map(|size| size * zoom);
    let width = width * zoom;
    let height = grid_height + 16.0;
    let view = Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), height));
    let visible = ui.is_rect_visible(view);
    let mut selected = None;
    let mut last = ui.data(|data| data.get_temp::<Place>(Place::id()));
    // Elsewhere on the page it is another scroll area, which begins at its left end.
    let area = ui.scope_id();
    if let Some(last) = last.as_mut().filter(|last| last.area != area) {
        last.limit = f32::NAN;
    }
    let (mut place, changed) = Place::restore(last, (width - view.width()).max(0.0), area);
    let mut area = egui::ScrollArea::horizontal();
    let rubber_band = ui.spacing().scroll.kinetic.rubber_band;
    if changed {
        area = area.horizontal_scroll_offset(place.shown);
        // Or the grid springs back from its new place and keeps that speed.
        ui.spacing_mut().scroll.kinetic.rubber_band = false;
    }
    let area = area
        .id_salt("home-activity-grid")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .max_height(height);
    let fade = Fade::begin(ui);
    let output = area.show(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        if !visible {
            return;
        }
        let layout = ui.interact(
            ui.clip_rect().intersect(rect),
            ui.scope_id().with("activity-region"),
            egui::Sense::click(),
        );
        layout.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Region,
                true,
                language.phrase("Activity over the last 12 calendar months"),
            )
        });
        if layout.has_focus() {
            ui.painter().rect_stroke(
                layout.rect,
                2.0,
                (1.0, palette.secondary),
                egui::StrokeKind::Inside,
            );
            if let Some(delta) = grid_key_scroll(ui, layout.id, width) {
                ui.scroll_with_delta(egui::vec2(delta, 0.0));
            }
        }
        let look = Look::of(ui);
        let (empty, month) = (look.overlay(0.03), look.line(0.5));
        let paint = ui.painter();
        let pointer = ui.input(|input| input.pointer.hover_pos());
        let clicked_at = layout
            .clicked()
            .then(|| layout.interact_pointer_pos())
            .flatten();
        for (index, day) in days.iter().enumerate() {
            let offset = index + lead;
            let left = rect.left() + (offset / 7) as f32 * pitch;
            if left + 35.0 <= ui.clip_rect().left() || left >= ui.clip_rect().right() {
                continue;
            }
            if day.date.day() == 1 {
                let name = language.short_month(day.date);
                let name = paint.layout_no_wrap(name, desktop_look::font(ui, 9.0), month);
                // A month that has just begun can be narrower than its name.
                let left = left.min(rect.right() - name.size().x);
                let top = rect.top() + grid_height + 15.0 - name.size().y;
                paint.galley(egui::pos2(left, top), name, month);
            }
            let cell = Rect::from_min_size(
                egui::pos2(left, rect.top() + (offset % 7) as f32 * pitch),
                egui::Vec2::splat(tile),
            );
            let total = day.total().unwrap_or(0);
            let level = match metric {
                CalendarMetric::Cost(_) if priced => cost_tile_level(metric.cost(day), peak_cost),
                _ => tile_level(total, peak_tokens),
            };
            let color = match level {
                0 => empty,
                _ => palette.activity(level),
            };
            paint.rect_filled(cell, 2.0, color);
            if clicked_at.is_some_and(|pos| cell.contains(pos)) {
                selected = Some(day.date);
            }
            if let Some(pointer) = pointer
                && cell.contains(pointer)
                && ui.rect_contains_pointer(cell)
            {
                let id = ui.scope_id().with(day.date);
                let response = ui.interact(cell, id, egui::Sense::hover());
                chart_tooltip(&response, cell.center_top(), |ui| {
                    day_tooltip(ui, day.date, total, None, false);
                });
                paint.rect_stroke(
                    cell,
                    2.0,
                    (1.0, palette.secondary),
                    egui::StrokeKind::Inside,
                );
            }
        }
    });
    ui.spacing_mut().scroll.kinetic.rubber_band = rubber_band;
    if !place.settled {
        ui.request_repaint();
    }
    let scrolled = output.state.clamped_offset().x;
    if scrolled > 2.0 {
        fade.side(ui, output.inner_rect, Side::Left, 9.0);
    }
    place.scrolled(scrolled);
    ui.data_mut(|data| data.insert_temp(Place::id(), place));
    selected
}

fn grid_key_scroll(ui: &Ui, focus: egui::Id, width: f32) -> Option<f32> {
    chart_key_delta(ui, focus, |key| match key {
        egui::Key::ArrowLeft => Some(PITCH),
        egui::Key::ArrowRight => Some(-PITCH),
        egui::Key::Home => Some(width),
        egui::Key::End => Some(-width),
        _ => None,
    })
}

pub(super) fn chart_key_delta<T>(
    ui: &Ui,
    focus: egui::Id,
    value: impl Fn(egui::Key) -> Option<T>,
) -> Option<T> {
    ui.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            focus,
            egui::EventFilter {
                horizontal_arrows: true,
                ..Default::default()
            },
        );
    });
    ui.input_mut(|input| {
        [
            egui::Key::ArrowLeft,
            egui::Key::ArrowRight,
            egui::Key::Home,
            egui::Key::End,
        ]
        .into_iter()
        .find_map(|key| {
            input
                .consume_key(egui::Modifiers::NONE, key)
                .then(|| value(key))
                .flatten()
        })
    })
}

fn tooltip(date: NaiveDate, total: u128, compact: Compact, exact: bool) -> String {
    let language = compact.language;
    let tokens = if exact {
        language.count(total)
    } else {
        compact.count(total)
    };
    format!("{date} · {tokens} {}", language.text(Text::Tokens))
}

/// A day under the pointer: its tokens, what they cost and the date, one below the other.
pub(super) fn day_tooltip(
    ui: &mut Ui,
    date: NaiveDate,
    total: u128,
    cost: Option<String>,
    exact: bool,
) {
    let language = desktop_locale::language(ui);
    let look = Look::of(ui);
    let tokens = match exact {
        true => language.count(total),
        false => compact(ui.ctx()).count(total),
    };
    let [large, small] = [10.0, 9.0].map(|size| scaled(ui, size));
    let tokens = bold(ui, tokens).size(large).color(look.text);
    let unit = format!(" {}", language.text(Text::Tokens));
    let unit = RichText::new(unit).size(large).color(look.muted);
    let mut line = egui::text::LayoutJob::default();
    for part in [tokens, unit] {
        part.append_to(
            &mut line,
            ui.style(),
            egui::FontSelection::Default,
            egui::Align::Center,
        );
    }
    let below = cost.into_iter().chain([date.to_string()]);
    let below = below.map(|text| RichText::new(text).size(small).color(look.muted).into());
    centered(ui, std::iter::once(line.into()).chain(below));
}

/// Short lines in the middle of a tooltip, which is as wide as the longest one.
pub(super) fn centered(ui: &mut Ui, lines: impl Iterator<Item = egui::WidgetText>) {
    let lines: Vec<_> = lines
        .map(|line| {
            line.into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            )
        })
        .collect();
    let width = lines.iter().map(|line| line.size().x).fold(54.0, f32::max);
    ui.spacing_mut().item_spacing.y = 2.0;
    for line in lines {
        let size = egui::vec2(width, line.size().y);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
        let text = line.text().to_owned();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
        let left = rect.center().x - line.size().x / 2.0;
        ui.painter()
            .galley(egui::pos2(left, rect.top()), line, Color32::PLACEHOLDER);
    }
}

/// Shows `tooltip` above `point`.
pub(super) fn chart_tooltip(response: &Response, point: Pos2, tooltip: impl FnOnce(&mut Ui)) {
    let mut place = egui::Tooltip::for_widget(response);
    place.popup = place
        .popup
        .anchor(Rect::from_center_size(point, egui::vec2(1.0, 1.0)));
    let frame = egui::Frame::new().inner_margin(drawer::HINT);
    place.popup = place.popup.align(egui::RectAlign::TOP).frame(frame);
    place.show(|ui| drawer::glass_hint(ui, tooltip));
}

fn trend_points(days: &[ChartDay]) -> Vec<(NaiveDate, u128)> {
    let Some(today) = days.last() else {
        return Vec::new();
    };
    let mut points: Vec<_> = days
        .iter()
        .rev()
        .filter_map(|day| {
            let total = day.total()?;
            // Saved scans include empty calendar buckets. Only today's live
            // zero belongs in Home's series when there is recorded activity.
            (total > 0 || day.date == today.date).then_some((day.date, total))
        })
        .take(TREND_DAYS)
        .collect();
    if points.iter().all(|(_, total)| *total == 0) {
        return Vec::new();
    }
    points.reverse();
    points
}

fn draw_trend(
    ui: &mut Ui,
    days: &[(NaiveDate, u128)],
    cost: &dyn Fn(NaiveDate) -> Option<String>,
    palette: Palette,
    exact: bool,
) -> bool {
    let language = desktop_locale::language(ui);
    let (outer, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 70.0), egui::Sense::click());
    let last = days.len() - 1;
    let stored = ui.data(|data| data.get_temp::<NaiveDate>(response.id));
    let stored = stored.and_then(|date| days.binary_search_by_key(&date, |(day, _)| *day).ok());
    let mut selected = stored.unwrap_or(last);
    if response.has_focus() {
        selected = chart_key_delta(ui, response.id, |key| match key {
            egui::Key::ArrowLeft => Some(selected.saturating_sub(1)),
            egui::Key::ArrowRight => Some((selected + 1).min(last)),
            egui::Key::Home => Some(0),
            egui::Key::End => Some(last),
            _ => None,
        })
        .unwrap_or(selected);
        ui.data_mut(|data| data.insert_temp(response.id, days[selected].0));
    } else if stored.is_some() {
        ui.data_mut(|data| data.remove::<NaiveDate>(response.id));
    }
    let chart = outer.shrink2(egui::vec2(outer.width() * 0.01, 4.0));
    let hovered = response.hover_pos().map(|pos| {
        (((pos.x - chart.left()) / chart.width()).clamp(0.0, 1.0) * last as f32).round() as usize
    });
    let focused = response.has_focus();
    let active = focused.then_some(selected).or(hovered);
    let compact = compact(ui.ctx());
    response.widget_info(|| {
        let (day, total) = days[active.unwrap_or(last)];
        let name = language.text(Text::Trends);
        let mut text = format!("{name} · {}", tooltip(day, total, compact, true));
        if let Some(cost) = cost(day) {
            text = format!("{text} · {cost}");
        }
        egui::WidgetInfo::labeled(egui::Role::Button, true, text)
    });
    ui.add_space(-1.0);
    let small = desktop_look::font(ui, 9.0);
    let size = egui::vec2(ui.available_width(), small.size);
    let (labels, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let opened = response.clicked();
    if !ui.is_rect_visible(outer.union(labels)) {
        return opened;
    }
    let peak = days
        .iter()
        .map(|(_, total)| *total)
        .max()
        .unwrap_or(0)
        .max(1);
    let points: Vec<_> = days
        .iter()
        .enumerate()
        .map(|(index, (_, total))| {
            let x = if last == 0 {
                chart.center().x
            } else {
                chart.left() + chart.width() * index as f32 / last as f32
            };
            egui::pos2(
                x,
                chart.bottom() - chart.height() * (*total as f32 / peak as f32),
            )
        })
        .collect();
    let paint = ui.painter_at(outer);
    paint_line(&paint, &points, chart.bottom(), palette.chart);
    if let Some(index) = active {
        let marker = points[index];
        paint.extend(egui::Shape::dashed_line(
            &[
                egui::pos2(marker.x, chart.top()),
                egui::pos2(marker.x, chart.bottom()),
            ],
            (1.0, palette.chart.gamma_multiply(0.55)),
            3.0,
            3.0,
        ));
        paint.circle(marker, 3.0, palette.chart, (1.0, palette.panel));
        let (date, total) = days[index];
        chart_tooltip(&response, marker, |ui| {
            day_tooltip(ui, date, total, cost(date), exact);
        });
    }
    // One or two days have no day in the middle, and one day has no ends.
    let places = [
        (0, labels.left(), egui::Align2::LEFT_CENTER),
        (last / 2, labels.center().x, egui::Align2::CENTER_CENTER),
        (last, labels.right(), egui::Align2::RIGHT_CENTER),
    ];
    for (place, (index, x, align)) in places.into_iter().enumerate() {
        if (last == 0 && place != 1) || (last == 1 && place == 1) {
            continue;
        }
        ui.painter().text(
            egui::pos2(x, labels.center().y - 1.0),
            align,
            language.short_date(days[index].0),
            small.clone(),
            palette.secondary,
        );
    }
    opened
}

fn paint_line(painter: &egui::Painter, points: &[Pos2], baseline: f32, color: Color32) {
    if points.len() < 2 {
        return;
    }
    let line = if points.len() == 2 {
        points.to_vec()
    } else {
        let mut line = vec![points[0]];
        for (i, segment) in points.windows(2).enumerate() {
            let [start, end] = [segment[0], segment[1]];
            let prev = points[i.saturating_sub(1)];
            let next = points[(i + 2).min(points.len() - 1)];
            let ctrl = [start + (end - prev) / 6.0, end - (next - start) / 6.0];
            for sample in 1..=6 {
                let t = sample as f32 / 6.0;
                let q = 1.0 - t;
                let pos = start.to_vec2() * q.powi(3)
                    + ctrl[0].to_vec2() * (3.0 * q * q * t)
                    + ctrl[1].to_vec2() * (3.0 * q * t * t)
                    + end.to_vec2() * t.powi(3);
                line.push(pos.to_pos2());
            }
        }
        line
    };
    let top = line.iter().map(|p| p.y).fold(baseline, f32::min);
    let height = (baseline - top).max(1.0);
    let mut fill = egui::Mesh::default();
    for (index, &point) in line.iter().enumerate() {
        let y = point.y.min(baseline);
        fill.colored_vertex(
            egui::pos2(point.x, y),
            color.gamma_multiply(0.22 * (baseline - y) / height),
        );
        fill.colored_vertex(egui::pos2(point.x, baseline), Color32::TRANSPARENT);
        if index != 0 {
            let i = index as u32 * 2;
            fill.add_triangle(i - 2, i - 1, i);
            fill.add_triangle(i, i - 1, i + 1);
        }
    }
    painter.add(egui::Shape::mesh(fill));
    painter.add(egui::Shape::line(line, egui::Stroke::new(2.0, color)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_locale::Language;
    use crate::desktop_ui::Units;

    #[test]
    fn the_grid_keeps_its_week_when_the_window_changes_its_size() {
        let first = NaiveDate::from_ymd_opt(2025, 12, 28).unwrap();
        let days: Vec<_> = (first.iter_days().take(364))
            .map(|date| ChartDay {
                date,
                tokens: None,
                other_tokens: 0,
            })
            .collect();
        let content = 52.0 * PITCH - (PITCH - TILE);
        let ctx = egui::Context::default();
        let offset = std::cell::Cell::new(0.0);
        let time = std::cell::Cell::new(0.0);
        // Draws until the grid is still, after a wheel turn of this many points.
        let draw = |view: f32, wheel: f32| {
            for frame in 0..60 {
                time.set(time.get() + 0.05);
                let mut events = Vec::new();
                if frame == 2 && wheel != 0.0 {
                    events.push(egui::Event::PointerMoved(egui::pos2(40.0, 30.0)));
                    events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(wheel, 0.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 300.0))),
                    time: Some(time.get()),
                    events,
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    ui.set_max_width(view);
                    let palette = Palette::workspace(ui);
                    let width = ui.available_width();
                    offset.set(width);
                    draw_grid(ui, &days, CalendarMetric::Tokens, palette);
                });
                output.textures_delta.clear();
            }
            let limit = content - offset.get();
            let place = ctx
                .data(|data| data.get_temp::<Place>(Place::id()))
                .unwrap();
            assert_eq!(place.limit, limit.max(0.0));
            (limit - place.shown, place)
        };
        let near = |left: f32, right: f32| (left - right).abs() < 1.0;
        assert!(near(draw(300.0, 0.0).0, 0.0));
        assert!(near(draw(400.0, 0.0).0, 0.0));

        // A week in the middle comes back after a size that can't show it on the left.
        // The wheel can carry it further than its turn.
        let (from_end, chosen) = draw(300.0, 60.0);
        assert!((50.0..150.0).contains(&from_end), "{chosen:?}");
        assert_eq!(chosen.week, Some(chosen.shown));
        let (from_end, wide) = draw(500.0, 0.0);
        assert!(near(from_end, 0.0) && wide.week == chosen.week, "{wide:?}");
        draw(content + 50.0, 0.0);
        assert_eq!(draw(300.0, 0.0).1, chosen);

        // What the user does in between counts, also close to the end.
        let (_, moved) = draw(500.0, 30.0);
        let from_end = moved.limit - moved.shown;
        assert!((20.0..100.0).contains(&from_end), "{moved:?}");
        assert!(near(draw(300.0, 0.0).1.shown, moved.shown));
        assert_eq!(draw(300.0, -500.0).1.week, None);
        assert!(near(draw(500.0, 0.0).0, 0.0));
        assert!(near(draw(300.0, 0.0).0, 0.0));
    }

    #[test]
    fn activity_shows_no_english_in_another_language() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let root = tempfile::tempdir().unwrap();
        let day = |date| ChartDay {
            other_tokens: 0,
            date,
            tokens: Some(crate::usage::core_counts(120, 0)),
        };
        let used = HomeActivity::new(vec![day(today)], true, false, None, Some(3));
        let lost = Some("Some retained activity days could not be read.");
        let lost = HomeActivity::new(Vec::new(), false, false, lost, None);
        let reading = HomeActivity::new(Vec::new(), false, true, None, None);
        let shown = |language| {
            let ctx = egui::Context::default();
            desktop_locale::Settings::open(root.path(), &ctx, true).choose(language, &ctx);
            let mut texts = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, 1200.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    for activity in [&used, &lost, &reading] {
                        ui.push_id(
                            activity.ready as usize + activity.loading as usize * 2,
                            |ui| {
                                for range in
                                    [ActiveDaysRange::AllTime, ActiveDaysRange::Last12Months]
                                {
                                    ui.push_id(range as usize, |ui| {
                                        let tokens = CalendarMetric::Tokens;
                                        activity.grid(ui, today, &mut None, range, tokens);
                                    });
                                }
                                activity.trend(ui, false, None, currency::Display::usd());
                            },
                        );
                    }
                });
                output.textures_delta.clear();
                texts.clear();
                texts.extend(output.shapes.iter().filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                }));
            }
            texts
        };
        let english = shown(Language::English);
        for wanted in [
            "ACTIVITY",
            "3 active days",
            "Open calendar",
            "Checking activity…",
        ] {
            assert!(
                english.iter().any(|text| text == wanted),
                "{wanted}: {english:?}"
            );
        }
        for language in Language::CHOICES {
            if matches!(language, Language::System | Language::English) {
                continue;
            }
            for text in shown(language) {
                let words = text
                    .chars()
                    .filter(|letter| letter.is_ascii_lowercase())
                    .count();
                assert!(
                    words < 4 || !english.contains(&text),
                    "{language:?}: {text}"
                );
            }
        }
    }

    #[test]
    fn heatmap_cost_uses_only_prices_matching_the_displayed_day() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let priced_tokens = crate::usage::core_counts(120, 0);
        let prices = BTreeMap::from([(
            date,
            ActivityDayPrice {
                tokens: priced_tokens,
                usd: 1.0,
                unpriced: 0,
            },
        )]);
        let cost = CalendarMetric::Cost(Some(&prices));
        let row = |date, tokens| ChartDay {
            other_tokens: 0,
            date,
            tokens: Some(tokens),
        };
        assert_eq!(cost.cost(&row(date, priced_tokens)), 1.0);
        assert_eq!(
            cost.cost(&row(date, crate::usage::core_counts(0, 120))),
            0.0
        );
        assert_eq!(
            cost.cost(&row(date.pred_opt().unwrap(), priced_tokens)),
            0.0
        );
        assert_eq!(
            CalendarMetric::Cost(None).cost(&row(date, priced_tokens)),
            0.0
        );
        for (value, level) in [(0.0, 0), (0.24, 1), (0.25, 2), (0.5, 3), (0.75, 4)] {
            assert_eq!(cost_tile_level(value, 1.0), level);
        }
    }

    #[test]
    fn trend_keyboard_previews_dates_and_opens_the_widget_trends() {
        let first = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let today = first.succ_opt().unwrap();
        let ctx = egui::Context::default();
        let frame = |key, focus| {
            let mut input = egui::RawInput::default();
            if let Some(key) = key {
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut result = None;
            let mut output = ctx.run_ui(input, |ui| {
                let id = ui.next_auto_id();
                if focus {
                    ui.memory_mut(|memory| memory.request_focus(id));
                }
                let opened = draw_trend(
                    ui,
                    &[(first, 140), (today, 350)],
                    &|_| None,
                    Palette::workspace(ui),
                    true,
                );
                let selected = ui.data(|data| data.get_temp::<NaiveDate>(id));
                result = Some((opened, selected));
            });
            output.textures_delta.clear();
            result.unwrap()
        };
        assert_eq!(frame(None, true), (false, Some(today)));
        assert_eq!(
            frame(Some(egui::Key::ArrowLeft), false),
            (false, Some(first))
        );
        assert_eq!(frame(Some(egui::Key::Enter), false), (true, Some(first)));
        assert_eq!(frame(Some(egui::Key::Space), false), (true, Some(first)));
    }

    #[test]
    fn the_trend_never_repeats_a_date_below_the_chart() {
        let first = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        for (count, expected) in [
            (1, vec!["12/11"]),
            (2, vec!["12/11", "12/12"]),
            (3, vec!["12/11", "12/12", "12/13"]),
            (8, vec!["12/11", "12/14", "12/18"]),
        ] {
            let days: Vec<_> = first.iter_days().take(count).map(|day| (day, 5)).collect();
            let mut output = egui::Context::default().run_ui(Default::default(), |ui| {
                draw_trend(ui, &days, &|_| None, Palette::workspace(ui), true);
            });
            output.textures_delta.clear();
            let dates: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            assert_eq!(dates, expected);
        }
    }

    #[test]
    fn trend_point_tokens_use_the_saved_label_format() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let total = 1_234_567;
        let shown = |language, exact| {
            let compact = Compact {
                units: Units::Localized,
                language,
            };
            tooltip(day, total, compact, exact)
        };
        assert!(shown(Language::English, false).contains("1.2M"));
        assert!(shown(Language::Japanese, false).contains("123.5万"));
        assert!(shown(Language::English, true).contains("1,234,567"));
        assert!(shown(Language::Spanish, true).contains("1.234.567"));
    }

    #[test]
    fn activity_year_starts_at_the_sunday_before_the_first_month() {
        let date = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(home_activity_start(date(2026, 12, 14)), date(2025, 12, 28));
        assert_eq!(home_activity_start(date(2024, 2, 29)), date(2023, 2, 26));
        assert_eq!(home_activity_start(date(2025, 6, 1)), date(2024, 6, 30));
        assert_eq!(home_activity_start(NaiveDate::MIN), NaiveDate::MIN);
    }

    #[test]
    fn collecting_home_history_can_extend_past_the_dashboard_window() {
        let today = NaiveDate::from_ymd_opt(2024, 8, 31).unwrap();
        let sunday = NaiveDate::from_ymd_opt(2023, 8, 27).unwrap();
        assert_eq!(home_activity_start(today), sunday);
        assert!(sunday < crate::calendar::activity_start(today));
        assert_eq!(crate::calendar::activity_scan_start(today), sunday);
    }

    #[test]
    fn tile_levels_use_inclusive_quarters() {
        assert_eq!(
            [0, 1, 24, 25, 49, 50, 74, 75, 100].map(|n| tile_level(n, 100)),
            [0, 1, 1, 2, 2, 3, 3, 4, 4]
        );
    }

    #[test]
    fn trend_omits_empty_buckets_and_keeps_live_today_at_zero() {
        let first = NaiveDate::from_ymd_opt(2024, 1, 1).unwrap();
        let mut days: Vec<_> = first
            .iter_days()
            .take(95)
            .enumerate()
            .map(|(i, date)| ChartDay {
                other_tokens: 0,
                date,
                tokens: Some(crate::usage::core_counts(
                    if i % 2 == 0 { i as u64 } else { 0 },
                    0,
                )),
            })
            .collect();
        assert_eq!(trend_points(&days).len(), 45);
        assert_eq!(trend_points(&days)[0].1, 6);
        assert_eq!(trend_points(&days)[44].1, 94);
        days.truncate(4);
        assert_eq!(trend_points(&days), [(days[2].date, 2), (days[3].date, 0)],);
        days.truncate(2);
        assert!(trend_points(&days).is_empty());
    }
}
