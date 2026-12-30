//! The chart, legend and daily ledger in the Dashboard window's Trends page.

use super::scoped::{self, TrendAmount, TrendDays};
use super::*;
use crate::desktop_locale::{Language, Text, fill, phrase};
use crate::desktop_look::{bold, font, heavy_font, rows, scaled};
use crate::windows::dashboard_day::{self, DayDetail, cost, priced};
use crate::windows::dashboard_drawer::{self as drawer, Head};
use crate::windows::detail_tokens;
use crate::windows::model_chart::UNAVAILABLE;
use chrono::Days;
use eframe::egui::{
    Align, Align2, CornerRadius, FontId, Rect, Response, Sense, Shape, Stroke, pos2, vec2,
};
use std::borrow::Cow;

const CHART_HEIGHT: f32 = 290.0;
const LEDGER_HEIGHT: f32 = 232.0;
const ROW_HEIGHT: f32 = 28.0;
const PAGE: usize = 60;
const NO_MATCH: &str = "No usage for this selection";
const NO_RECORD: &str = "No usage recorded";
const UNNAMED: &str = "Model names are missing for part of this usage.";
const COLUMNS: [f32; 5] = [92.0, 110.0, 90.0, 84.0, 70.0];

#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Local(&'a Frame),
    Devices(&'a scoped::Frame),
}

/// A cheap way to tell that a panel was built from this input.
#[derive(PartialEq)]
enum Origin {
    Local(u64),
    Devices(scoped::Frame),
}

impl<'a> Input<'a> {
    fn origin(self) -> Origin {
        match self {
            Self::Local(frame) => Origin::Local(frame.stamp),
            Self::Devices(frame) => Origin::Devices(frame.clone()),
        }
    }

    fn matches(self, origin: &Origin) -> bool {
        match (self, origin) {
            (Self::Local(frame), Origin::Local(stamp)) => frame.stamp == *stamp,
            (Self::Devices(frame), Origin::Devices(old)) => frame == old,
            _ => false,
        }
    }

    fn today(self) -> NaiveDate {
        match self {
            Self::Local(frame) => frame.today,
            Self::Devices(frame) => frame.today,
        }
    }

    pub(super) fn aliases(self) -> &'a Aliases {
        match self {
            Self::Local(frame) => &frame.aliases,
            Self::Devices(frame) => &frame.aliases,
        }
    }

    fn currency(self) -> currency::Display {
        match self {
            Self::Local(frame) => frame.currency,
            Self::Devices(frame) => frame.currency,
        }
    }

    fn days(self) -> Cow<'a, TrendDays> {
        match self {
            Self::Local(frame) => Cow::Owned(scoped::local_days(
                frame.before.as_deref().into_iter().chain(&frame.days),
                frame.model_report.as_deref(),
            )),
            Self::Devices(frame) => frame
                .report
                .as_ref()
                .map_or_else(Cow::default, |report| Cow::Borrowed(&*report.days)),
        }
    }

    /// Messages above the chart, and whether the chart and the ledger have their data.
    fn status(self, query: Query) -> ([Option<&'static str>; 3], bool, bool) {
        let by_model = query.breakdown == TrendBreakdown::Model;
        let Self::Local(frame) = self else {
            return ([None; 3], true, true);
        };
        let report = frame.model_report.as_deref();
        let ledger = !by_model || report.is_some();
        let priced = !query.pricing || report.is_some_and(|report| report.pricing.is_some());
        let error = report
            .and_then(|report| report.pricing_error)
            .filter(|_| query.pricing)
            .or(frame.model_error)
            .filter(|_| by_model || query.pricing);
        let waiting = if !ledger {
            Some("Reading daily model usage…")
        } else if !priced {
            Some("Reading daily cost…")
        } else {
            None
        };
        (
            [
                frame.history_error,
                frame.extended_status.filter(|_| query.extended.is_some()),
                error.or(waiting),
            ],
            ledger && priced,
            ledger,
        )
    }
}

struct Series {
    name: String,
    label: String,
    color: Color32,
    usage: TrendAmount,
    value: f64,
    text: String,
    share: String,
}

struct Day {
    date: NaiveDate,
    /// `None` when nothing was recorded.
    usage: Option<TrendAmount>,
    /// Positions in `Panel::series`, in stacking order.
    series: Vec<(usize, TrendAmount)>,
}

struct Row {
    day: usize,
    lead: Option<usize>,
    date: String,
    tokens: String,
    cost: String,
    change: Option<i64>,
    rising: Option<bool>,
}

struct Geometry {
    plot: Rect,
    graph: Graph,
    solo: Option<usize>,
    shapes: Vec<Shape>,
    candles: Vec<Option<Candle<f64>>>,
    stride: usize,
    labels: Vec<(f32, String)>,
}

