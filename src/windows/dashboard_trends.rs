use super::appearance::Palette;
use super::{
    Aliases, BarMode, BenchmarkEvent, ChartDay, ModelChart, Period, TrayApp, TrendBreakdown,
    activity::ActivityView, appearance::ToolRows, chart_days, currency, daily_bars,
    dashboard_trend_costs, data_card, data_card_frame, emit_benchmark, history_date, range_totals,
    show_range_summary,
};
use crate::desktop_locale;
use crate::desktop_look;
use crate::desktop_ui::compact_tokens;
use crate::usage::{ByTool, DetailView, ModelTrends, Tool};
use chrono::{Local, NaiveDate};
use eframe::egui::{self, Color32, RichText, Ui};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

pub(super) mod scoped;
mod toolbar;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Graph {
    #[default]
    Bars,
    Candles,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ExtendedRange {
    Last90,
    Last365,
    All,
}

impl ExtendedRange {
    pub(super) fn days(self) -> u64 {
        match self {
            Self::Last90 => 90,
            Self::Last365 => 365,
            Self::All => 370,
        }
    }
}

#[derive(Default)]
pub(super) struct Controls {
    pub(super) extended: Option<ExtendedRange>,
    pub(super) tools: BTreeSet<String>,
    pub(super) models: BTreeSet<String>,
    pub(super) graph: Graph,
    pub(super) pricing: bool,
    tool_query: String,
    model_query: String,
}

impl Controls {
    fn chart_controls(&mut self, ui: &mut Ui, breakdown: &mut TrendBreakdown) {
        ui.selectable_value(&mut self.graph, Graph::Bars, "Bars");
        ui.selectable_value(&mut self.graph, Graph::Candles, "K-line");
        ui.separator();
        ui.selectable_value(&mut self.pricing, false, "Tokens");
        ui.selectable_value(&mut self.pricing, true, "Cost");
        ui.separator();
        ui.selectable_value(breakdown, TrendBreakdown::Tool, "By tool");
        ui.selectable_value(breakdown, TrendBreakdown::Model, "By model");
    }

    pub(super) fn dates(&mut self, ui: &mut Ui, period: &mut Period) {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [(Period::Last7, "7D"), (Period::Last30, "30D")] {
                if ui
                    .selectable_label(self.extended.is_none() && *period == value, label)
                    .clicked()
                {
                    *period = value;
                    self.extended = None;
                }
            }
            for (range, label) in [
                (ExtendedRange::Last90, "90D"),
                (ExtendedRange::Last365, "365D"),
                (ExtendedRange::All, "All"),
            ] {
                let button = ui.selectable_value(&mut self.extended, Some(range), label);
                if range == ExtendedRange::All {
                    button.on_hover_text("All available daily history, up to 370 calendar days.");
                }
            }
            if ui
                .selectable_label(self.extended.is_none() && *period == Period::Week, "Week")
                .clicked()
            {
                *period = Period::Week;
                self.extended = None;
            }
        });
    }

    pub(super) fn filters(
        &mut self,
        ui: &mut Ui,
        breakdown: &mut TrendBreakdown,
        days: &[ChartDay],
        chart: Option<&ModelChart<'_>>,
        aliases: &super::Aliases,
    ) {
        ui.horizontal_wrapped(|ui| {
            self.chart_controls(ui, breakdown);
            let (axis, search, picks) = self.series_filter(*breakdown);
            selection(ui, axis, search, picks, None, |selected| {
                local_options(*breakdown, days, chart, aliases, selected)
            });
        });
    }

    fn series_filter(
        &mut self,
        breakdown: TrendBreakdown,
    ) -> (&'static str, &mut String, &mut BTreeSet<String>) {
        match breakdown {
            TrendBreakdown::Tool => ("tools", &mut self.tool_query, &mut self.tools),
            TrendBreakdown::Model => ("models", &mut self.model_query, &mut self.models),
        }
    }

    pub(super) fn draw(
        &self,
        ui: &mut Ui,
        days: &[ChartDay],
        recorded: &[ChartDay],
        mode: BarMode<'_>,
        show_token_ledger: bool,
    ) {
        let values = data_card(ui, |ui| self.plot(ui, days, mode));
        if show_token_ledger {
            ui.add_space(8.0);
            data_card(ui, |ui| ledger(ui, days, recorded, &values, mode));
        }
        exact_counts(ui, days, mode);
    }

    fn plot(&self, ui: &mut Ui, days: &[ChartDay], mode: BarMode<'_>) -> Vec<Option<u128>> {
        let values: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, day)| mode.day_total(i, day))
            .collect();
        match self.graph {
            Graph::Bars => {
                let peak = values.iter().flatten().copied().max().unwrap_or(0);
                daily_bars(ui, days, peak, mode);
                legend(ui, days, mode);
            }
            Graph::Candles => candle_chart(ui, days, &values),
        }
        if values.iter().any(Option::is_none) {
            ui.small("Some days are unavailable.");
        }
        values
    }
}

