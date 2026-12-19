use super::activity_home::{TILE, tile_color, tile_level};
use super::appearance::Palette;
use super::{BenchmarkEvent, ChartDay, currency, emit_benchmark};
use crate::calendar::{home_activity_month, home_activity_start};
use crate::desktop_locale::{self, Language, Text};
use crate::usage::{ByTool, ModelTrends, Tool};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Pos2, Rect, Ui};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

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

const CELL_GAP: f32 = 3.0;
const MONTH_HEIGHT: f32 = 15.0;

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
    status: Option<&'static str>,
}

impl Frame {
    pub(super) fn date(&self) -> NaiveDate {
        self.today
    }

    pub(super) fn new(
        today: NaiveDate,
        days: Vec<ChartDay>,
        report: Option<&ModelTrends>,
        lifetime_peak: Option<u128>,
        status: Option<&'static str>,
    ) -> Self {
        let report = report.filter(|report| report.through == today);
        let first = home_activity_start(today);
        let nominal = home_activity_month(today);
        let data_start = crate::calendar::activity_start(today);
        let mut cells = Vec::new();
        let mut peak_tokens = 0;
        let mut peak_cost = 0.0_f64;
        let mut active = 0;
        let mut total = 0;
        let mut cost = 0.0;
        for mut day in days {
            if day.date < data_start {
                day.tokens = None;
            }
            let cell = Cell::new(day, report);
            let tokens = cell.total.unwrap_or(0);
            let usd = cell.known_cost().unwrap_or(0.0);
            peak_tokens = peak_tokens.max(tokens);
            peak_cost = peak_cost.max(usd);
            if cell.day >= nominal && (tokens > 0 || usd > 0.0) {
                active += 1;
                total += tokens;
                cost += usd;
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
            status,
        }
    }

    fn level(&self, cell: &Cell, metric: Metric) -> usize {
        match metric {
            Metric::Tokens => tile_level(cell.total.unwrap_or(0), self.peak_tokens),
            Metric::Cost => {
                let Some(cost) = cell
                    .known_cost()
                    .filter(|&cost| cost > 0.0 && self.peak_cost > 0.0)
                else {
                    return 0;
                };
                let ratio = cost / self.peak_cost;
                if ratio >= 0.75 {
                    4
                } else if ratio >= 0.50 {
                    3
                } else if ratio >= 0.25 {
                    2
                } else {
                    1
                }
            }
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
    detail: Option<NaiveDate>,
    focus_detail: bool,
    return_to_grid: bool,
    restore_focus: bool,
    reported: Option<Presentation>,
    skyline: skyline::View,
}

impl View {
    pub(super) fn leave(&mut self) {
        self.close();
        self.skyline.leave();
    }

    fn close(&mut self) {
        self.detail = None;
        self.focus_detail = false;
        self.return_to_grid = false;
        self.restore_focus = false;
    }

    pub(super) fn benchmark_pick(&mut self, day: Option<NaiveDate>) {
        self.detail = day;
        self.focus_detail = day.is_some();
    }

    pub(super) fn benchmark_skyline(&mut self, control: skyline::Control) {
        self.skyline.command(control);
    }

    fn open_focused_day(&mut self, frame: &Frame, index: Option<usize>) {
        if let Some(index) = index {
            self.detail = Some(frame.cells[index].day);
            self.focus_detail = true;
            self.return_to_grid = true;
        }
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
        if frame.caption_peak_tokens > 0 {
            ui.label(format!(
                "{} {} {}",
                language.text(Text::DashboardActivityPeak),
                language.count(frame.caption_peak_tokens),
                language.text(Text::Tokens)
            ));
        }
        if let Some(status) = frame.status {
            ui.small(status);
        }
        if stage == Stage::Activity3d {
            if let Some(day) = self
                .skyline
                .draw(ui, frame, metric, display, palette, pointer)
            {
                self.detail = Some(day);
                self.focus_detail = true;
                self.return_to_grid = false;
            }
            self.details(ui, frame, display, palette);
            if benchmark {
                self.skyline.report(metric, self.detail);
            }
            return;
        }
        self.grid(ui, frame, metric, display, palette);
        let average = if frame.active == 0 {
            0.0
        } else {
            match metric {
                Metric::Tokens => frame.total as f64 / frame.active as f64,
                Metric::Cost => frame.cost / frame.active as f64,
            }
        };
        let average_label = match metric {
            Metric::Tokens => language.decimal(
                format!("{average:.1}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned(),
            ),
            Metric::Cost => display.dashboard_cost(language, average),
        };
        ui.horizontal_wrapped(|ui| {
            ui.small(desktop_locale::text(ui, Text::DashboardActivityLess));
            for level in 0..=4 {
                let (tile, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(TILE), egui::Sense::hover());
                ui.painter()
                    .rect_filled(tile, 2.0, tile_color(level, palette));
            }
            ui.small(desktop_locale::text(ui, Text::DashboardActivityMore));
            if frame.active > 0 {
                ui.separator();
                ui.small(format!(
                    "{} {} · {} {}",
                    language.count(frame.active as u128),
                    language.text(Text::DashboardActivityActiveDays),
                    language.text(Text::DashboardActivityAverage),
                    average_label
                ));
            }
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
        let size = ((ui.available_width() - 4.0) / weeks - CELL_GAP).clamp(8.0, 20.0);
        let pitch = size + CELL_GAP;
        let height = MONTH_HEIGHT + 7.0 * pitch - CELL_GAP;
        let width = weeks * pitch - CELL_GAP;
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
                let grid_origin = rect.min + egui::vec2(0.0, MONTH_HEIGHT);
                let region = ui.interact(
                    ui.clip_rect().intersect(rect),
                    ui.make_persistent_id("dashboard-activity-grid"),
                    if index.is_some() {
                        egui::Sense::click()
                    } else {
                        egui::Sense::hover()
                    },
                );
                if std::mem::take(&mut self.restore_focus) {
                    region.request_focus();
                }
                let keyboard = if region.has_focus() && self.detail.is_none() {
                    grid_key(ui)
                } else {
                    None
                };
                if let Some(key) = keyboard {
                    if key == GridKey::Open {
                        self.open_focused_day(frame, index);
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
                    self.open_focused_day(frame, index);
                }
                for (offset, day) in frame.cells.iter().enumerate() {
                    let cell = tile(grid_origin, offset, size);
                    if cell.right() + 35.0 <= ui.clip_rect().left()
                        || cell.left() >= ui.clip_rect().right()
                    {
                        continue;
                    }
                    if day.day.day() == 1 {
                        ui.painter().text(
                            egui::pos2(cell.left(), grid_origin.y - CELL_GAP),
                            egui::Align2::LEFT_BOTTOM,
                            language.short_month(day.day),
                            egui::FontId::proportional(9.0),
                            palette.secondary,
                        );
                    }
                    ui.painter().rect_filled(
                        cell,
                        2.0,
                        tile_color(frame.level(day, metric), palette),
                    );
                    if pressed.is_some_and(|pos| cell.contains(pos)) && day.total.is_some() {
                        self.focus = Some(day.day);
                        index = Some(offset);
                        self.detail = Some(day.day);
                        self.focus_detail = true;
                        self.return_to_grid = false;
                    }
                    let hovered = pointer.is_some_and(|pos| cell.contains(pos))
                        && ui.rect_contains_pointer(cell);
                    if hovered {
                        ui.interact(
                            cell,
                            ui.make_persistent_id(("dashboard-activity-hover", day.day)),
                            egui::Sense::hover(),
                        )
                        .on_hover_text(day.label(language, display, metric));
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
            self.close();
            return;
        };
        let language = desktop_locale::language(ui);
        let id = ui.make_persistent_id("dashboard-activity-detail");
        let viewport = ui.ctx().content_rect();
        let width = (viewport.width() - 52.0).clamp(100.0, 386.0);
        let height = (viewport.height() - 86.0).max(80.0);
        let focus_close = std::mem::take(&mut self.focus_detail);
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-14.0, 48.0)),
            )
            .frame(
                egui::Frame::popup(ui.style())
                    .fill(palette.panel)
                    .inner_margin(12.0)
                    .corner_radius(14.0),
            )
            .show(ui.ctx(), |ui| {
                ui.set_width(width);
                ui.set_min_height(height);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.heading(language.date(day.day));
                        ui.small(day.day.to_string());
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        let close = ui.button(language.text(Text::DashboardActivityClose));
                        if focus_close {
                            close.request_focus();
                        }
                        if close.clicked() {
                            ui.close();
                        }
                    });
                });
                ui.separator();
                ui.columns(2, |columns| {
                    columns[0].small(language.text(Text::DashboardActivityTokens));
                    columns[0].strong(language.count(day.total.unwrap_or(0)));
                    columns[1].small(language.text(Text::DashboardActivityCost));
                    columns[1].strong(day.cost_label(language, display));
                });
                let mut tools: Vec<_> = Tool::ALL
                    .into_iter()
                    .zip(day.by_tool.unwrap_or_else(crate::usage::empty_tool_counts))
                    .filter(|(_, count)| *count > 0)
                    .collect();
                tools.sort_by(|(left_tool, left), (right_tool, right)| {
                    right
                        .cmp(left)
                        .then_with(|| left_tool.name().cmp(right_tool.name()))
                });
                if !tools.is_empty() {
                    ui.separator();
                    ui.strong(language.text(Text::Tools));
                    egui::ScrollArea::vertical()
                        .max_height((height - 138.0).max(55.0))
                        .show(ui, |ui| {
                            for (tool, count) in tools {
                                let color = palette.tool_color(tool);
                                ui.horizontal(|ui| {
                                    ui.colored_label(color, tool.name());
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| ui.label(language.count(u128::from(count))),
                                    );
                                });
                                super::usage_bar(
                                    ui,
                                    count as f64,
                                    day.total.unwrap_or(0) as f64,
                                    color,
                                );
                            }
                        });
                }
            });
        if modal.should_close() {
            self.detail = None;
            self.restore_focus = std::mem::take(&mut self.return_to_grid);
            ui.ctx().request_repaint();
        }
    }
}

fn tile(origin: Pos2, index: usize, size: f32) -> Rect {
    let pitch = size + CELL_GAP;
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
    use std::collections::BTreeMap;

    fn usage_day(date: NaiveDate, count: u64) -> ChartDay {
        ChartDay {
            date,
            tokens: Some(Tool::ALL.map(|tool| if tool == Tool::Codex { count } else { 0 })),
        }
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
        let frame = Frame::new(today, days, None, Some(1200), None);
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
                            },
                        ))
                    })
                    .collect(),
            ),
            pricing_error: None,
        };
        let frame = Frame::new(today, days, Some(&report), Some(900), None);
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
}