/// The prepared page. It's rebuilt when its data, filters or appearance change.
pub(super) struct Panel {
    origin: Origin,
    query: Query,
    picks: BTreeSet<String>,
    look: Look,
    currency: currency::Display,
    notes: [Option<&'static str>; 3],
    chart_ready: bool,
    no_match: bool,
    confirmed_empty: bool,
    pub(super) options: Vec<(String, String)>,
    series: Vec<Series>,
    days: Vec<Day>,
    rows: Vec<Row>,
    peak: f64,
    ticks: [String; 5],
    geometry: Option<Geometry>,
}

#[derive(PartialEq)]
struct Look {
    palette: Palette,
    language: Language,
    /// Changes with the compact number units.
    units: String,
}

impl Look {
    fn read(ui: &Ui) -> Self {
        let language = desktop_locale::language(ui);
        Self {
            palette: Palette::workspace(ui),
            language,
            units: detail_tokens::Mode::read(ui).compact_count(100_000_000, language),
        }
    }
}

impl Panel {
    fn new(ui: &Ui, input: Input<'_>, query: Query, picks: &BTreeSet<String>, look: Look) -> Self {
        let mode = detail_tokens::Mode::read(ui);
        let currency = input.currency();
        let by_model = query.breakdown == TrendBreakdown::Model;
        let Look {
            palette, language, ..
        } = look;
        let source = input.days();
        let (mut notes, chart_ready, ledger_ready) = input.status(query);
        let label = |name: &str| {
            match name {
                UNAVAILABLE => language.text(Text::DashboardFlowModelUnavailable),
                scoped::TOOL_UNAVAILABLE | crate::usage::OTHER_MODELS => language.phrase(name),
                _ if by_model => super::super::model_label(input.aliases(), name),
                _ => scoped::series_label(name, false),
            }
            .to_owned()
        };
        let mut options: Vec<_> = source
            .values()
            .flat_map(|day| scoped::series(day, by_model))
            .filter(|(_, amount)| amount.tokens > 0 || amount.usd > 0.0)
            .map(|(name, _)| name)
            .chain(picks)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|name| (label(name), name.clone()))
            .collect();
        options.sort_by_cached_key(|(label, name)| (label.to_lowercase(), name.clone()));

        let (before, points) = if ledger_ready {
            scoped::project(&source, input.today(), query, picks)
        } else {
            Default::default()
        };
        if let Input::Devices(frame) = input {
            notes[0] = match &frame.report {
                None => Some("Device History is unavailable."),
                Some(report) if scoped::partial_in_plot(report, &points) => {
                    Some("Some devices did not provide daily History.")
                }
                _ => None,
            };
        } else if by_model && points.iter().any(|point| point.unnamed) {
            notes[2] = notes[2].or(Some(UNNAMED));
        }
        let value = |amount: &TrendAmount| {
            if query.pricing {
                amount.usd
            } else {
                amount.tokens as f64
            }
        };
        let mut totals = BTreeMap::<&str, TrendAmount>::new();
        for (&name, amount) in points.iter().flat_map(|point| &point.series) {
            totals.entry(name).or_default().add(*amount);
        }
        let grand: f64 = totals.values().map(value).sum();
        let mut ranked: Vec<_> = totals.into_iter().collect();
        ranked.sort_by(|left, right| value(&right.1).total_cmp(&value(&left.1)));
        let index: BTreeMap<_, _> = ranked
            .iter()
            .enumerate()
            .map(|(index, (name, _))| (*name, index))
            .collect();
        let series = ranked
            .iter()
            .map(|&(name, usage)| Series {
                name: name.to_owned(),
                label: label(name),
                color: match name {
                    UNAVAILABLE | scoped::TOOL_UNAVAILABLE => palette.secondary,
                    crate::usage::OTHER_MODELS => palette.extra_model,
                    _ if by_model => palette.model_color(name),
                    _ => palette.named_tool_color(name),
                },
                usage,
                value: value(&usage),
                text: if query.pricing {
                    cost(currency, language, &usage)
                } else {
                    mode.compact_count(usage.tokens, language)
                },
                share: language.decimal(format!("{:.1}%", value(&usage) / grand * 100.0)),
            })
            .collect();
        let days: Vec<_> = points
            .iter()
            .map(|point| {
                let mut series: Vec<_> = point
                    .series
                    .iter()
                    .map(|(name, amount)| (index[name], *amount))
                    .collect();
                series.sort_unstable_by_key(|(index, _)| *index);
                Day {
                    date: point.date,
                    usage: point.amount,
                    series,
                }
            })
            .collect();
        let used = |amount: &TrendAmount| amount.tokens > 0 || amount.usd > 0.0;
        let no_match = ledger_ready
            && !picks.is_empty()
            && !days.iter().filter_map(|day| day.usage.as_ref()).any(used);
        let rows = days
            .iter()
            .enumerate()
            .rev()
            .filter(|_| !no_match)
            .filter_map(|(index, day)| {
                let usage = day.usage?;
                let previous = match index.checked_sub(1) {
                    Some(previous) => days[previous].usage,
                    None => before,
                };
                let change = previous.filter(|old| old.tokens > 0).map(|old| {
                    (usage.tokens as f64 - old.tokens as f64) / old.tokens as f64 * 100.0
                });
                Some(Row {
                    day: index,
                    lead: day
                        .series
                        .iter()
                        .filter(|(_, amount)| amount.tokens > 0)
                        .max_by_key(|(index, amount)| (amount.tokens, std::cmp::Reverse(*index)))
                        .map(|(index, _)| *index),
                    date: language.short_date(day.date),
                    tokens: mode.compact_count(usage.tokens, language),
                    cost: cost(currency, language, &usage),
                    // Halves round up, as in Math.round.
                    change: change.map(|change| (change + 0.5).floor() as i64),
                    rising: change
                        .filter(|change| *change != 0.0)
                        .map(|change| change > 0.0),
                })
            })
            .collect();
        let peak = days
            .iter()
            .filter_map(|day| day.usage.as_ref())
            .map(value)
            .fold(1.0, f64::max);
        let ticks = std::array::from_fn(|tick| {
            let value = peak * tick as f64 / 4.0;
            if query.pricing {
                currency.compact_dashboard_cost(value, mode.compact(language))
            } else {
                mode.compact_count(value.round() as u128, language)
            }
        });
        // A shorter local range doesn't show whether older usage exists.
        let complete = match input {
            Input::Local(_) => query.extended == Some(ExtendedRange::All),
            Input::Devices(_) => true,
        };
        Self {
            origin: input.origin(),
            query,
            picks: picks.clone(),
            currency,
            chart_ready: chart_ready && days.iter().any(|day| day.usage.is_some()),
            no_match,
            confirmed_empty: complete
                && picks.is_empty()
                && source.is_empty()
                && notes.iter().all(Option::is_none),
            notes,
            options,
            series,
            days,
            rows,
            peak,
            ticks,
            geometry: None,
            look,
        }
    }