fn local_options(
    breakdown: TrendBreakdown,
    days: &[ChartDay],
    chart: Option<&ModelChart<'_>>,
    aliases: &Aliases,
    selected: &BTreeSet<String>,
) -> Vec<(String, String)> {
    match breakdown {
        TrendBreakdown::Tool => {
            let available = Tool::ALL
                .into_iter()
                .filter(|tool| {
                    selected.contains(tool.id())
                        || days
                            .iter()
                            .any(|day| day.tokens.is_some_and(|counts| counts[tool.index()] > 0))
                })
                .map(|tool| (tool.id().to_owned(), tool.name().to_owned()));
            let mut choices: BTreeMap<_, _> = available.collect();
            for id in selected {
                choices.entry(id.clone()).or_insert_with(|| id.clone());
            }
            choices.into_iter().map(|(id, label)| (label, id)).collect()
        }
        TrendBreakdown::Model => chart
            .into_iter()
            .flat_map(|chart| (0..days.len()).flat_map(move |i| chart.models(i)))
            .map(|(name, _)| name.to_owned())
            .chain(selected.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|name| (super::model_label(aliases, &name).to_owned(), name))
            .collect(),
    }
}

fn exact_counts(ui: &mut Ui, days: &[ChartDay], mode: BarMode<'_>) {
    egui::CollapsingHeader::new("Exact daily counts").show(ui, |ui| {
        let language = desktop_locale::language(ui);
        for (index, day) in days.iter().enumerate() {
            ui.label(mode.day_label(index, day, true, language));
        }
    });
}

pub(super) fn filter_tools(days: &mut [ChartDay], picks: &BTreeSet<String>) {
    if picks.is_empty() {
        return;
    }
    for day in days {
        if let Some(counts) = &mut day.tokens {
            for (tool, total) in Tool::ALL.into_iter().zip(counts) {
                if !picks.contains(tool.id()) {
                    *total = 0;
                }
            }
        }
    }
}

