use super::activity_home::{TILE, cost_tile_level, tile_level};
use super::appearance::Palette;
use super::dashboard_drawer::{Drawer, Head};
use super::dashboard_window::RetainedTrends;
use super::{
    BenchmarkEvent, ChartDay, currency, dashboard_day, detail_tokens, emit_benchmark, history_date,
    model_settings, surface,
};
use crate::calendar::{home_activity_month, home_activity_start};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{self, bold, scaled};
use crate::hub::history::dashboard::trends::{TrendAmount, TrendDay, TrendDays};
use crate::usage::{ByTool, ModelTrends, Tool};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Ui};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

mod day;
pub(super) mod skyline;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Stage {
    #[default]
    Flow,
    Activity2d,
    Activity3d,
}

impl Stage {
    pub(super) fn is_activity(self) -> bool {
        self != Self::Flow
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Metric {
    Tokens,
    #[default]
    Cost,
}

#[derive(Clone, Copy)]
struct Price {
    usd: f64,
    unpriced: u128,
}

struct Cell {
    day: NaiveDate,
    by_tool: Option<ByTool<u64>>,
    total: Option<u128>,
    price: Option<Price>,
}

/// The flat calendar as Javis draws it, before it fills the width.
const CELL: f32 = 12.0;
const CELL_GAP: f32 = 3.0;
const MONTH_HEIGHT: f32 = 16.0;
/// The light around the pointer fades out before this radius.
const GLOW_RADIUS: f32 = 82.0;

fn glow(distance: f32) -> f32 {
    let t = distance / GLOW_RADIUS;
    if t < 0.35 {
        egui::lerp(1.0..=0.62, t / 0.35)
    } else {
        (0.62 * (0.75 - t) / 0.4).max(0.0)
    }
}

impl Cell {
    fn new(day: ChartDay, prices: Option<&ModelTrends>) -> Self {
        let total = day.total();
        let price = day
            .tokens
            .zip(prices.and_then(|prices| prices.pricing.as_ref()?.get(&day.date)))
            .filter(|(counts, report)| {
                report.day == day.date && report.tool_totals() == counts.map(u128::from)
            })
            .and_then(|(_, report)| {
                let (usd, unpriced) = report.pricing_totals();
                usd.is_finite().then_some(Price { usd, unpriced })
            });
        Self {
            day: day.date,
            by_tool: day.tokens,
            total,
            price,
        }
    }

    fn from_device_day(day: NaiveDate, usage: Option<&TrendDay>) -> Self {
        let by_tool = usage.filter(|usage| !usage.tools.is_empty()).map(|usage| {
            Tool::ALL.map(|tool| {
                usage
                    .tools
                    .get(tool.id())
                    .map_or(0, |amount| u64::try_from(amount.tokens).unwrap_or_default())
            })
        });
        Self {
            day,
            by_tool,
            total: usage.map(|usage| usage.total.tokens),
            price: usage.map(|usage| Price {
                usd: usage.total.usd,
                unpriced: usage.total.unpriced,
            }),
        }
    }

    fn known_cost(&self) -> Option<f64> {
        self.total
            .zip(self.price)
            .filter(|(tokens, price)| *tokens == 0 || price.unpriced < *tokens || price.usd > 0.0)
            .map(|(_, price)| price.usd)
    }

    fn label(&self, language: Language, display: currency::Display, metric: Metric) -> String {
        let day = language.date(self.day);
        if let Some(total) = self.total {
            let value = match metric {
                Metric::Tokens => {
                    format!("{} {}", language.count(total), language.text(Text::Tokens))
                }
                Metric::Cost => self.cost_label(language, display),
            };
            format!("{day} · {value}")
        } else {
            format!("{day} · {}", language.text(Text::DashboardActivityMissing))
        }
    }

    fn tooltip(&self, ui: &mut Ui, display: currency::Display) {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let row = |ui: &mut Ui, name: &str, value: &str, color: Option<Color32>| {
            ui.horizontal(|ui| {
                if let Some(color) = color {
                    let (mark, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
                    ui.painter().rect_filled(mark, 2.0, color);
                }
                ui.label(
                    RichText::new(name)
                        .size(scaled(ui, 11.0))
                        .color(palette.text.gamma_multiply(0.85)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(bold(ui, value).size(scaled(ui, 11.0)));
                });
            });
        };
        ui.set_width(170.0);
        ui.label(bold(ui, language.date(self.day)).size(scaled(ui, 11.0)));
        let points = scaled(ui, 10.0);
        let small = |text: String| RichText::new(text).size(points).color(palette.secondary);
        let Some(tokens) = self.total else {
            ui.label(small(
                language.text(Text::DashboardActivityMissing).to_owned(),
            ));
            return;
        };
        let units = detail_tokens::Mode::read(ui);
        let count = units.compact_count(tokens, language);
        row(
            ui,
            language.text(Text::DashboardActivityTokens),
            &count,
            None,
        );
        if let Some(price) = self
            .price
            .filter(|price| price.usd > 0.0 || price.unpriced > 0)
        {
            let usage = TrendAmount {
                tokens,
                usd: price.usd,
                unpriced: price.unpriced,
            };
            let cost = dashboard_day::cost(display, language, &usage);
            row(ui, language.text(Text::DashboardActivityCost), &cost, None);
        }
        if let Some(tool) = skyline::top_tool(self) {
            row(
                ui,
                language.text(Text::DashboardSkylineTopTool),
                tool.name(),
                Some(palette.tool_color(tool)),
            );
        }
        if let Some(price) = self.price.filter(|price| price.unpriced > 0) {
            let count = units.compact_count(price.unpriced, language);
            let note = language.text(Text::DashboardActivityExcluded);
            ui.label(small(note.replace("{tokens}", &count)));
        }
    }

    fn cost_label(&self, language: Language, display: currency::Display) -> String {
        let Some(usd) = self.known_cost() else {
            return language.text(Text::NoPricing).to_owned();
        };
        let unpriced = self.price.map_or(0, |price| price.unpriced);
        let mut label = display.dashboard_cost(language, usd);
        if unpriced > 0 {
            label.push_str(" · ");
            label.push_str(language.text(Text::DashboardActivityPartial));
        }
        label
    }
}

pub(super) struct Frame {
    today: NaiveDate,
    cells: Vec<Cell>,
    peak_tokens: u128,
    caption_peak_tokens: u128,
    peak_cost: f64,
    active: usize,
    total: u128,
    cost: f64,
    cost_complete: bool,
    status: Option<&'static str>,
    trends: Option<Arc<ModelTrends>>,
    device_days: Option<Arc<TrendDays>>,
    partial: bool,
    aliases: model_settings::Aliases,
}

impl Frame {
    pub(super) fn date(&self) -> NaiveDate {
        self.today
    }

    pub(super) fn new(
        today: NaiveDate,
        days: Vec<ChartDay>,
        report: Option<&Arc<ModelTrends>>,
        aliases: &model_settings::Aliases,
        lifetime_peak: Option<u128>,
        status: Option<&'static str>,
    ) -> Self {
        let report = report.filter(|report| report.through == today);
        let data_start = crate::calendar::activity_start(today);
        let cells = days.into_iter().map(|mut day| {
            if day.date < data_start {
                day.tokens = None;
            }
            Cell::new(day, report.map(Arc::as_ref))
        });
        let mut frame = Self::from_cells(today, cells, aliases, lifetime_peak);
        frame.status = status;
        frame.trends = report.cloned();
        frame
    }

    pub(super) fn from_devices(
        today: NaiveDate,
        history: &RetainedTrends,
        aliases: &model_settings::Aliases,
    ) -> Self {
        let through = history
            .days
            .last_key_value()
            .map_or(today, |(day, _)| today.max(*day));
        let data_start = crate::calendar::activity_start(through);
        let first = data_start.min(home_activity_start(through));
        let cells = first
            .iter_days()
            .take_while(|day| *day <= through)
            .map(|day| {
                let usage = (day >= data_start)
                    .then(|| history.days.get(&day))
                    .flatten();
                Cell::from_device_day(day, usage)
            });
        let mut frame = Self::from_cells(through, cells, aliases, None);
        frame.device_days = Some(Arc::clone(&history.days));
        frame.partial = history.partial
            || history
                .missing_detail
                .iter()
                .any(|day| (data_start..=through).contains(day));
        frame
    }

    fn from_cells(
        today: NaiveDate,
        days: impl Iterator<Item = Cell>,
        aliases: &model_settings::Aliases,
        lifetime_peak: Option<u128>,
    ) -> Self {
        let first = home_activity_start(today);
        let nominal = home_activity_month(today);
        let mut cells = Vec::new();
        let mut peak_tokens = 0;
        let mut peak_cost = 0.0_f64;
        let mut active = 0;
        let mut total = 0;
        let mut cost = 0.0;
        let mut cost_complete = true;
        for cell in days {
            let tokens = cell.total.unwrap_or(0);
            let usd = cell.known_cost().unwrap_or(0.0);
            peak_tokens = peak_tokens.max(tokens);
            peak_cost = peak_cost.max(usd);
            if cell.day >= nominal && (tokens > 0 || usd > 0.0) {
                active += 1;
                total += tokens;
                cost += usd;
                cost_complete &= cell.price.is_some_and(|price| price.unpriced == 0);
            }
            if cell.day >= first {
                cells.push(cell);
            }
        }
        Self {
            today,
            cells,
            peak_tokens,
            caption_peak_tokens: lifetime_peak.unwrap_or(0).max(peak_tokens),
            peak_cost,
            active,
            total,
            cost,
            cost_complete,
            status: None,
            trends: None,
            device_days: None,
            partial: false,
            aliases: aliases.clone(),
        }
    }

    fn day_details(&self, cell: &Cell, palette: Palette) -> Vec<dashboard_day::DayDetail> {
        if let Some(days) = &self.device_days {
            return days.get(&cell.day).map_or_else(Vec::new, |report| {
                day::scoped_details(cell.day, report, &self.aliases, palette)
            });
        }
        day::details(cell, self.trends.as_deref(), &self.aliases, palette)
    }

    pub(super) fn peak_label(&self, ui: &Ui) -> Option<String> {
        let language = desktop_locale::language(ui);
        (self.caption_peak_tokens > 0).then(|| {
            format!(
                "{}: {}",
                language.text(Text::DashboardHistoryPeak),
                detail_tokens::Mode::read(ui).compact_count(self.caption_peak_tokens, language)
            )
        })
    }

    fn level(&self, cell: &Cell, metric: Metric) -> usize {
        match metric {
            Metric::Tokens => tile_level(cell.total.unwrap_or(0), self.peak_tokens),
            Metric::Cost => cost_tile_level(cell.known_cost().unwrap_or(0.0), self.peak_cost),
        }
    }

    fn recorded(&self, index: usize) -> bool {
        self.cells
            .get(index)
            .is_some_and(|cell| cell.total.is_some())
    }

    fn index(&self, day: NaiveDate) -> Option<usize> {
        let first = self.cells.first()?.day;
        let index = usize::try_from((day - first).num_days()).ok()?;
        self.recorded(index).then_some(index)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
struct Reading {
    day: NaiveDate,
    tokens: u128,
    known_usd: Option<f64>,
    unpriced: Option<u128>,
    level: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Presentation {
    first: NaiveDate,
    today: NaiveDate,
    metric: Metric,
    peak_tokens: u128,
    caption_peak_tokens: u128,
    active_days: usize,
    average: f64,
    average_label: String,
    cells: usize,
    selected: Option<NaiveDate>,
    recorded: Vec<Reading>,
}

#[derive(Default)]
pub(super) struct View {
    focus: Option<NaiveDate>,
    /// The day in the drawer.
    detail: Option<NaiveDate>,
    drawer: Drawer,
    reported: Option<Presentation>,
    skyline: skyline::View,
    /// Where the light around the pointer is now.
    glow: Option<egui::Vec2>,
    glow_eases: bool,
}

impl View {
    pub(super) fn leave(&mut self) {
        self.detail = None;
        self.drawer = Drawer::default();
        self.skyline.leave();
    }

    pub(super) fn benchmark_pick(&mut self, day: Option<NaiveDate>) {
        self.detail = day;
        self.drawer.turn_to(0.0);
    }

    pub(super) fn benchmark_skyline(&mut self, control: skyline::Control) {
        self.skyline.command(control);
    }

    fn open(&mut self, day: NaiveDate, opener: egui::Id) {
        self.detail = Some(day);
        self.drawer.open(opener);
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        frame: &Arc<Frame>,
        (stage, metric): (Stage, Metric),
        display: currency::Display,
        benchmark: bool,
        pointer: super::dashboard_display_mode::PointerFrame,
    ) {
        let palette = Palette::workspace(ui);
        let language = desktop_locale::language(ui);
        if let Some(status) = frame.status {
            ui.small(status);
        }
        if frame.partial {
            ui.small(language.text(Text::DashboardPartialDevices));
        }
        if stage == Stage::Activity3d {
            if let Some((day, canvas)) = self
                .skyline
                .draw(ui, frame, metric, display, palette, pointer)
            {
                self.open(day, canvas);
            }
            self.details(ui, frame, display, palette);
            if benchmark {
                self.skyline.report(metric, self.detail);
            }
            return;
        }
        ui.add_space(12.0);
        self.grid(ui, frame, metric, display, palette);
        ui.add_space(4.0);
        let average = if frame.active == 0 {
            0.0
        } else {
            match metric {
                Metric::Tokens => frame.total as f64 / frame.active as f64,
                Metric::Cost => frame.cost / frame.active as f64,
            }
        };
        let units = detail_tokens::Mode::read(ui);
        let average_label = match metric {
            Metric::Tokens => units.compact_count(average.round() as u128, language),
            // Days without a price don't hide what the others cost.
            Metric::Cost if average > 0.0 || frame.cost_complete => {
                display.compact_dashboard_cost(average, units.compact(language))
            }
            Metric::Cost => language.text(Text::NoPricing).to_owned(),
        };
        ui.horizontal(|ui| {
            if frame.active > 0 {
                let summary = format!(
                    "{} {} · {} {average_label}",
                    language.count(frame.active as u128),
                    language.text(Text::DashboardActivityActiveDays),
                    language.text(Text::DashboardActivityAverage),
                );
                ui.label(
                    RichText::new(summary)
                        .size(scaled(ui, 10.5))
                        .color(palette.secondary),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let points = scaled(ui, 10.0);
                let label = |text| {
                    let text = RichText::new(language.text(text)).size(points);
                    text.color(palette.secondary)
                };
                ui.label(label(Text::DashboardActivityMore));
                for level in (0..=4).rev() {
                    let (tile, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(TILE), egui::Sense::hover());
                    ui.painter().rect_filled(tile, 2.0, palette.activity(level));
                }
                ui.label(label(Text::DashboardActivityLess));
            });
        });
        self.details(ui, frame, display, palette);
        if benchmark && let Some(first) = frame.cells.first() {
            let presentation = Presentation {
                first: first.day,
                today: frame.today,
                metric,
                peak_tokens: frame.peak_tokens,
                caption_peak_tokens: frame.caption_peak_tokens,
                active_days: frame.active,
                average,
                average_label,
                cells: frame.cells.len(),
                selected: self.detail,
                recorded: frame
                    .cells
                    .iter()
                    .filter_map(|cell| {
                        Some(Reading {
                            day: cell.day,
                            tokens: cell.total?,
                            known_usd: cell.known_cost(),
                            unpriced: cell.price.map(|price| price.unpriced),
                            level: frame.level(cell, metric),
                        })
                    })
                    .collect(),
            };
            if self.reported.as_ref() != Some(&presentation) {
                emit_benchmark(BenchmarkEvent::DashboardActivityGrid {
                    presentation: presentation.clone(),
                });
                self.reported = Some(presentation);
            }
        }
    }

    /// Moves the light towards the pointer and returns it with its strength.
    /// It asks for another frame only while it's still moving or fading in.
    fn follow_pointer(
        &mut self,
        ui: &Ui,
        id: egui::Id,
        target: Option<egui::Vec2>,
    ) -> Option<(egui::Vec2, f32)> {
        let entered = target.is_some() && self.glow.is_none();
        if entered {
            self.glow_eases = surface::client_animations_enabled();
        }
        let fade = if self.glow_eases && target.is_some() {
            0.18
        } else {
            0.0
        };
        let strength =
            ui.ctx()
                .animate_bool_with_time(id.with("glow"), target.is_some() && !entered, fade);
        if entered {
            ui.ctx().request_repaint();
        }
        let Some(target) = target else {
            self.glow = None;
            return None;
        };
        let mut center = self.glow.filter(|_| self.glow_eases).unwrap_or(target);
        let step = ui.input(|input| input.stable_dt).min(0.1) * 60.0;
        center += (target - center) * (1.0 - 0.68_f32.powf(step));
        if (target - center).abs().max_elem() < 0.12 {
            center = target;
        } else {
            ui.ctx().request_repaint();
        }
        self.glow = Some(center);
        Some((center, strength))
    }

    fn grid(
        &mut self,
        ui: &mut Ui,
        frame: &Frame,
        metric: Metric,
        display: currency::Display,
        palette: Palette,
    ) {
        if frame.cells.is_empty() {
            return;
        }
        let language = desktop_locale::language(ui);
        let weeks = frame.cells.len().div_ceil(7) as f32;
        let whole = weeks * (CELL + CELL_GAP) - CELL_GAP;
        let scale = (ui.available_width() / whole).clamp(8.0 / CELL, 20.0 / CELL);
        let size = CELL * scale;
        let height = (7.0 * (CELL + CELL_GAP) - CELL_GAP + MONTH_HEIGHT) * scale;
        let width = whole * scale;
        let month = desktop_look::Look::of(ui).line(0.55);
        let mut index = self
            .focus
            .and_then(|date| frame.index(date))
            .or_else(|| frame.cells.iter().rposition(|cell| cell.total.is_some()));
        egui::ScrollArea::horizontal()
            .id_salt("dashboard-activity-2d")
            .auto_shrink([false, false])
            .max_height(height)
            .stick_to_right(true)
            .show(ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
                let grid_origin = rect.min;
                let region = ui.interact(
                    ui.clip_rect().intersect(rect),
                    ui.make_persistent_id("dashboard-activity-grid"),
                    if index.is_some() {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                let mut open = None;
                let keyboard = if region.has_focus() && self.detail.is_none() {
                    grid_key(ui)
                } else {
                    None
                };
                if let Some(key) = keyboard {
                    if key == GridKey::Open {
                        open = index;
                    } else {
                        index = move_focus(frame, index, key);
                        if let Some(next) = index {
                            self.focus = Some(frame.cells[next].day);
                            ui.scroll_to_rect(tile(grid_origin, next, size), None);
                        }
                    }
                }
                let pointer = ui.input(|input| input.pointer.hover_pos());
                let pressed = region
                    .clicked()
                    .then(|| region.interact_pointer_pos())
                    .flatten();
                if self.detail.is_none() && region.clicked() && pressed.is_none() {
                    open = index;
                }
                let light = pointer
                    .filter(|_| region.contains_pointer())
                    .map(|pos| pos - grid_origin);
                let light = self.follow_pointer(ui, region.id, light);
                for (offset, day) in frame.cells.iter().enumerate() {
                    let cell = tile(grid_origin, offset, size);
                    if cell.right() + 35.0 <= ui.clip_rect().left()
                        || cell.left() >= ui.clip_rect().right()
                    {
                        continue;
                    }
                    if day.day.day() == 1 {
                        ui.painter().text(
                            egui::pos2(cell.left(), rect.bottom()),
                            egui::Align2::LEFT_BOTTOM,
                            language.short_month(day.day),
                            desktop_look::font(ui, 10.0 * scale),
                            month,
                        );
                    }
                    let level = frame.level(day, metric);
                    ui.painter().rect_filled(cell, 2.0, palette.activity(level));
                    if let Some((center, strength)) = light {
                        let distance = (cell.center() - grid_origin - center).length();
                        let opacity = glow(distance) * strength;
                        if opacity > 0.0 {
                            ui.painter().rect_filled(
                                cell,
                                2.0,
                                bright(palette, level).gamma_multiply(opacity),
                            );
                        }
                    }
                    if pressed.is_some_and(|pos| cell.contains(pos)) && day.total.is_some() {
                        self.focus = Some(day.day);
                        index = Some(offset);
                        open = index;
                    }
                    let hovered = pointer.is_some_and(|pos| cell.contains(pos))
                        && ui.rect_contains_pointer(cell);
                    if hovered {
                        let hover = ui.interact(
                            cell,
                            ui.make_persistent_id(("dashboard-activity-hover", day.day)),
                            egui::Sense::hover(),
                        );
                        egui::Tooltip::for_widget(&hover).show(|ui| day.tooltip(ui, display));
                    }
                    if hovered || (region.has_focus() && index == Some(offset)) {
                        ui.painter().rect_stroke(
                            cell,
                            2.0,
                            (1.0, palette.secondary),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
                if let Some(index) = open {
                    self.open(frame.cells[index].day, region.id);
                }
                region.widget_info(|| {
                    let mut label = language.text(Text::DashboardActivityTitle).to_owned();
                    if let Some(index) = index {
                        label.push_str(" · ");
                        label.push_str(&frame.cells[index].label(language, display, metric));
                    }
                    let role = if index.is_some() {
                        egui::Role::Button
                    } else {
                        egui::Role::Region
                    };
                    egui::WidgetInfo::labeled(role, true, label)
                });
            });
    }

    fn details(&mut self, ui: &Ui, frame: &Frame, display: currency::Display, palette: Palette) {
        let Some(day) = self
            .detail
            .and_then(|day| frame.index(day))
            .map(|index| &frame.cells[index])
        else {
            self.detail = None;
            self.drawer.rest(ui);
            return;
        };
        let head = Head {
            mark: None,
            title: &history_date(desktop_locale::language(ui), day.day),
            subtitle: &day.day.to_string(),
            tall: true,
            form: false,
            sheet: false,
            below: false,
        };
        let shown = self.drawer.show(ui, head, |ui| {
            let days = frame.day_details(day, palette);
            dashboard_day::contents(ui, &days, display);
        });
        if shown.closed {
            self.detail = None;
        }
    }
}

/// The brighter shades that show under the pointer.
fn bright(palette: Palette, level: usize) -> Color32 {
    let Some(shade) = level.checked_sub(1) else {
        return palette.text.gamma_multiply(0.12);
    };
    palette.heat[shade]
        .lerp_to_gamma(Color32::WHITE, 0.15)
        .gamma_multiply([0.38, 0.66, 0.9, 1.0][shade])
}

fn tile(origin: Pos2, index: usize, size: f32) -> Rect {
    let pitch = size * (1.0 + CELL_GAP / CELL);
    Rect::from_min_size(
        origin + egui::vec2((index / 7) as f32 * pitch, (index % 7) as f32 * pitch),
        egui::Vec2::splat(size),
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GridKey {
    Earlier,
    Later,
    First,
    Last,
    Open,
}

fn grid_key(ui: &Ui) -> Option<GridKey> {
    ui.input_mut(|input| {
        [
            (egui::Key::ArrowLeft, GridKey::Earlier),
            (egui::Key::ArrowUp, GridKey::Earlier),
            (egui::Key::ArrowRight, GridKey::Later),
            (egui::Key::ArrowDown, GridKey::Later),
            (egui::Key::Home, GridKey::First),
            (egui::Key::End, GridKey::Last),
            (egui::Key::Enter, GridKey::Open),
            (egui::Key::Space, GridKey::Open),
        ]
        .into_iter()
        .find_map(|(key, action)| {
            input
                .consume_key(egui::Modifiers::NONE, key)
                .then_some(action)
        })
    })
}

fn move_focus(frame: &Frame, current: Option<usize>, key: GridKey) -> Option<usize> {
    let len = frame.cells.len();
    match key {
        GridKey::Earlier => (0..current.unwrap_or(len))
            .rfind(|&index| frame.recorded(index))
            .or(current),
        GridKey::Later => (current.map_or(0, |index| index + 1)..len)
            .find(|&index| frame.recorded(index))
            .or(current),
        GridKey::First => (0..len).find(|&index| frame.recorded(index)),
        GridKey::Last => (0..len).rfind(|&index| frame.recorded(index)),
        GridKey::Open => current,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner_report::{ModelReport, ModelUsage, Tokens};
    use crate::usage::Tool;
    use std::collections::BTreeMap;

    fn usage_day(date: NaiveDate, count: u64) -> ChartDay {
        ChartDay {
            other_tokens: 0,
            date,
            tokens: Some(Tool::ALL.map(|tool| if tool == Tool::Codex { count } else { 0 })),
        }
    }

    #[test]
    fn scoped_activity_preserves_known_days_and_unpriced_usage() {
        let today: NaiveDate = "2026-12-15".parse().unwrap();
        let previous = today.pred_opt().unwrap();
        let amount = TrendAmount {
            tokens: 90,
            usd: 0.20,
            unpriced: 20,
        };
        let day = TrendDay {
            total: amount,
            tools: [(
                "codex".to_owned(),
                TrendAmount {
                    tokens: 70,
                    usd: 0.20,
                    unpriced: 0,
                },
            )]
            .into(),
            models: [("observed".to_owned(), amount)].into(),
        };
        let history = RetainedTrends {
            days: Arc::new([(previous, day)].into()),
            partial: false,
            missing_detail: Arc::from([previous]),
        };
        let aliases = [("observed".to_owned(), "Fixture model".to_owned())].into();
        let frame = Frame::from_devices(today, &history, &aliases);
        assert!(frame.partial);
        assert!(!frame.cost_complete);
        assert_eq!(frame.active, 1);
        assert_eq!(frame.peak_tokens, 90);
        assert!(frame.index(today).is_none());
        let cell = &frame.cells[frame.index(previous).unwrap()];
        assert_eq!(cell.known_cost(), Some(0.20));
        let details = frame.day_details(cell, Palette::for_dark(true));
        assert_eq!(details[0].usage, amount);
        assert_eq!(details[0].series[0].0, "Codex");
        assert_eq!(details[0].series[0].2.tokens, 70);
        assert_eq!(details[1].series[0].0, "Fixture model");
    }

    #[test]
    fn leading_calendar_padding_does_not_affect_peak_or_selection() {
        let today: NaiveDate = "2028-04-30".parse().unwrap();
        let start = home_activity_start(today);
        let first = crate::calendar::activity_start(today);
        assert_eq!((first - start).num_days(), 2);
        let days = start
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|day| usage_day(day, if day < first { 900 } else { 100 }))
            .collect();
        let frame = Frame::new(today, days, None, &Default::default(), Some(1200), None);
        assert_eq!(frame.cells.len(), 372);
        assert!(frame.index(start).is_none());
        assert!(frame.index(start.succ_opt().unwrap()).is_none());
        assert_eq!(frame.index(first), Some(2));
        assert_eq!((frame.peak_tokens, frame.caption_peak_tokens), (100, 1200));
        assert_eq!(frame.level(&frame.cells[2], Metric::Tokens), 4);
    }

    #[test]
    fn accessibility_click_opens_the_focused_day_and_escape_restores_focus() {
        use egui::accesskit::{Action, ActionRequest, Role, TreeId};

        let yesterday: NaiveDate = "2026-12-14".parse().unwrap();
        let today = yesterday.succ_opt().unwrap();
        let frame = Arc::new(Frame::new(
            today,
            vec![usage_day(yesterday, 140), usage_day(today, 260)],
            None,
            &Default::default(),
            None,
            None,
        ));
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let directory = tempfile::tempdir().unwrap();
        let display = currency::Settings::open(directory.path()).display();
        let mut view = View::default();
        let run = |view: &mut View, input| {
            let mut output = ctx.run_ui(input, |ui| {
                view.draw(
                    ui,
                    &frame,
                    (Stage::Activity2d, Metric::Tokens),
                    display,
                    false,
                    Default::default(),
                );
            });
            output.textures_delta.clear();
            output.platform_output.accesskit_update.unwrap()
        };
        let rendered = run(&mut view, egui::RawInput::default());
        let (day_id, _) = rendered
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == Role::Button
                    && node.supports_action(Action::Click)
                    && node
                        .label()
                        .is_some_and(|label| label.contains("260 tokens"))
            })
            .expect("the latest recorded day exposes a button");
        let day_id = *day_id;
        run(
            &mut view,
            egui::RawInput {
                events: vec![egui::Event::AccessKitActionRequest(ActionRequest {
                    action: Action::Click,
                    target_tree: TreeId::ROOT,
                    target_node: day_id,
                    data: None,
                })],
                ..Default::default()
            },
        );
        assert_eq!(view.detail, Some(today));
        run(
            &mut view,
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: Some(egui::Key::Escape),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
        );
        assert!(view.detail.is_none());
        let focused = run(&mut view, egui::RawInput::default());
        assert_eq!(focused.focus, day_id);
    }

    #[test]
    fn cost_norm_and_day_selection_distinguish_retained_zeros_and_missing_days() {
        let date = |value: &str| value.parse::<NaiveDate>().unwrap();
        let today = date("2026-12-15");
        let window = [
            ("2025-12-20", 400, Some((8.0, 0))),
            ("2025-12-28", 300, Some((1.0, 0))),
            ("2026-01-01", 200, Some((2.0, 0))),
            ("2026-03-08", 100, Some((4.0, 0))),
            ("2026-07-09", 99, Some((6.0, 0))),
            ("2026-07-10", 0, Some((0.0, 0))),
            ("2026-12-14", 50, None),
            ("2026-12-15", 80, Some((1.0, 30))),
        ];
        let recorded: BTreeMap<_, _> = window
            .iter()
            .map(|&(key, count, _)| (date(key), count))
            .collect();
        let first = date("2025-12-11");
        let days = first
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|day| ChartDay {
                other_tokens: 0,
                date: day,
                tokens: recorded.get(&day).map(|&count| {
                    Tool::ALL.map(|tool| if tool == Tool::Codex { count } else { 0 })
                }),
            })
            .collect();
        let report = ModelTrends {
            first,
            through: today,
            days: BTreeMap::new(),
            pricing: Some(
                window
                    .into_iter()
                    .filter_map(|(key, count, price)| {
                        let (cost_usd, unpriced_tokens) = price?;
                        let day = date(key);
                        let tokens = Tokens {
                            input: count,
                            ..Tokens::default()
                        };
                        Some((
                            day,
                            ModelReport {
                                unsorted: Default::default(),
                                day,
                                tools: BTreeMap::from([(
                                    Tool::Codex,
                                    ModelUsage {
                                        tokens,
                                        cost_usd,
                                        unpriced_tokens,
                                    },
                                )]),
                                models: BTreeMap::new(),
                                timing: None,
                            },
                        ))
                    })
                    .collect(),
            ),
            pricing_error: None,
        };
        let frame = Frame::new(
            today,
            days,
            Some(&Arc::new(report)),
            &Default::default(),
            Some(900),
            None,
        );
        assert_eq!(frame.cells.first().unwrap().day, date("2025-12-28"));
        assert!(frame.index(date("2025-12-20")).is_none());
        assert_eq!((frame.peak_tokens, frame.peak_cost), (400, 8.0));
        assert_eq!(frame.caption_peak_tokens, 900);
        assert_eq!((frame.active, frame.total, frame.cost), (5, 529, 13.0));
        let levels: Vec<_> = frame
            .cells
            .iter()
            .filter(|cell| cell.total.is_some())
            .map(|cell| {
                (
                    frame.level(cell, Metric::Tokens),
                    frame.level(cell, Metric::Cost),
                )
            })
            .collect();
        assert_eq!(
            levels,
            [(4, 1), (3, 2), (2, 3), (1, 4), (0, 0), (1, 0), (1, 1)]
        );
        let recorded_zero = frame.index(date("2026-07-10")).unwrap();
        assert_eq!(frame.cells[recorded_zero].known_cost(), Some(0.0));
        assert!(frame.index(date("2026-07-11")).is_none());
        let next = move_focus(&frame, Some(recorded_zero), GridKey::Later).unwrap();
        assert_eq!(frame.cells[next].day, date("2026-12-14"));
        assert_eq!(frame.cells[next].known_cost(), None);
        let partial = &frame.cells[frame.index(today).unwrap()];
        assert_eq!(partial.known_cost(), Some(1.0));
        assert_eq!(partial.price.unwrap().unpriced, 30);
    }
    #[test]
    fn the_glow_eases_to_the_pointer_or_jumps_with_reduced_motion() {
        let ctx = egui::Context::default();
        let target = Some(egui::vec2(100.0, 50.0));
        let start = Some(egui::Vec2::ZERO);
        let step = |view: &mut View, target| {
            let mut light = None;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                light = view.follow_pointer(ui, ui.scope_id(), target);
            });
            output.textures_delta.clear();
            light.map(|(center, _)| center)
        };
        let mut view = View {
            glow: start,
            ..Default::default()
        };
        assert_eq!(step(&mut view, target), target);
        view.glow = start;
        view.glow_eases = true;
        let first = step(&mut view, target).unwrap();
        assert!(first.x > 0.0 && first.x < 100.0);
        for _ in 0..60 {
            step(&mut view, target);
        }
        assert_eq!(view.glow, target);
        assert_eq!(step(&mut view, None), None);
        assert_eq!(view.glow, None);
        assert_eq!((glow(0.0), glow(GLOW_RADIUS)), (1.0, 0.0));
    }

    #[test]
    fn day_details_list_tools_and_models_that_add_up() {
        let day: NaiveDate = "2026-12-14".parse().unwrap();
        let usage = |input, cost_usd, unpriced_tokens| ModelUsage {
            tokens: Tokens {
                input,
                ..Default::default()
            },
            cost_usd,
            unpriced_tokens,
        };
        let models = [
            ("gpt".to_owned(), usage(70, 2.0, 0)),
            ("raw".to_owned(), usage(30, 0.0, 30)),
        ];
        let trends = Arc::new(ModelTrends {
            first: day,
            through: day,
            days: [(
                day,
                [(
                    Tool::Codex,
                    [("gpt".to_owned(), 70), ("raw".to_owned(), 30)].into(),
                )]
                .into(),
            )]
            .into(),
            pricing: Some(
                [(
                    day,
                    ModelReport {
                        unsorted: Default::default(),
                        day,
                        tools: [(Tool::Codex, usage(100, 2.0, 30))].into(),
                        models: [(Tool::Codex, models.into())].into(),
                        timing: None,
                    },
                )]
                .into(),
            ),
            pricing_error: None,
        });
        let aliases = [("raw".to_owned(), "House".to_owned())].into();
        let palette = Palette::for_dark(true);
        let open = |trends: Option<&Arc<ModelTrends>>, count| {
            let frame = Frame::new(
                day,
                vec![usage_day(day, count)],
                trends,
                &aliases,
                None,
                None,
            );
            let cell = &frame.cells[frame.index(day).unwrap()];
            day::details(cell, frame.trends.as_deref(), &aliases, palette)
        };
        let details = open(Some(&trends), 100);
        let [tools, models] = &details[..] else {
            panic!("tools and models");
        };
        assert!(!tools.by_model && models.by_model);
        let total = TrendAmount {
            tokens: 100,
            usd: 2.0,
            unpriced: 30,
        };
        assert_eq!((tools.usage, tools.series[0].2), (total, total));
        let labels: Vec<_> = models.series.iter().map(|row| row.0.as_str()).collect();
        assert_eq!(labels, ["gpt", "House"]);
        assert_eq!(
            models.series.iter().map(|row| row.2.tokens).sum::<u128>(),
            100
        );
        // A report for other tokens gives no price, and no models means no model rows.
        let retained = open(None, 40);
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].usage.unpriced, 40);
    }
}