    /// The day behind a ledger row.
    pub(super) fn day(&self, index: usize) -> Option<DayDetail> {
        let day = &self.days[index];
        let mut series: Vec<_> = day
            .series
            .iter()
            .filter(|(_, amount)| amount.tokens > 0)
            .map(|(index, amount)| {
                let series = &self.series[*index];
                (series.label.clone(), series.color, *amount)
            })
            .collect();
        series.sort_by_key(|(_, _, amount)| std::cmp::Reverse(amount.tokens));
        Some(DayDetail {
            date: day.date,
            by_model: self.query.breakdown == TrendBreakdown::Model,
            usage: day.usage?,
            series,
        })
    }

    fn value(&self, amount: &TrendAmount) -> f64 {
        if self.query.pricing {
            amount.usd
        } else {
            amount.tokens as f64
        }
    }

    fn exact(&self, amount: &TrendAmount) -> String {
        if self.query.pricing {
            cost(self.currency, self.look.language, amount)
        } else {
            self.look.language.count(amount.tokens)
        }
    }

    /// How much usage a shown cost leaves out.
    fn unpriced(&self, ui: &mut Ui, usage: &TrendAmount) {
        if usage.unpriced > 0 && (self.query.pricing || usage.usd > 0.0) {
            let language = self.look.language;
            let count = language.count(usage.unpriced);
            let name = language.text(Text::UnpricedTokens);
            ui.label(RichText::new(format!("{count} {name}")).weak());
        }
    }

    fn geometry(&self, plot: Rect, graph: Graph, solo: Option<usize>) -> Geometry {
        let y = |value: f64| plot.bottom() - plot.height() * (value / self.peak) as f32;
        let mut shapes = Vec::new();
        let mut candles = Vec::new();
        let mut stride = 1;
        let mut slots = self.days.len();
        if graph == Graph::Candles {
            stride = if slots <= 10 {
                2
            } else {
                let target = (plot.width() / 24.0).round().max(8.0);
                (slots as f32 / target).round().max(3.0) as usize
            };
            let values: Vec<_> = self
                .days
                .iter()
                .map(|day| {
                    let usage = day.usage.as_ref()?;
                    // Usage without a price is a gap, as in the ledger.
                    if self.query.pricing {
                        priced(usage)
                    } else {
                        Some(usage.tokens as f64)
                    }
                })
                .collect();
            slots = slots.div_ceil(stride);
            candles.resize(slots, None);
            for candle in super::candles(&values, stride) {
                let slot = slots - 1 - (values.len() - 1 - candle.end) / stride;
                candles[slot] = Some(candle);
            }
        }
        let pitch = plot.width() / slots.max(1) as f32;
        let center = |slot: usize| plot.left() + pitch * (slot as f32 + 0.5);
        if graph == Graph::Bars {
            let half = pitch * 0.35;
            for (slot, day) in self.days.iter().enumerate() {
                let x = center(slot);
                let top = day
                    .series
                    .iter()
                    .rposition(|(_, amount)| self.value(amount) > 0.0);
                let mut sum = 0.0;
                for (position, (index, amount)) in day.series.iter().enumerate() {
                    let value = self.value(amount);
                    if value <= 0.0 {
                        continue;
                    }
                    let bar =
                        Rect::from_min_max(pos2(x - half, y(sum + value)), pos2(x + half, y(sum)));
                    sum += value;
                    let radius = if top == Some(position) {
                        half.min(bar.height()).min(3.0) as u8
                    } else {
                        0
                    };
                    let color = self.series[*index].color;
                    shapes.push(Shape::rect_filled(
                        bar,
                        CornerRadius {
                            nw: radius,
                            ne: radius,
                            ..CornerRadius::ZERO
                        },
                        if solo.is_some_and(|solo| solo != *index) {
                            color.gamma_multiply(0.16)
                        } else {
                            color
                        },
                    ));
                }
            }
        } else {
            for (slot, candle) in candles.iter().enumerate() {
                let Some(candle) = candle else { continue };
                let color = if candle.close >= candle.open {
                    Color32::from_rgb(78, 199, 127)
                } else {
                    Color32::from_rgb(240, 106, 123)
                };
                let x = center(slot);
                let top = y(candle.open.max(candle.close));
                let bottom = y(candle.open.min(candle.close)).max(top + 1.0);
                shapes.push(Shape::line_segment(
                    [pos2(x, y(candle.high)), pos2(x, y(candle.low))],
                    Stroke::new(1.5, color),
                ));
                shapes.push(Shape::rect_filled(
                    Rect::from_min_max(pos2(x - pitch * 0.3, top), pos2(x + pitch * 0.3, bottom)),
                    1,
                    color,
                ));
            }
        }
        // The newest candle is always full, so the oldest may cover fewer days.
        let first = |slot: usize| (self.days.len() + slot * stride).saturating_sub(slots * stride);
        Geometry {
            plot,
            graph,
            solo,
            shapes,
            candles,
            stride,
            labels: (0..slots)
                .step_by(slots.div_ceil(9).max(1))
                .map(|slot| {
                    let date = self.days[first(slot)].date;
                    (center(slot), self.look.language.short_date(date))
                })
                .collect(),
        }
    }