fn selection(
    ui: &mut Ui,
    label: &str,
    query: &mut String,
    picks: &mut BTreeSet<String>,
    trigger: Option<(f32, String)>,
    choices: impl FnOnce(&BTreeSet<String>) -> Vec<(String, String)>,
) {
    let caption = if picks.is_empty() {
        format!("All {label}")
    } else {
        format!("{} selected", picks.len())
    };
    let body = |ui: &mut Ui| {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(query).hint_text(format!("Search {label}")));
            if ui.button("Clear").clicked() {
                picks.clear();
                query.clear();
            }
        });
        let query = query.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .max_height(210.0)
            .show(ui, |ui| {
                for (label, value) in choices(picks) {
                    if !label.to_lowercase().contains(&query)
                        && !value.to_lowercase().contains(&query)
                    {
                        continue;
                    }
                    let mut set = picks.contains(&value);
                    if ui.checkbox(&mut set, label).changed() {
                        if set {
                            picks.insert(value);
                        } else {
                            picks.remove(&value);
                        }
                    }
                }
            });
    };
    if let Some((width, label)) = trigger {
        let response = ui.add_sized(
            [width, 25.0],
            egui::Button::new(format!("{label} ⌄")).truncate(),
        );
        egui::Popup::menu(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(body);
    } else {
        ui.menu_button(caption, body);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Candle<T> {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) open: T,
    pub(super) close: T,
    pub(super) low: T,
    pub(super) high: T,
}

pub(super) fn candles<T: Copy + PartialOrd>(values: &[Option<T>], stride: usize) -> Vec<Candle<T>> {
    let mut candles = Vec::new();
    let mut end = values.len();
    while end > 0 {
        let start = end.saturating_sub(stride);
        let mut readings = values[start..end].iter().flatten().copied();
        if let Some(open) = readings.next() {
            let (close, low, high) = readings.fold((open, open, open), |(_, low, high), count| {
                (
                    count,
                    if count < low { count } else { low },
                    if count > high { count } else { high },
                )
            });
            candles.push(Candle {
                start,
                end: end - 1,
                open,
                close,
                low,
                high,
            });
        }
        end = start;
    }
    candles.reverse();
    candles
}

fn candle_chart(ui: &mut Ui, days: &[ChartDay], values: &[Option<u128>]) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 286.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let plot = egui::Rect::from_min_max(
        rect.left_top() + egui::vec2(48.0, 6.0),
        rect.right_bottom() - egui::vec2(12.0, 18.0),
    );
    let width = plot.width().max(1.0);
    let slots = (width / 24.0).round().max(8.0);
    let stride = if days.len() <= 10 {
        2
    } else {
        (days.len() as f32 / slots).round().max(3.0) as usize
    };
    let candles = candles(values, stride);
    let scale = candles
        .iter()
        .map(|candle| candle.high)
        .max()
        .unwrap_or(1)
        .max(1);
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let paint = ui.painter();
    let y = |value| plot.bottom() - plot.height() * value as f32 / scale as f32;
    let muted = palette.secondary.gamma_multiply(0.22);
    let font = desktop_look::font(ui, 9.0);
    for level in 0..=4 {
        let amount = scale * level / 4;
        paint.hline(plot.x_range(), y(amount), (1.0, muted));
        paint.text(
            egui::pos2(plot.left() - 6.0, y(amount)),
            egui::Align2::RIGHT_CENTER,
            compact_tokens(amount),
            font.clone(),
            palette.secondary,
        );
    }
    let pitch = width / days.len().max(1) as f32;
    let step = candles.len().div_ceil(7).max(1);
    for (index, candle) in candles.into_iter().enumerate() {
        let x = plot.left() + pitch * ((candle.start + candle.end + 1) as f32 * 0.5);
        let color = if candle.close >= candle.open {
            Color32::from_rgb(69, 167, 136)
        } else {
            Color32::from_rgb(235, 100, 127)
        };
        paint.vline(x, y(candle.high)..=y(candle.low), (1.0, color));
        let top = y(candle.open.max(candle.close));
        let bottom = y(candle.open.min(candle.close));
        let half = (pitch * stride as f32 * 0.3).max(1.0);
        paint.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x - half, top),
                egui::pos2(x + half, bottom.max(top + 2.0)),
            ),
            1.0,
            color,
        );
        let first = days[candle.start].date;
        let last = days[candle.end].date;
        if index % step == 0 {
            paint.text(
                egui::pos2(x, plot.bottom() + 5.0),
                egui::Align2::CENTER_TOP,
                language.short_date(first),
                font.clone(),
                palette.secondary,
            );
        }
        let hit = egui::Rect::from_min_max(
            egui::pos2(x - half, plot.top()),
            egui::pos2(x + half, plot.bottom()),
        );
        ui.interact(
            hit,
            ui.scope_id().with(("trend-candle", first)),
            egui::Sense::hover(),
        )
        .on_hover_text(format!(
            "{} – {}\nOpen {} · High {} · Low {} · Close {}",
            history_date(language, first),
            history_date(language, last),
            language.count(candle.open),
            language.count(candle.high),
            language.count(candle.low),
            language.count(candle.close),
        ));
    }
    if let Some((first, last)) = days.first().zip(days.last()) {
        ui.small(format!(
            "{} – {}",
            history_date(language, first.date),
            history_date(language, last.date)
        ));
    }
}

fn legend(ui: &mut Ui, days: &[ChartDay], mode: BarMode<'_>) {
    let palette = Palette::workspace(ui);
    let mut entries: Vec<(&str, Color32, u128)> = match mode {
        BarMode::Tool => {
            let counts = days.iter().filter_map(|day| day.tokens).fold(
                [0_u128; Tool::ALL.len()],
                |mut totals, row| {
                    for (total, tokens) in totals.iter_mut().zip(row) {
                        *total += u128::from(tokens);
                    }
                    totals
                },
            );
            Tool::ALL
                .into_iter()
                .zip(counts)
                .filter(|(_, total)| *total != 0)
                .map(|(tool, total)| (tool.name(), palette.tool_color(tool), total))
                .collect()
        }
        BarMode::Model(chart, aliases) => chart
            .legend
            .iter()
            .map(|&(name, color)| {
                let total = (0..days.len())
                    .filter(|&i| !chart.incomplete_on_day(i))
                    .filter_map(|i| {
                        chart
                            .segments(i)
                            .find(|(model, _, _)| *model == name)
                            .map(|(_, _, count)| count)
                    })
                    .sum();
                (super::model_label(aliases, name), color, total)
            })
            .collect(),
    };
    let total: u128 = entries.iter().map(|(_, _, count)| count).sum();
    if total == 0 {
        return;
    }
    entries.sort_by_key(|(_, _, count)| std::cmp::Reverse(*count));
    let entries: Vec<_> = entries
        .into_iter()
        .map(|(label, color, count)| {
            (
                label,
                color,
                compact_tokens(count),
                count as f64 / total as f64,
            )
        })
        .collect();
    legend_rows(ui, &entries);
}

pub(super) fn legend_rows(ui: &mut Ui, entries: &[(&str, Color32, String, f64)]) {
    let palette = Palette::workspace(ui);
    let columns = (ui.available_width() / 225.0).floor().clamp(1.0, 3.0) as usize;
    for row in entries.chunks(columns) {
        ui.columns(columns, |columns| {
            for (column, (label, color, value, share)) in columns.iter_mut().zip(row) {
                column.horizontal(|ui| {
                    let (dot, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(7.0), egui::Sense::hover());
                    ui.painter().rect_filled(dot, 2.0, *color);
                    let label_width = (ui.available_width() - 90.0).max(30.0);
                    ui.add_sized(
                        egui::vec2(label_width, 16.0),
                        egui::Label::new(RichText::new(*label).small()).truncate(),
                    )
                    .on_hover_text(*label);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small(
                            RichText::new(format!("{:.1}%", share * 100.0))
                                .color(palette.secondary),
                        );
                        ui.small(value);
                    });
                });
            }
        });
    }
}

fn ledger(
    ui: &mut Ui,
    days: &[ChartDay],
    source: &[ChartDay],
    values: &[Option<u128>],
    mode: BarMode<'_>,
) {
    let language = desktop_locale::language(ui);
    let recorded: Vec<_> = (0..days.len())
        .rev()
        .filter(|&i| values[i].is_some() && source[i].total().is_some_and(|value| value > 0))
        .collect();
    ui.horizontal(|ui| {
        ui.heading("Daily breakdown");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.small(format!("{} days", recorded.len()));
        });
    });
    if recorded.is_empty() {
        ui.small("No recorded usage in this range.");
        return;
    }
    let headings = match mode {
        BarMode::Tool => ["Date", "Top tool", "Tokens", "Change"],
        BarMode::Model(..) => ["Date", "Top model", "Tokens", "Change"],
    };
    ui.columns(4, |columns| {
        for (column, label) in columns.iter_mut().zip(headings) {
            column.strong(label);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("daily-ledger")
        .max_height(220.0)
        .show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body),
            recorded.len(),
            |ui, rows| {
                for &i in &recorded[rows] {
                    let daily = values[i].unwrap_or(0);
                    let lead = mode.top_name(i, &days[i]).unwrap_or("—");
                    let change = previous_change(i, values)
                        .map_or_else(|| "—".to_owned(), |ratio| format!("{ratio:+.0}%"));
                    ui.columns(4, |columns| {
                        columns[0]
                            .add(egui::Label::new(history_date(language, days[i].date)).truncate());
                        columns[1]
                            .add(egui::Label::new(lead).truncate())
                            .on_hover_text(lead);
                        columns[2]
                            .label(compact_tokens(daily))
                            .on_hover_text(language.count(daily));
                        columns[3].label(change);
                    });
                }
            },
        );
}