    fn chart(&mut self, ui: &mut Ui, graph: Graph, solo: Option<usize>) {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), CHART_HEIGHT), Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        let plot = plot_area(rect, 56.0);
        if self
            .geometry
            .as_ref()
            .is_none_or(|old| old.plot != plot || old.graph != graph || old.solo != solo)
        {
            self.geometry = Some(self.geometry(plot, graph, solo));
        }
        let Some(geometry) = &self.geometry else {
            return;
        };
        let small = font(ui, 10.0);
        let ink = ui.visuals().text_color();
        let painter = ui.painter();
        for (tick, text) in self.ticks.iter().enumerate() {
            let y = plot.bottom() - plot.height() * tick as f32 / 4.0;
            painter.hline(plot.x_range(), y, (1.0, ink.gamma_multiply(0.07)));
            painter.text(
                pos2(plot.left() - 8.0, y),
                Align2::RIGHT_CENTER,
                text,
                small.clone(),
                ink.gamma_multiply(0.55),
            );
        }
        if graph == Graph::Bars {
            painter.hline(
                plot.x_range(),
                plot.bottom(),
                (1.0, ink.gamma_multiply(0.18)),
            );
        }
        painter.extend(geometry.shapes.iter().cloned());
        for (x, text) in &geometry.labels {
            date_label(ui, rect, *x, text, 0.55);
        }
        let slots = if graph == Graph::Bars {
            self.days.len()
        } else {
            geometry.candles.len()
        };
        let pitch = plot.width() / slots as f32;
        let Some(slot) = response
            .hover_pos()
            .filter(|at| plot.contains(*at))
            .map(|at| (((at.x - plot.left()) / pitch) as usize).min(slots - 1))
        else {
            return;
        };
        painter.rect_filled(
            Rect::from_x_y_ranges(
                plot.left() + pitch * slot as f32..=plot.left() + pitch * (slot + 1) as f32,
                plot.y_range(),
            ),
            0,
            ink.gamma_multiply(0.08),
        );
        let Some(pointer) = response.hover_pos() else {
            return;
        };
        const ROOM: egui::Margin = egui::Margin::symmetric(11, 8);
        let mut tip = egui::Tooltip::for_widget(&response);
        let anchor = Rect::from_center_size(pointer, egui::Vec2::splat(1.0));
        tip.popup = tip.popup.anchor(anchor).gap(12.0);
        tip.popup = tip.popup.align(egui::RectAlign::TOP);
        tip.popup = tip.popup.frame(egui::Frame::new().inner_margin(ROOM));
        tip.show(|ui| {
            drawer::glass_hint_with(ui, ROOM, 11, 0.78, |ui| match graph {
                Graph::Bars => self.bar_tip(ui, &self.days[slot], false),
                Graph::Candles => {
                    let end = self.days.len() - (slots - 1 - slot) * geometry.stride;
                    let days = &self.days[end.saturating_sub(geometry.stride)..end];
                    self.candle_tip(ui, days, geometry.candles[slot].as_ref());
                }
            })
        });
    }

    /// `exact` counts the tokens to the last one.
    fn bar_tip(&self, ui: &mut Ui, day: &Day, exact: bool) {
        let date = self.look.language.short_date(day.date);
        let Some(usage) = &day.usage else {
            ui.label(bold(ui, format!("{date} · {}", phrase(ui, NO_RECORD))));
            return;
        };
        let mode = detail_tokens::Mode::read(ui);
        let short = |amount: &TrendAmount| match exact || self.query.pricing {
            true => self.exact(amount),
            false => mode.compact_count(amount.tokens, self.look.language),
        };
        ui.label(bold(ui, format!("{date} · {}", short(usage))));
        let rows = day.series.iter().rev().map(|(index, amount)| {
            let series = &self.series[*index];
            let value = short(amount);
            (Some(series.color), series.label.as_str(), value)
        });
        tip_rows(ui, rows.collect());
        self.unpriced(ui, usage);
    }

    fn candle_tip(&self, ui: &mut Ui, days: &[Day], candle: Option<&Candle<f64>>) {
        let language = self.look.language;
        let mut head = history_date(language, days[0].date);
        if let [_, .., last] = days {
            head = format!("{head} – {}", history_date(language, last.date));
        }
        ui.label(bold(ui, head));
        let mut usage = TrendAmount::default();
        let recorded = days.iter().filter_map(|day| day.usage);
        recorded.for_each(|day| usage.add(day));
        let Some(candle) = candle else {
            if usage.tokens == 0 {
                ui.label(phrase(ui, NO_RECORD));
            }
            self.unpriced(ui, &usage);
            return;
        };
        let rows = [
            ("O", candle.open),
            ("H", candle.high),
            ("L", candle.low),
            ("C", candle.close),
        ]
        .map(|(name, value)| {
            let text = if self.query.pricing {
                self.currency.dashboard_cost(language, value)
            } else {
                language.count(value as u128)
            };
            (None, name, text)
        });
        tip_rows(ui, rows.into());
        self.unpriced(ui, &usage);
    }

    /// Returns the series whose row was pressed.
    fn legend(&self, ui: &mut Ui, solo: Option<usize>) -> Option<usize> {
        let shown = self.series.iter().take_while(|row| row.value > 0.0).count();
        if shown == 0 {
            return None;
        }
        ui.add_space(8.0);
        let font = font(ui, 12.0);
        let text = ui.visuals().text_color();
        let columns = ((ui.available_width() + 12.0) / 222.0).floor().max(1.0) as usize;
        let mut pressed = None;
        egui::ScrollArea::vertical()
            .id_salt("trend-legend")
            .max_height(150.0)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 4.0);
                let width = (ui.available_width() - 12.0 * (columns - 1) as f32) / columns as f32;
                for start in (0..shown).step_by(columns) {
                    ui.horizontal(|ui| {
                        for index in start..(start + columns).min(shown) {
                            let row = &self.series[index];
                            let (rect, response) =
                                ui.allocate_exact_size(vec2(width, 26.0), Sense::click());
                            let selected = solo == Some(index);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::Button,
                                    true,
                                    selected,
                                    format!("{}, {}, {}", row.label, row.text, row.share),
                                )
                            });
                            drawer::row_background(ui, &response, 7.0);
                            if selected {
                                ui.painter().rect_filled(rect, 7, text.gamma_multiply(0.1));
                            }
                            let dim = if solo.is_none() || selected { 1.0 } else { 0.4 };
                            let inner = rect.shrink2(vec2(8.0, 0.0));
                            let share = 44.0;
                            let value = rows::text_width(ui, &row.text) * 1.1 + 10.0;
                            swatch(ui, inner, 10.0, row.color.gamma_multiply(dim));
                            cell(
                                ui,
                                inner
                                    .with_min_x(inner.left() + 18.0)
                                    .with_max_x(inner.right() - share - value - 8.0),
                                &row.label,
                                &font,
                                text.gamma_multiply(0.92 * dim),
                                Align::Min,
                            );
                            cell(
                                ui,
                                inner
                                    .with_min_x(inner.right() - share - value)
                                    .with_max_x(inner.right() - share),
                                &row.text,
                                &font,
                                text.gamma_multiply(0.84 * dim),
                                Align::Max,
                            );
                            cell(
                                ui,
                                inner.with_min_x(inner.right() - share),
                                &row.share,
                                &font,
                                text.gamma_multiply(0.56 * dim),
                                Align::Max,
                            );
                            let tip = |ui: &mut Ui| {
                                ui.label(bold(
                                    ui,
                                    format!("{} · {}", row.label, self.exact(&row.usage)),
                                ));
                                self.unpriced(ui, &row.usage);
                            };
                            if response.on_hover_ui(tip).clicked() {
                                pressed = Some(index);
                            }
                        }
                    });
                }
            });
        pressed
    }

    fn row(&self, ui: &mut Ui, row: &Row, font: &FontId) -> Response {
        let language = self.look.language;
        let palette = self.look.palette;
        let lead = row.lead.map(|index| &self.series[index]);
        let name = lead.map_or("—", |lead| lead.label.as_str());
        let change = row.change.map_or_else(
            || "—".into(),
            |change| {
                let sign = if row.rising == Some(true) { "+" } else { "" };
                format!("{sign}{change}%")
            },
        );
        let day = &self.days[row.day];
        let tokens = day.usage.map_or(0, |usage| usage.tokens);
        let label = format!(
            "{} · {name} · {} · {} · {change}",
            history_date(language, day.date),
            language.count(tokens),
            row.cost,
        );
        let response = drawer::click_row(ui, ("ledger-day", day.date), ROW_HEIGHT, &label);
        let rect = response.rect.shrink2(drawer::INSET);
        let text = ui.visuals().text_color();
        let [date, tool, tokens, cost, delta] = ledger_columns(rect);
        cell(ui, date, &row.date, font, text, Align::Min);
        if let Some(lead) = lead {
            swatch(ui, tool, 8.0, lead.color);
            let tool = tool.with_min_x(tool.left() + 14.0);
            cell(ui, tool, name, font, text, Align::Min);
        } else {
            cell(ui, tool, name, font, text, Align::Min);
        }
        cell(ui, tokens, &row.tokens, font, text, Align::Max);
        cell(ui, cost, &row.cost, font, text, Align::Max);
        let color = match row.rising {
            Some(true) if palette.dark => Color32::from_rgb(183, 234, 212),
            Some(true) => Color32::from_rgb(24, 121, 78),
            // The same red in every theme, as in Javis.
            Some(false) => Color32::from_rgb(244, 119, 136),
            None => palette.secondary,
        };
        cell(ui, delta, &change, font, color, Align::Max);
        response.on_hover_ui(|ui| self.bar_tip(ui, day, true))
    }

    /// Returns the day that was pressed and its row.
    fn ledger(&self, ui: &mut Ui, page: &mut usize) -> Option<(usize, egui::Id)> {
        let font = font(ui, 12.0);
        let mut pressed = None;
        let last = (self.rows.len() - 1) / PAGE;
        *page = (*page).min(last);
        let start = *page * PAGE;
        let rows = &self.rows[start..(start + PAGE).min(self.rows.len())];
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical()
            .id_salt(("daily-ledger", *page))
            .max_height(LEDGER_HEIGHT)
            .show_rows(ui, scaled(ui, ROW_HEIGHT), rows.len(), |ui, visible| {
                for row in &rows[visible] {
                    let click = self.row(ui, row, &font);
                    if click.clicked() {
                        pressed = Some((row.day, click.id));
                    }
                }
            });
        if last == 0 {
            return pressed;
        }
        ui.add_space(4.0);
        ui.columns(3, |columns| {
            let button = |ui: &mut Ui, enabled, text| {
                let text = RichText::new(phrase(ui, text)).size(scaled(ui, 11.0));
                ui.add_enabled(enabled, egui::Button::new(text)).clicked()
            };
            let back = button(&mut columns[0], *page > 0, "Previous page");
            columns[1].vertical_centered(|ui| {
                let gaps: [(&str, &dyn std::fmt::Display); 3] = [
                    ("start", &(start + 1)),
                    ("end", &(start + rows.len())),
                    ("total", &self.rows.len()),
                ];
                let range = fill(ui, "{start}–{end} of {total}", &gaps);
                ui.label(RichText::new(range).size(scaled(ui, 11.0)));
            });
            let right = egui::Layout::right_to_left(Align::Min);
            let next = columns[2].with_layout(right, |ui| button(ui, *page < last, "Next page"));
            if back {
                *page -= 1;
            } else if next.inner {
                *page += 1;
            }
        });
        pressed
    }

    fn chart_tokens(&self) -> BTreeMap<NaiveDate, Option<u128>> {
        self.days
            .iter()
            .map(|day| {
                let tokens = day
                    .usage
                    .map(|_| day.series.iter().map(|(_, amount)| amount.tokens).sum());
                (day.date, tokens)
            })
            .collect()
    }

    pub(super) fn ledger_presentation(&self) -> LedgerPresentation {
        let usage = self.rows.iter().filter_map(|row| self.days[row.day].usage);
        LedgerPresentation {
            complete_days: usage.clone().filter(|usage| usage.unpriced == 0).count(),
            usd: usage.map(|usage| usage.usd).sum(),
            rows: self
                .rows
                .iter()
                .filter_map(|row| {
                    let day = &self.days[row.day];
                    let usage = day.usage?;
                    Some((
                        day.date,
                        LedgerDay {
                            tokens: usage.tokens,
                            usd: (usage.unpriced == 0 || usage.usd > 0.0).then_some(usage.usd),
                        },
                    ))
                })
                .collect(),
        }
    }
}