fn previous_change(i: usize, values: &[Option<u128>]) -> Option<f64> {
    let previous = values.get(i.checked_sub(1)?)?.filter(|value| *value > 0)?;
    let current = values[i]?;
    Some((current as f64 / previous as f64 - 1.0) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candles_end_at_newest_slot_and_ignore_unavailable_days() {
        let rows = candles(
            &[Some(7), None, Some(14), Some(3), None, Some(6), Some(8)],
            3,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            Candle {
                start: 0,
                end: 0,
                open: 7,
                close: 7,
                low: 7,
                high: 7
            }
        );
        assert_eq!(
            rows[1],
            Candle {
                start: 1,
                end: 3,
                open: 14,
                close: 3,
                low: 3,
                high: 14
            }
        );
        assert_eq!(
            rows[2],
            Candle {
                start: 4,
                end: 6,
                open: 6,
                close: 8,
                low: 6,
                high: 8
            }
        );
    }

    #[test]
    fn touchups_never_compute_change_across_a_gap_or_zero() {
        let days = [Some(10), Some(20), None, Some(30), Some(0), Some(8)];
        assert_eq!(previous_change(0, &days), None);
        assert_eq!(previous_change(1, &days), Some(100.0));
        assert_eq!(previous_change(3, &days), None);
        assert_eq!(previous_change(5, &days), None);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub(super) struct Query {
    pub period: Period,
    pub breakdown: TrendBreakdown,
    pub extended: Option<ExtendedRange>,
    pub pricing: bool,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            period: Period::Last30,
            breakdown: TrendBreakdown::Tool,
            extended: None,
            pricing: false,
        }
    }
}

impl Query {
    pub(super) fn detail(self, ledger: bool) -> Option<DetailView> {
        if self.breakdown == TrendBreakdown::Model || self.pricing || ledger {
            Some(DetailView::ModelTrends {
                pricing: self.pricing || ledger,
                extended: self.extended.is_some(),
            })
        } else {
            self.extended.map(|_| DetailView::Activity)
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Presentation {
    query: TrendRangeEvidence,
    tools: BTreeSet<Tool>,
    models: BTreeSet<String>,
    days: usize,
    tokens: BTreeMap<String, u128>,
    ledger: Option<dashboard_trend_costs::LedgerPresentation>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
struct TrendRangeEvidence {
    period: Period,
    extended_days: Option<u64>,
    by_model: bool,
    candles: bool,
    pricing: bool,
}

#[derive(serde::Deserialize)]
pub(super) struct BenchmarkControls {
    pub query: Query,
    graph: Option<Graph>,
    tools: Option<BTreeSet<Tool>>,
    tool_ids: Option<BTreeSet<String>>,
    models: Option<BTreeSet<String>>,
}

pub(super) struct View {
    period: Period,
    breakdown: TrendBreakdown,
    controls: Controls,
    pub reported_models: Option<(Period, Option<ExtendedRange>)>,
    pub reported_dashboard: Option<(usize, ByTool<u128>)>,
    reported_presentation: Option<Presentation>,
    reported_scoped: Option<scoped::Evidence>,
    reported_toolbar: Option<toolbar::Geometry>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            period: Period::Last30,
            breakdown: TrendBreakdown::Tool,
            controls: Controls::default(),
            reported_models: None,
            reported_dashboard: None,
            reported_presentation: None,
            reported_scoped: None,
            reported_toolbar: None,
        }
    }
}

impl View {
    fn separate_toolbar(
        &mut self,
        ui: &mut Ui,
        aliases: &Aliases,
        benchmark: bool,
        options: impl FnOnce(TrendBreakdown, &BTreeSet<String>) -> Vec<(String, String)>,
    ) {
        let width = ui.available_width();
        let geometry = toolbar::show(
            &mut self.controls,
            ui,
            &mut self.period,
            &mut self.breakdown,
            aliases,
            options,
        );
        if benchmark && self.reported_toolbar != Some(geometry) {
            self.reported_toolbar = Some(geometry);
            emit_benchmark(BenchmarkEvent::DashboardTrendsToolbar {
                width,
                groups: geometry
                    .groups
                    .map(|rect| [rect.left(), rect.top(), rect.width(), rect.height()]),
            });
        }
    }

    pub(super) fn scope_changed(&mut self) {
        self.reported_presentation = None;
        self.reported_scoped = None;
    }

    pub(super) fn query(&self) -> Query {
        Query {
            period: self.period,
            breakdown: self.breakdown,
            extended: self.controls.extended,
            pricing: self.controls.pricing,
        }
    }

    pub(super) fn set_query(&mut self, query: Query) {
        self.period = query.period;
        self.breakdown = query.breakdown;
        self.controls.extended = query.extended;
        self.controls.pricing = query.pricing;
    }

    pub(super) fn reset_collection(&mut self) {
        let query = self.query();
        *self = Self::default();
        self.set_query(Query {
            period: query.period,
            breakdown: query.breakdown,
            ..Query::default()
        });
    }

    pub(super) fn apply_benchmark_controls(&mut self, controls: BenchmarkControls) {
        self.set_query(controls.query);
        if let Some(graph) = controls.graph {
            self.controls.graph = graph;
        }
        if let Some(tools) = controls.tools {
            self.controls.tools = tools.into_iter().map(|tool| tool.id().to_owned()).collect();
        }
        if let Some(tool_ids) = controls.tool_ids {
            self.controls.tools = tool_ids;
        }
        if let Some(models) = controls.models {
            self.controls.models = models;
        }
    }

    fn presentation(&self, frame: &Frame, chart: Option<&ModelChart<'_>>) -> Option<Presentation> {
        if self.controls.extended.is_some() && frame.extended_status.is_some()
            || self.controls.pricing && frame.model_report.as_ref()?.pricing.is_none()
        {
            return None;
        }
        let mut tokens = BTreeMap::<String, u128>::new();
        match self.breakdown {
            TrendBreakdown::Tool => {
                for counts in frame.days.iter().filter_map(|day| day.tokens) {
                    for (tool, count) in Tool::ALL.into_iter().zip(counts) {
                        if count != 0
                            && (self.controls.tools.is_empty()
                                || self.controls.tools.contains(tool.id()))
                        {
                            *tokens.entry(tool.name().to_owned()).or_default() += u128::from(count);
                        }
                    }
                }
            }
            TrendBreakdown::Model => {
                let chart = chart?;
                for index in 0..frame.days.len() {
                    if !chart.incomplete_on_day(index) {
                        for (model, count) in chart.models(index) {
                            *tokens.entry(model.to_owned()).or_default() += count;
                        }
                    }
                }
            }
        }
        Some(Presentation {
            query: TrendRangeEvidence {
                period: self.period,
                extended_days: self.controls.extended.map(ExtendedRange::days),
                by_model: self.breakdown == TrendBreakdown::Model,
                candles: self.controls.graph == Graph::Candles,
                pricing: self.controls.pricing,
            },
            tools: Tool::ALL
                .into_iter()
                .filter(|tool| self.controls.tools.contains(tool.id()))
                .collect(),
            models: self.controls.models.clone(),
            days: frame.days.len(),
            tokens,
            ledger: None,
        })
    }

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        frame: Option<&Frame>,
        benchmark: bool,
        separate: bool,
    ) {
        if separate {
            self.draw_separate_local(ui, frame, benchmark);
            return;
        }
        self.controls.dates(ui, &mut self.period);
        let current = self.query();
        let frame = frame.filter(|frame| frame.query == current);
        let days = frame.map_or(&[][..], |frame| frame.days.as_slice());
        let model_report = frame.and_then(|frame| frame.model_report.as_deref());
        let pricing_error = model_report.and_then(|report| report.pricing_error);
        let palette = Palette::workspace(ui);
        let chart = model_report
            .filter(|_| self.breakdown == TrendBreakdown::Model)
            .map(|report| ModelChart::new(days, report, palette));
        let empty_aliases = Aliases::default();
        let aliases = frame.map_or(&empty_aliases, |frame| &frame.aliases);
        self.controls
            .filters(ui, &mut self.breakdown, days, chart.as_ref(), aliases);
        let Some(frame) = frame.filter(|_| self.query() == current) else {
            ui.small("Reading daily usage…");
            return;
        };
        let filtered_chart = chart
            .as_ref()
            .filter(|_| !self.controls.models.is_empty())
            .map(|chart| chart.filtered(&self.controls.models, palette));
        let displayed_chart = filtered_chart.as_ref().or(chart.as_ref());
        let today = frame.today;
        let totals = range_totals(days).filter(|_| !days.is_empty());
        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("dashboard-trends")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(error) = frame.history_error {
                    ui.label(error);
                }
                if self.controls.extended.is_some() {
                    if let Some(status) = frame.extended_status {
                        ui.label(status);
                    } else if days.is_empty() {
                        ui.label("No recorded daily history.");
                    }
                    if let Some(first) = days.first() {
                        let language = desktop_locale::language(ui);
                        ui.small(format!(
                            "{} – {}",
                            history_date(language, first.date),
                            history_date(language, today)
                        ));
                    }
                }
                if days.is_empty() {
                    return;
                }
                if self.controls.pricing {
                    let pricing = model_report.and_then(|report| report.pricing.as_ref());
                    let problem = pricing_error.or(frame.model_error);
                    if let Some(error) = problem {
                        ui.label(error);
                    }
                    if let Some(pricing) = pricing {
                        dashboard_trend_costs::draw(
                            ui,
                            days,
                            pricing,
                            displayed_chart,
                            &self.controls,
                            self.breakdown,
                            (&frame.aliases, frame.currency, false),
                        );
                    } else if problem.is_none() {
                        ui.label("Reading daily cost…");
                    }
                    return;
                }
                match self.breakdown {
                    TrendBreakdown::Tool => {
                        if self.controls.tools.is_empty() {
                            self.controls.draw(ui, days, days, BarMode::Tool, true);
                        } else {
                            let mut filtered = days.to_vec();
                            filter_tools(&mut filtered, &self.controls.tools);
                            self.controls.draw(ui, &filtered, days, BarMode::Tool, true);
                        }
                    }
                    TrendBreakdown::Model => {
                        if let Some(error) = frame.model_error {
                            ui.label(error);
                        }
                        if let Some(chart) = &chart {
                            self.controls.draw(
                                ui,
                                days,
                                days,
                                BarMode::Model(displayed_chart.unwrap_or(chart), &frame.aliases),
                                true,
                            );
                            let scope = (self.period, self.controls.extended);
                            let ready = if self.controls.extended.is_some() {
                                frame.extended_status.is_none()
                            } else {
                                totals.is_some()
                            };
                            if benchmark
                                && ready
                                && frame.model_error.is_none()
                                && self.reported_models != Some(scope)
                            {
                                self.reported_models = Some(scope);
                                emit_benchmark(BenchmarkEvent::ModelTrends {
                                    range: self.period,
                                    extended_days: self.controls.extended.map(ExtendedRange::days),
                                    days: days
                                        .iter()
                                        .enumerate()
                                        .map(|(index, day)| {
                                            (
                                                day.date,
                                                chart
                                                    .models(index)
                                                    .map(|(model, n)| (model.to_owned(), n))
                                                    .collect(),
                                            )
                                        })
                                        .collect(),
                                });
                            }
                        } else if frame.model_error.is_none() {
                            ui.label("Reading daily model usage…");
                        }
                    }
                }
                let unfiltered = match self.breakdown {
                    TrendBreakdown::Tool => self.controls.tools.is_empty(),
                    TrendBreakdown::Model => self.controls.models.is_empty(),
                };
                if unfiltered {
                    show_range_summary(ui, days, totals, frame.tool_rows);
                }
            });
        let rendered = totals.map(|totals| (days.len(), totals));
        if benchmark && rendered != self.reported_dashboard {
            self.reported_dashboard = rendered;
            if let Some((days, [codex, claude, ..])) = rendered {
                emit_benchmark(BenchmarkEvent::Dashboard {
                    days,
                    codex,
                    claude,
                });
            }
        }
    }

    fn draw_separate_local(&mut self, ui: &mut Ui, frame: Option<&Frame>, benchmark: bool) {
        let current = self.query();
        let frame = frame.filter(|frame| frame.query == current);
        let days = frame.map_or(&[][..], |frame| frame.days.as_slice());
        let model_report = frame.and_then(|frame| frame.model_report.as_deref());
        let palette = Palette::workspace(ui);
        let chart = model_report
            .filter(|_| current.breakdown == TrendBreakdown::Model)
            .map(|report| ModelChart::new(days, report, palette));
        let no_aliases = Aliases::default();
        let aliases = frame.map_or(&no_aliases, |frame| &frame.aliases);
        egui::ScrollArea::vertical()
            .id_salt("dashboard-trends")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut card = data_card_frame(ui).begin(ui);
                let inside = &mut card.content_ui;
                inside.set_min_width(inside.available_width());
                self.separate_toolbar(inside, aliases, benchmark, |axis, selected| {
                    local_options(axis, days, chart.as_ref(), aliases, selected)
                });
                inside.add_space(8.0);
                let Some(frame) = frame.filter(|_| self.query() == current) else {
                    inside.small("Reading daily usage…");
                    card.end(ui);
                    return;
                };
                if let Some(error) = frame.history_error {
                    inside.label(error);
                }
                if let Some(status) = frame.extended_status.filter(|_| current.extended.is_some()) {
                    inside.label(status);
                }
                if days.is_empty() {
                    inside.label("No recorded daily history.");
                    card.end(ui);
                    return;
                }
                let by_model = self.breakdown == TrendBreakdown::Model;
                let filtered_chart = chart
                    .as_ref()
                    .filter(|_| !self.controls.models.is_empty())
                    .map(|chart| chart.filtered(&self.controls.models, palette));
                let visible_chart = filtered_chart.as_ref().or(chart.as_ref());
                let reports = model_report.and_then(|report| report.pricing.as_ref());
                let prices = dashboard_trend_costs::priced_days(
                    days,
                    reports,
                    visible_chart,
                    &self.controls,
                    by_model,
                );
                let mut filtered_days = Vec::new();
                let mut draw_mode = None;
                let mut plot_days = days;
                let cost_error = model_report.and_then(|report| report.pricing_error);
                if self.controls.pricing {
                    if let Some(error) = cost_error.or(frame.model_error) {
                        inside.label(error);
                    }
                    if reports.is_some() {
                        dashboard_trend_costs::price_panel(
                            inside,
                            &prices,
                            visible_chart,
                            self.controls.graph,
                            by_model,
                            (aliases, frame.currency),
                        );
                    } else if cost_error.or(frame.model_error).is_none() {
                        inside.label("Reading daily cost…");
                    }
                } else {
                    if by_model {
                        draw_mode = visible_chart.map(|chart| BarMode::Model(chart, aliases));
                        if let Some(error) = frame.model_error.or(if draw_mode.is_none() {
                            Some("Reading daily model usage…")
                        } else {
                            None
                        }) {
                            inside.label(error);
                        }
                    } else {
                        if !self.controls.tools.is_empty() {
                            filtered_days.extend_from_slice(days);
                            filter_tools(&mut filtered_days, &self.controls.tools);
                            plot_days = &filtered_days;
                        }
                        draw_mode = Some(BarMode::Tool);
                    }
                    if let Some(mode) = draw_mode {
                        self.controls.plot(inside, plot_days, mode);
                    }
                }
                card.end(ui);
                ui.add_space(8.0);
                let ledger = dashboard_trend_costs::render_ledger(
                    ui,
                    days,
                    &prices,
                    visible_chart,
                    &self.controls,
                    by_model,
                    (aliases, frame.currency, benchmark),
                );
                if let Some(mode) = draw_mode {
                    exact_counts(ui, plot_days, mode);
                }
                if benchmark && let Some(mut presentation) = self.presentation(frame, visible_chart)
                {
                    presentation.ledger = ledger;
                    if self.reported_presentation.as_ref() != Some(&presentation) {
                        self.reported_presentation = Some(presentation.clone());
                        emit_benchmark(BenchmarkEvent::SeparateTrends { presentation });
                    }
                }
            });
    }
}