#[cfg(test)]
impl Panel {
    /// The height of each day's bar, and the legend's total.
    pub(super) fn totals(&self) -> (Vec<(NaiveDate, f64)>, f64) {
        let bars = self.days.iter().map(|day| {
            let sum = day
                .series
                .iter()
                .map(|(_, amount)| self.value(amount))
                .sum();
            (day.date, sum)
        });
        (
            bars.collect(),
            self.series.iter().map(|row| row.value).sum(),
        )
    }

    pub(super) fn drawn_from(&self) -> [*const (); 2] {
        let shapes = &self.geometry.as_ref().unwrap().shapes;
        [self.days.as_ptr().cast(), shapes.as_ptr().cast()]
    }

    pub(super) fn candles(&self) -> impl Iterator<Item = &Candle<f64>> {
        self.geometry.as_ref().unwrap().candles.iter().flatten()
    }

    pub(super) fn candle_slots(&self) -> Vec<bool> {
        let candles = &self.geometry.as_ref().unwrap().candles;
        candles.iter().map(Option::is_some).collect()
    }

    /// Bytes held by the days, the ledger and the drawn chart.
    pub(super) fn heap_size(&self) -> usize {
        let days = self.days.iter().map(|day| {
            size_of::<Day>() + day.series.capacity() * size_of::<(usize, TrendAmount)>()
        });
        let rows = self.rows.iter().map(|row| {
            size_of::<Row>() + row.date.capacity() + row.tokens.capacity() + row.cost.capacity()
        });
        let shapes = self.geometry.as_ref().map_or(0, |geometry| {
            geometry.shapes.capacity() * size_of::<Shape>()
        });
        days.sum::<usize>() + rows.sum::<usize>() + shapes
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct LedgerPresentation {
    pub complete_days: usize,
    pub usd: f64,
    pub rows: BTreeMap<NaiveDate, LedgerDay>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct LedgerDay {
    pub tokens: u128,
    pub usd: Option<f64>,
}

fn plot_area(rect: Rect, left: f32) -> Rect {
    Rect::from_min_max(
        rect.min + vec2(left, 10.0),
        (rect.max - vec2(14.0, 24.0)).max(rect.min + vec2(left + 1.0, 11.0)),
    )
}

fn date_label(ui: &Ui, rect: Rect, x: f32, text: &str, alpha: f32) {
    ui.painter().text(
        pos2(x, rect.bottom() - 3.0),
        Align2::CENTER_BOTTOM,
        text,
        font(ui, 10.0),
        ui.visuals().text_color().gamma_multiply(alpha),
    );
}

/// Date, tool, tokens, cost and change. They shrink together in a narrow window.
fn ledger_columns(rect: Rect) -> [Rect; 5] {
    const GAP: f32 = 10.0;
    let rect = rect.shrink2(vec2(8.0, 0.0));
    let room = (rect.width() - GAP * 4.0).max(1.0);
    let wanted: f32 = COLUMNS.iter().sum();
    let scale = (room / wanted).min(1.0);
    let extra = (room - wanted).max(0.0);
    let mut left = rect.left();
    std::array::from_fn(|index| {
        let width = COLUMNS[index] * scale + if index == 1 { extra } else { 0.0 };
        let column = rect.with_min_x(left).with_max_x(left + width);
        left += width + GAP;
        column
    })
}

fn cell(ui: &Ui, rect: Rect, text: &str, font: &FontId, color: Color32, align: Align) {
    let anchor = Align2([align, Align::Center]);
    let at = anchor.pos_in_rect(&rect);
    drawer::text(ui, at, anchor, text, font.clone(), color, rect.width());
}

fn swatch(ui: &Ui, rect: Rect, size: f32, color: Color32) {
    let center = pos2(rect.left() + size / 2.0, rect.center().y);
    let square = Rect::from_center_size(center, egui::Vec2::splat(size));
    ui.painter().rect_filled(square, size * 0.28, color);
}

fn tip_rows(ui: &mut Ui, rows: Vec<(Option<Color32>, &str, String)>) {
    egui::Grid::new("trend-tip").num_columns(2).show(ui, |ui| {
        for (color, name, value) in rows {
            ui.horizontal(|ui| {
                if let Some(color) = color {
                    let (dot, _) = ui.allocate_exact_size(egui::Vec2::splat(8.0), Sense::hover());
                    ui.painter().rect_filled(dot, 3, color);
                }
                ui.label(name);
            });
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(value);
            });
            ui.end_row();
        }
    });
}

fn no_match(ui: &mut Ui, height: f32) {
    let size = vec2(ui.available_width(), height);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::centered_and_justified(egui::Direction::TopDown),
        |ui| {
            let text = RichText::new(phrase(ui, NO_MATCH)).size(scaled(ui, 11.5));
            ui.label(text.color(super::super::muted(ui)))
        },
    );
}

fn ghost_chart(ui: &mut Ui, query: Query, graph: Graph, today: NaiveDate) {
    const RATIOS: [f32; 24] = [
        0.24, 0.36, 0.3, 0.48, 0.42, 0.56, 0.38, 0.62, 0.5, 0.44, 0.68, 0.54, 0.4, 0.58, 0.46,
        0.34, 0.52, 0.64, 0.48, 0.38, 0.56, 0.44, 0.52, 0.36,
    ];
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), CHART_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let plot = plot_area(rect, 18.0);
    let span = match query.extended {
        Some(ExtendedRange::All) => 30,
        Some(range) => range.days(),
        None if query.period == Period::Last7 => 7,
        None => 30,
    };
    let count = if span <= 7 { 7 } else { RATIOS.len() };
    let step = (span - 1) as f32 / (count - 1) as f32;
    let pitch = plot.width() / count as f32;
    let ink = ui.visuals().text_color();
    let y = |ratio: f32| plot.bottom() - plot.height() * ratio;
    let painter = ui.painter();
    for level in 1..=4 {
        let line = (1.0, ink.gamma_multiply(0.07));
        painter.hline(plot.x_range(), y(level as f32 / 4.0), line);
    }
    let line = (1.0, ink.gamma_multiply(0.18));
    painter.hline(plot.x_range(), plot.bottom(), line);
    for (index, high) in RATIOS.into_iter().take(count).enumerate() {
        let x = plot.left() + pitch * (index as f32 + 0.5);
        if index % count.div_ceil(9) == 0 {
            let back = ((count - 1 - index) as f32 * step).round() as u64;
            let date = today.checked_sub_days(Days::new(back)).unwrap_or(today);
            let text = desktop_locale::language(ui).short_date(date);
            date_label(ui, rect, x, &text, 0.23);
        }
        let (body, radius, alpha) = if graph == Graph::Candles {
            let low = (high - 0.24).max(0.08);
            let top = (high - 0.05).max(low + 0.06);
            let bottom = (low + 0.06).min(top - 0.04);
            let wick = Stroke::new(1.5, ink.gamma_multiply(0.14));
            painter.vline(x, y(high)..=y(low), wick);
            let half = (pitch * 0.22).max(3.0);
            let body = Rect::from_min_max(
                pos2(x - half, y(top)),
                pos2(x + half, y(bottom).max(y(top) + 6.0)),
            );
            (body, 2, 0.06)
        } else {
            let half = (pitch * 0.29).max(3.0);
            let top = y(high).min(plot.bottom() - 6.0);
            let body = Rect::from_min_max(pos2(x - half, top), pos2(x + half, plot.bottom()));
            (body, 3, 0.045)
        };
        painter.rect_filled(body, radius, ink.gamma_multiply(alpha));
    }
}