pub(super) struct Frame {
    pub query: Query,
    today: NaiveDate,
    days: Vec<ChartDay>,
    history_error: Option<&'static str>,
    extended_status: Option<&'static str>,
    model_report: Option<Arc<ModelTrends>>,
    model_error: Option<&'static str>,
    aliases: Aliases,
    currency: currency::Display,
    tool_rows: ToolRows,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            query,
            today,
            days,
            history_error,
            extended_status,
            model_report,
            model_error,
            aliases,
            currency,
            tool_rows,
        } = other;
        self.query == *query
            && self.today == *today
            && self.days == *days
            && self.history_error == *history_error
            && self.extended_status == *extended_status
            && super::dashboard::same_report(&self.model_report, model_report)
            && self.model_error == *model_error
            && self.aliases == *aliases
            && self.currency == *currency
            && self.tool_rows == *tool_rows
    }
}

impl TrayApp {
    pub(super) fn prepare_trends(
        &self,
        query: Query,
        activity: &ActivityView,
        model_report: Option<&Arc<ModelTrends>>,
        model_error: Option<&'static str>,
    ) -> Frame {
        let today = Local::now().date_naive();
        let history = self
            .history
            .as_ref()
            .filter(|history| history.through == today);
        let days = if let Some(range) = query.extended {
            activity.trend_days(today, range, history, self.snapshot.as_ref())
        } else {
            chart_days(query.period, today, history, self.snapshot.as_ref())
        };
        let model_start = if query.extended.is_some() {
            crate::calendar::activity_start(today)
        } else {
            crate::history::window_start(today)
        };
        Frame {
            query,
            today,
            days,
            history_error: self.history_error.or(self.message),
            extended_status: activity.trend_status(today),
            model_report: model_report
                .filter(|report| report.through == today && report.first <= model_start)
                .cloned(),
            model_error,
            aliases: self.model_settings.aliases.clone(),
            currency: self.currency.display(),
            tool_rows: self.appearance.tool_rows(),
        }
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use crate::usage::core_counts;

    #[test]
    fn model_filter_evidence_keeps_unattributed_days_unavailable() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let report = ModelTrends {
            first: day,
            through: day,
            days: BTreeMap::from([(
                day,
                BTreeMap::from([(Tool::Codex, BTreeMap::from([("example-model".into(), 30)]))]),
            )]),
            pricing: None,
            pricing_error: Some("The scanner returned unreadable prices."),
        };
        let query = Query {
            breakdown: TrendBreakdown::Model,
            ..Query::default()
        };
        let mut view = View::default();
        view.set_query(query);
        view.controls.models.insert("example-model".into());
        let profile = tempfile::tempdir().unwrap();
        let frame = Frame {
            query,
            today: day,
            days: vec![ChartDay {
                date: day,
                tokens: Some(core_counts(40, 0)),
            }],
            history_error: None,
            extended_status: None,
            model_report: Some(Arc::new(report)),
            model_error: None,
            aliases: Aliases::default(),
            currency: currency::Settings::open(profile.path()).display(),
            tool_rows: ToolRows::default(),
        };
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let palette = Palette::workspace(ui);
            let original =
                ModelChart::new(&frame.days, frame.model_report.as_deref().unwrap(), palette);
            assert_eq!(
                BarMode::Model(&original, &frame.aliases).day_total(0, &frame.days[0]),
                Some(40)
            );
            let selected = original.filtered(&view.controls.models, palette);
            assert!(
                BarMode::Model(&selected, &frame.aliases)
                    .day_total(0, &frame.days[0])
                    .is_none()
            );
            let result = view.presentation(&frame, Some(&selected)).unwrap();
            assert!(result.tokens.is_empty());
            view.controls.models.clear();
            view.draw(ui, Some(&frame), true, true);
            let presented = view.reported_presentation.as_ref().unwrap();
            assert!(presented.ledger.as_ref().unwrap().rows[&day].usd.is_none());
        });
        output.textures_delta.clear();
    }

    #[test]
    fn resetting_collection_keeps_the_widget_range_and_breakdown() {
        let mut view = View::default();
        view.set_query(Query {
            period: Period::Last7,
            breakdown: TrendBreakdown::Model,
            extended: Some(ExtendedRange::Last90),
            pricing: true,
        });
        view.controls.models.insert("example-model".into());
        view.reset_collection();
        assert_eq!(
            view.query(),
            Query {
                period: Period::Last7,
                breakdown: TrendBreakdown::Model,
                ..Query::default()
            }
        );
        assert!(view.controls.models.is_empty());
    }
}