fn ledger_head(ui: &mut Ui, by_model: bool) {
    let font = heavy_font(ui, 10.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let color = super::super::muted(ui);
    let names = [
        phrase(ui, "Date"),
        phrase(ui, if by_model { "Top model" } else { "Top tool" }),
        desktop_locale::text(ui, Text::DashboardActivityTokens),
        desktop_locale::text(ui, Text::DashboardActivityCost),
        phrase(ui, "Delta"),
    ];
    for (index, (column, name)) in ledger_columns(rect).into_iter().zip(names).enumerate() {
        let align = if index < 2 { Align::Min } else { Align::Max };
        let anchor = Align2([align, Align::Center]);
        let (at, name) = (anchor.pos_in_rect(&column), name.to_uppercase());
        let font = (font.clone(), 0.06 * font.size);
        drawer::spaced(ui, at, anchor, &name, font, color, column.width());
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        (1.0, ui.visuals().text_color().gamma_multiply(0.08)),
    );
}

fn ghost_ledger(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.y = 2.0;
    let ink = ui.visuals().text_color();
    for index in 0..5 {
        let size = vec2(ui.available_width(), scaled(ui, ROW_HEIGHT));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        // The rows fade out towards the last one.
        let fill = ink.gamma_multiply(0.09 * [1.0, 1.0, 0.85, 0.62, 0.4][index]);
        let [date, tool, tokens, cost, delta] = ledger_columns(rect);
        swatch(ui, tool, 8.0, fill);
        let name = if index % 2 == 0 { 92.0 } else { 68.0 };
        let bars = [
            (date, Align::Min, vec2(48.0, 6.0)),
            (
                tool.with_min_x(tool.left() + 14.0),
                Align::Min,
                vec2(name, 7.0),
            ),
            (tokens, Align::Max, vec2(34.0, 7.0)),
            (cost, Align::Max, vec2(34.0, 7.0)),
            (delta, Align::Max, vec2(24.0, 6.0)),
        ];
        for (column, align, size) in bars {
            let size = size.min(vec2(column.width(), size.y));
            let bar = Align2([align, Align::Center]).align_size_within_rect(size, column);
            ui.painter().rect_filled(bar, 4, fill);
        }
    }
}

impl View {
    pub(super) fn draw_window(&mut self, ui: &mut Ui, input: Option<Input<'_>>, benchmark: bool) {
        egui::ScrollArea::vertical()
            .id_salt("dashboard-trends")
            .auto_shrink([false, false])
            .show(ui, |ui| self.draw_cards(ui, input, benchmark));
        let Some((day, panel)) = self.day.as_ref().zip(self.panel.as_ref()) else {
            self.drawer.rest(ui);
            return;
        };
        let title = history_date(desktop_locale::language(ui), day.date);
        let head = Head {
            mark: None,
            title: &title,
            subtitle: &day.date.to_string(),
            tall: true,
            form: false,
            sheet: false,
            below: false,
        };
        let days = std::slice::from_ref(day);
        let shown = self.drawer.show(ui, head, |ui| {
            dashboard_day::contents(ui, days, panel.currency);
        });
        if shown.closed {
            self.day = None;
        }
    }

    fn draw_cards(&mut self, ui: &mut Ui, input: Option<Input<'_>>, benchmark: bool) {
        let mut panel = self.panel.take();
        let no_aliases = Aliases::default();
        let input = data_card(ui, |ui| {
            let options = panel.as_ref().map_or(&[][..], |panel| &panel.options);
            let aliases = input.map_or(&no_aliases, Input::aliases);
            self.separate_toolbar(ui, aliases, benchmark, options);
            ui.add_space(8.0);
            let query = self.query();
            let input = input.filter(|input| match input {
                Input::Local(frame) => frame.query == query,
                Input::Devices(_) => true,
            });
            let graph = self.controls.graph;
            let Some(ready) = input else {
                ui.label(phrase(ui, "Reading daily usage…"));
                ghost_chart(ui, query, graph, Local::now().date_naive());
                return None;
            };
            let panel = self.prepare(ui, &mut panel, ready);
            for note in panel.notes.into_iter().flatten() {
                ui.label(phrase(ui, note));
            }
            if panel.no_match {
                no_match(ui, CHART_HEIGHT);
            } else if !panel.chart_ready {
                ghost_chart(ui, query, graph, ready.today());
            } else {
                let solo = self
                    .solo
                    .as_ref()
                    .and_then(|solo| panel.series.iter().position(|row| row.name == *solo));
                panel.chart(ui, graph, solo);
                if graph == Graph::Bars
                    && let Some(index) = panel.legend(ui, solo)
                {
                    self.solo = (solo != Some(index)).then(|| panel.series[index].name.clone());
                    ui.ctx().request_repaint();
                }
                if graph == Graph::Candles {
                    // Where the legend of the bars begins.
                    ui.add_space(12.0);
                }
            }
            input
        });
        ui.add_space(14.0 - ui.spacing().item_spacing.y);
        let shown = panel.as_ref().filter(|_| input.is_some());
        data_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(bold(ui, phrase(ui, "Daily Breakdown")).size(scaled(ui, 12.0)));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if let Some(panel) = shown {
                        if !panel.rows.is_empty() {
                            let days = RichText::new(format!("{}d", panel.rows.len()));
                            ui.label(days.size(scaled(ui, 11.0)).color(super::super::muted(ui)));
                        } else if panel.confirmed_empty {
                            ui.label(desktop_locale::text(ui, Text::DashboardNoUsage));
                        }
                    }
                });
            });
            if shown.is_some_and(|panel| panel.no_match) {
                no_match(ui, 60.0);
                return;
            }
            ui.add_space(16.0);
            ledger_head(ui, self.breakdown == TrendBreakdown::Model);
            match shown.filter(|panel| !panel.rows.is_empty()) {
                Some(panel) => {
                    let page = self.page;
                    if let Some((day, row)) = panel.ledger(ui, &mut self.page) {
                        self.day = panel.day(day);
                        self.drawer.open(row);
                    }
                    if page != self.page {
                        ui.ctx().request_repaint();
                    }
                }
                None => ghost_ledger(ui),
            }
        });
        if benchmark && let Some((input, panel)) = input.zip(panel.as_ref()) {
            self.report(input, panel);
        }
        self.panel = panel;
    }

    /// Rebuilds the panel only when what it shows has changed.
    fn prepare<'p>(
        &mut self,
        ui: &Ui,
        panel: &'p mut Option<Panel>,
        input: Input<'_>,
    ) -> &'p mut Panel {
        let query = self.query();
        let picks = match query.breakdown {
            TrendBreakdown::Tool => &self.controls.tools,
            TrendBreakdown::Model => &self.controls.models,
        };
        let look = Look::read(ui);
        if let Some(old) = panel {
            let series = old.query.breakdown == query.breakdown && old.picks == *picks;
            if !series {
                self.solo = None;
            }
            if !series || (old.query.period, old.query.extended) != (query.period, query.extended) {
                self.page = 0;
            }
            if !series || old.query != query || old.look != look || !input.matches(&old.origin) {
                *panel = None;
            }
        }
        panel.get_or_insert_with(|| {
            let panel = Panel::new(ui, input, query, picks, look);
            // The open drawer follows new usage of its day.
            self.day = self.day.take().and_then(|open| {
                let day = panel.days.iter().position(|day| day.date == open.date)?;
                panel.day(day)
            });
            panel
        })
    }

    fn report(&mut self, input: Input<'_>, panel: &Panel) {
        let query = panel.query;
        let candles = self.controls.graph == Graph::Candles;
        let by_model = query.breakdown == TrendBreakdown::Model;
        let ledger = panel.ledger_presentation();
        match input {
            Input::Local(frame) => {
                if panel.notes.iter().any(Option::is_some) {
                    return;
                }
                let mut tokens = BTreeMap::<String, u128>::new();
                for (index, amount) in panel.days.iter().flat_map(|day| &day.series) {
                    if amount.tokens > 0 {
                        *tokens.entry(panel.series[*index].name.clone()).or_default() +=
                            amount.tokens;
                    }
                }
                let presentation = Presentation {
                    query: TrendRangeEvidence {
                        period: query.period,
                        extended_days: query.extended.map(ExtendedRange::days),
                        by_model,
                        candles,
                        pricing: query.pricing,
                    },
                    tools: Tool::ALL
                        .into_iter()
                        .filter(|tool| self.controls.tools.contains(tool.id()))
                        .collect(),
                    models: self.controls.models.clone(),
                    days: frame.days.len(),
                    tokens,
                    ledger,
                };
                if self.reported_presentation.as_ref() != Some(&presentation) {
                    self.reported_presentation = Some(presentation.clone());
                    emit_benchmark(BenchmarkEvent::SeparateTrends { presentation });
                }
            }
            Input::Devices(frame) => self.report_scoped_evidence(scoped::Evidence {
                scope: frame.scope,
                by_model,
                pricing: query.pricing,
                candles,
                partial: panel.notes[0].is_some(),
                chart_tokens: panel.chart_tokens(),
                ledger,
            }),
        }
    }
}
