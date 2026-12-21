use super::appearance::Palette;
use super::currency;
use super::dashboard_trends::{Controls, Graph, candles, legend_rows};
use super::{Aliases, ChartDay, ModelChart, TrendBreakdown, data_card, history_date, model_label};
use crate::desktop_locale::{self, Language};
use crate::desktop_ui::compact_tokens;
use crate::hub::history::dashboard::trends::TrendAmount;
use crate::usage::{ModelReport, ModelUsage, OTHER_MODELS, Tool};
use chrono::NaiveDate;
use eframe::egui::{self, Color32, RichText, Ui};
use std::collections::BTreeMap;

#[derive(Default)]
struct Usage {
    usd: f64,
    tokens: u128,
    unpriced: u128,
}

impl From<TrendAmount> for Usage {
    fn from(value: TrendAmount) -> Self {
        Self {
            usd: value.usd,
            tokens: value.tokens,
            unpriced: value.unpriced,
        }
    }
}

impl Usage {
    fn add(&mut self, row: &ModelUsage) {
        self.usd += row.cost_usd;
        self.tokens += u128::from(row.tokens.total());
        self.unpriced += u128::from(row.unpriced_tokens);
    }

    fn cost(&self) -> Option<f64> {
        (self.tokens == 0 || self.tokens > self.unpriced).then_some(self.usd)
    }

    fn complete_cost(&self) -> Option<f64> {
        (self.unpriced == 0).then_some(self.usd)
    }
}

struct Day<'a> {
    date: NaiveDate,
    usage: Option<Usage>,
    by_series: BTreeMap<&'a str, Usage>,
    activity: bool,
}

impl Day<'_> {
    fn complete_cost(&self) -> Option<f64> {
        self.usage.as_ref().and_then(Usage::complete_cost)
    }
}

fn group_overflow(series: &mut BTreeMap<&str, Usage>, named: &[(&str, Color32)]) {
    let mut other = series.remove(OTHER_MODELS).unwrap_or_default();
    series.retain(|name, row| {
        if named.iter().any(|(known, _)| known == name) {
            true
        } else {
            other.usd += row.usd;
            other.tokens += row.tokens;
            other.unpriced += row.unpriced;
            false
        }
    });
    if other.tokens > 0 || other.usd > 0.0 {
        series.insert(OTHER_MODELS, other);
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
    pub tokens: Option<u128>,
    pub usd: Option<f64>,
}

pub(super) fn draw(
    ui: &mut Ui,
    days: &[ChartDay],
    reports: &BTreeMap<NaiveDate, ModelReport>,
    models: Option<&ModelChart<'_>>,
    controls: &Controls,
    breakdown: TrendBreakdown,
    display: (&Aliases, currency::Display, bool),
) -> Option<LedgerPresentation> {
    let by_model = breakdown == TrendBreakdown::Model;
    let prices = priced_days(days, Some(reports), models, controls, by_model);
    price_panel(
        ui,
        &prices,
        models,
        controls.graph,
        by_model,
        (display.0, display.1),
    );
    ui.add_space(8.0);
    render_ledger(ui, days, &prices, models, controls, by_model, display)
}

fn price_panel(
    ui: &mut Ui,
    prices: &[Day<'_>],
    models: Option<&ModelChart<'_>>,
    graph: Graph,
    by_model: bool,
    display: (&Aliases, currency::Display),
) {
    let (aliases, currency) = display;
    data_card(ui, |ui| {
        let palette = Palette::workspace(ui);
        let mut series = BTreeMap::<&str, (Color32, f64)>::new();
        if graph == Graph::Bars {
            for day in prices {
                if day.complete_cost().is_some() {
                    for (&name, row) in &day.by_series {
                        let (_, total) = series.entry(name).or_insert_with(|| {
                            (
                                series_color(palette, name, models.filter(|_| by_model)),
                                0.0,
                            )
                        });
                        *total += row.usd;
                    }
                }
            }
        }
        price_chart(ui, prices, graph, currency, &series);
        let total: f64 = series.values().map(|(_, usd)| usd).sum();
        let language = desktop_locale::language(ui);
        let mut entries: Vec<_> = series
            .into_iter()
            .filter(|(_, (_, usd))| *usd > 0.0)
            .map(|(name, (color, usd))| {
                let label = if by_model {
                    model_label(aliases, name)
                } else {
                    name
                };
                (
                    label,
                    color,
                    currency.localized_cost(language, usd, 1, 0),
                    usd / total,
                )
            })
            .collect();
        entries.sort_by(|left, right| right.3.total_cmp(&left.3));
        legend_rows(ui, &entries);
    });
    if prices
        .iter()
        .any(|day| day.activity && day.complete_cost().is_some())
        && prices
            .iter()
            .any(|day| day.activity && day.complete_cost().is_none())
    {
        ui.small("The chart leaves gaps for missing or partially priced days.");
    }
}

pub(super) fn draw_ledger(
    ui: &mut Ui,
    days: &[ChartDay],
    reports: Option<&BTreeMap<NaiveDate, ModelReport>>,
    models: Option<&ModelChart<'_>>,
    controls: &Controls,
    breakdown: TrendBreakdown,
    display: (&Aliases, currency::Display, bool),
) -> Option<LedgerPresentation> {
    let by_model = breakdown == TrendBreakdown::Model;
    let prices = priced_days(days, reports, models, controls, by_model);
    render_ledger(ui, days, &prices, models, controls, by_model, display)
}

pub(super) fn draw_scoped(
    ui: &mut Ui,
    points: &[super::dashboard_trends::scoped::Point<'_>],
    chart: &ModelChart<'_>,
    controls: &Controls,
    by_model: bool,
    display: (&Aliases, currency::Display, bool, bool),
) -> Option<LedgerPresentation> {
    let (aliases, currency, filtered, benchmark) = display;
    let prices: Vec<_> = points
        .iter()
        .map(|point| {
            let mut by_series: BTreeMap<_, _> = point
                .series
                .iter()
                .map(|(&key, &amount)| (key, amount.into()))
                .collect();
            if by_model {
                group_overflow(&mut by_series, &chart.legend);
            }
            Day {
                date: point.date,
                usage: point.amount.map(Usage::from),
                by_series,
                activity: point.recorded,
            }
        })
        .collect();
    if controls.pricing {
        price_panel(
            ui,
            &prices,
            Some(chart),
            controls.graph,
            by_model,
            (aliases, currency),
        );
        ui.add_space(8.0);
    }
    let accounting: Vec<_> = points
        .iter()
        .map(|point| {
            let amount = point.amount?;
            let lead = point
                .series
                .iter()
                .filter(|(_, row)| row.tokens > 0)
                .max_by_key(|(_, row)| row.tokens)
                .map(|(&name, _)| {
                    if by_model {
                        model_label(aliases, name)
                    } else {
                        name
                    }
                });
            Some((amount.tokens, lead))
        })
        .collect();
    draw_accounting(
        ui,
        &prices,
        &accounting,
        by_model,
        filtered,
        (currency, benchmark),
    )
}

fn priced_days<'a>(
    days: &[ChartDay],
    reports: Option<&'a BTreeMap<NaiveDate, ModelReport>>,
    models: Option<&'a ModelChart<'a>>,
    controls: &Controls,
    by_model: bool,
) -> Vec<Day<'a>> {
    days.iter()
        .enumerate()
        .map(|(i, day)| {
            let model_tokens = models.map(|chart| {
                (!chart.incomplete_on_day(i)).then(|| {
                    chart
                        .models(i)
                        .filter(|(model, _)| {
                            controls.models.is_empty() || controls.models.contains(*model)
                        })
                        .map(|(_, tokens)| tokens)
                        .sum()
                })
            });
            let mut priced = price_day(
                day,
                reports.and_then(|reports| reports.get(&day.date)),
                model_tokens.flatten(),
                by_model,
                controls,
            );
            if by_model && let Some(chart) = models {
                group_overflow(&mut priced.by_series, &chart.legend);
            }
            priced
        })
        .collect()
}

fn render_ledger(
    ui: &mut Ui,
    days: &[ChartDay],
    prices: &[Day<'_>],
    models: Option<&ModelChart<'_>>,
    controls: &Controls,
    by_model: bool,
    display: (&Aliases, currency::Display, bool),
) -> Option<LedgerPresentation> {
    let (aliases, currency, record_chart) = display;
    let accounting: Vec<_> = days
        .iter()
        .enumerate()
        .map(|(index, day)| {
            if by_model {
                let chart = models?;
                if chart.incomplete_on_day(index) {
                    return None;
                }
                day.tokens?;
                let tokens = chart.models(index).map(|(_, count)| count).sum();
                let lead = chart
                    .models(index)
                    .max_by_key(|(_, count)| *count)
                    .map(|(model, _)| model_label(aliases, model));
                Some((tokens, lead))
            } else {
                let counts = day.tokens?;
                let selected = Tool::ALL.into_iter().zip(counts).filter(|(tool, _)| {
                    controls.tools.is_empty() || controls.tools.contains(tool.id())
                });
                let tokens = selected.clone().map(|(_, count)| u128::from(count)).sum();
                let lead = selected
                    .filter(|(_, count)| *count > 0)
                    .max_by_key(|(_, count)| *count)
                    .map(|(tool, _)| tool.name());
                Some((tokens, lead))
            }
        })
        .collect();
    let filtered = if by_model {
        !controls.models.is_empty()
    } else {
        !controls.tools.is_empty()
    };
    draw_accounting(
        ui,
        prices,
        &accounting,
        by_model,
        filtered,
        (currency, record_chart),
    )
}

fn draw_accounting(
    ui: &mut Ui,
    prices: &[Day<'_>],
    accounting: &[Option<(u128, Option<&str>)>],
    by_model: bool,
    filtered: bool,
    display: (currency::Display, bool),
) -> Option<LedgerPresentation> {
    let (currency, record_chart) = display;
    let empty_selection = filtered
        && !prices.iter().zip(accounting).any(|(day, row)| {
            day.activity
                && (row.is_some_and(|(tokens, _)| tokens > 0)
                    || day
                        .usage
                        .as_ref()
                        .and_then(Usage::cost)
                        .is_some_and(|usd| usd > 0.0))
        });
    let recorded: Vec<_> = (0..prices.len())
        .rev()
        .filter(|&index| !empty_selection && prices[index].activity)
        .collect();
    data_card(ui, |ui| {
        ledger(ui, prices, accounting, &recorded, by_model, currency)
    });
    record_chart.then(|| {
        let mut result = LedgerPresentation {
            complete_days: 0,
            usd: 0.0,
            rows: BTreeMap::new(),
        };
        for &index in &recorded {
            let day = &prices[index];
            let accounting = accounting[index];
            if let Some(usd) = day.complete_cost() {
                result.complete_days += 1;
                result.usd += usd;
            }
            result.rows.insert(
                day.date,
                LedgerDay {
                    tokens: accounting.map(|(count, _)| count),
                    usd: day.usage.as_ref().and_then(Usage::cost),
                },
            );
        }
        result
    })
}

fn price_day<'a>(
    day: &ChartDay,
    report: Option<&'a ModelReport>,
    selected_model_total: Option<u128>,
    by_model: bool,
    controls: &Controls,
) -> Day<'a> {
    let mut priced = Day {
        date: day.date,
        usage: None,
        by_series: BTreeMap::new(),
        activity: day.total().is_some_and(|total| total != 0),
    };
    let Some((counts, report)) = day.tokens.zip(report) else {
        return priced;
    };
    if report.day != day.date || report.tool_totals() != counts.map(u128::from) {
        return priced;
    }
    let mut usage = Usage::default();
    if by_model {
        for (name, row) in report.models.values().flat_map(|rows| rows.iter()) {
            if controls.models.is_empty() || controls.models.contains(name.as_str()) {
                usage.add(row);
                priced.by_series.entry(name).or_default().add(row);
            }
        }
        if selected_model_total != Some(usage.tokens) {
            priced.by_series.clear();
            return priced;
        }
    } else {
        for (&tool, row) in &report.tools {
            if controls.tools.is_empty() || controls.tools.contains(tool.id()) {
                usage.add(row);
                priced.by_series.entry(tool.name()).or_default().add(row);
            }
        }
    }
    priced.usage = Some(usage);
    priced
}

fn currency_label(language: Language, currency: currency::Display, total: &Usage) -> String {
    let mut text = if total.cost().is_some() {
        currency.localized_cost(language, total.usd, total.tokens, total.unpriced)
    } else {
        "—".into()
    };
    if total.unpriced > 0 && total.unpriced < total.tokens {
        text.push_str(" partial");
    }
    text
}

fn series_color(palette: Palette, name: &str, models: Option<&ModelChart<'_>>) -> Color32 {
    if let Some(chart) = models {
        return chart
            .legend
            .iter()
            .find_map(|(model, color)| (*model == name).then_some(*color))
            .unwrap_or(palette.secondary);
    }
    Tool::ALL
        .into_iter()
        .find(|tool| tool.name() == name)
        .map_or(palette.secondary, |tool| palette.tool_color(tool))
}

fn price_chart(
    ui: &mut Ui,
    days: &[Day<'_>],
    graph: Graph,
    currency: currency::Display,
    series: &BTreeMap<&str, (Color32, f64)>,
) {
    let values: Vec<_> = days.iter().map(Day::complete_cost).collect();
    if days.iter().any(|day| day.activity)
        && !days
            .iter()
            .zip(&values)
            .any(|(day, value)| day.activity && value.is_some())
    {
        ui.small("Costs are unavailable for the recorded days in this range.");
        return;
    }
    let Some(peak) = values.iter().flatten().copied().reduce(f64::max) else {
        ui.small("No verified cost readings for this range.");
        return;
    };
    let (outer, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 286.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(outer) {
        return;
    }
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    let axis_font = egui::FontId::proportional(9.0);
    let mut labels = Vec::new();
    let levels = if peak > 0.0 { 4 } else { 0 };
    for level in 0..=levels {
        let usd = peak * f64::from(level) / 4.0;
        let text = currency.localized_cost(language, usd, 1, 0);
        labels.push((
            usd,
            ui.painter()
                .layout_no_wrap(text, axis_font.clone(), palette.secondary),
        ));
    }
    let left = labels
        .iter()
        .map(|(_, text)| text.size().x)
        .fold(48.0_f32, f32::max)
        + 10.0;
    let plot = egui::Rect::from_min_max(
        outer.left_top() + egui::vec2(left, 8.0),
        outer.right_bottom() - egui::vec2(13.0, 18.0),
    );
    let y = |usd: f64| plot.bottom() - plot.height() * (usd / peak.max(f64::MIN_POSITIVE)) as f32;
    let paint = ui.painter();
    let ink = palette.secondary.gamma_multiply(0.22);
    for (usd, label) in labels {
        let height = y(usd);
        paint.hline(plot.x_range(), height, (1.0, ink));
        paint.galley(
            egui::pos2(
                plot.left() - 6.0 - label.size().x,
                height - label.size().y / 2.0,
            ),
            label,
            palette.secondary,
        );
    }
    let pitch = plot.width() / days.len().max(1) as f32;
    match graph {
        Graph::Bars => {
            for (i, day) in days.iter().enumerate() {
                let Some(total) = day
                    .usage
                    .as_ref()
                    .filter(|row| row.complete_cost().is_some())
                else {
                    continue;
                };
                let x = plot.left() + pitch * (0.5 + i as f32);
                let half = (pitch * 0.36).min(15.0);
                let mut running = 0.0;
                for (name, row) in &day.by_series {
                    if row.usd == 0.0 {
                        continue;
                    }
                    let end = (running + row.usd).min(peak);
                    paint.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x - half, y(end)),
                            egui::pos2(x + half, y(running)),
                        ),
                        1.0,
                        series
                            .get(name)
                            .map_or(palette.secondary, |(color, _)| *color),
                    );
                    running = end;
                }
                if total.usd == 0.0 {
                    paint.circle_filled(egui::pos2(x, plot.bottom()), 1.5, palette.accent);
                }
                let hit = egui::Rect::from_min_max(
                    egui::pos2(x - half, plot.top()),
                    egui::pos2(x + half, plot.bottom()),
                );
                ui.interact(
                    hit,
                    ui.scope_id().with(("cost-bar", day.date)),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!(
                    "{} · {}",
                    history_date(language, day.date),
                    currency_label(language, currency, total)
                ));
            }
        }
        Graph::Candles => {
            let slots = (plot.width() / 24.0).round().max(8.0);
            let step = if days.len() <= 10 {
                2
            } else {
                (days.len() as f32 / slots).round().max(3.0) as usize
            };
            for candle in candles(&values, step) {
                let x = plot.left() + pitch * (candle.start + candle.end + 1) as f32 * 0.5;
                let color = if candle.close >= candle.open {
                    Color32::from_rgb(69, 167, 136)
                } else {
                    Color32::from_rgb(235, 100, 127)
                };
                paint.vline(x, y(candle.high)..=y(candle.low), (1.0, color));
                let top = y(candle.open.max(candle.close));
                let bottom = y(candle.open.min(candle.close));
                let half = pitch * step as f32 * 0.3;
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
                let hit = egui::Rect::from_min_max(
                    egui::pos2(x - half, plot.top()),
                    egui::pos2(x + half, plot.bottom()),
                );
                let money = |amount| currency.localized_cost(language, amount, 1, 0);
                ui.interact(
                    hit,
                    ui.scope_id().with(("cost-candle", first)),
                    egui::Sense::hover(),
                )
                .on_hover_text(format!(
                    "{} – {}\nOpen {} · High {} · Low {} · Close {}",
                    history_date(language, first),
                    history_date(language, last),
                    money(candle.open),
                    money(candle.high),
                    money(candle.low),
                    money(candle.close)
                ));
            }
        }
    }
    let step = days.len().div_ceil(7).max(1);
    for (i, day) in days.iter().enumerate().step_by(step) {
        paint.text(
            egui::pos2(plot.left() + pitch * (i as f32 + 0.5), plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            language.short_date(day.date),
            axis_font.clone(),
            palette.secondary,
        );
    }
}

fn ledger(
    ui: &mut Ui,
    days: &[Day<'_>],
    accounting: &[Option<(u128, Option<&str>)>],
    recorded: &[usize],
    by_model: bool,
    currency: currency::Display,
) {
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    ui.heading("Daily breakdown");
    let headings = [
        "Date",
        if by_model { "Top model" } else { "Top tool" },
        "Tokens",
        "Cost",
        "Change",
    ];
    ui.columns(5, |columns| {
        for (column, label) in columns.iter_mut().zip(headings) {
            column.strong(label);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("cost-ledger")
        .max_height(220.0)
        .show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body),
            recorded.len(),
            |ui, rows| {
                for &i in &recorded[rows] {
                    let day = &days[i];
                    let lead = accounting[i].and_then(|(_, lead)| lead).unwrap_or("—");
                    let delta = i.checked_sub(1).and_then(|previous| {
                        let (old, _) = accounting[previous]?;
                        let (current, _) = accounting[i]?;
                        (old > 0).then(|| {
                            format!("{:+.0}%", (current as f64 / old as f64 - 1.0) * 100.0)
                        })
                    });
                    ui.columns(5, |columns| {
                        columns[0]
                            .add(egui::Label::new(history_date(language, day.date)).truncate());
                        columns[1]
                            .add(egui::Label::new(lead).truncate())
                            .on_hover_text(lead);
                        if let Some((tokens, _)) = accounting[i] {
                            columns[2].label(compact_tokens(tokens));
                        } else {
                            columns[2].small(RichText::new("—").color(palette.secondary));
                        }
                        if let Some(total) = &day.usage {
                            let value = currency_label(language, currency, total);
                            let note = format!(
                                "{value} · {} unpriced tokens",
                                language.count(total.unpriced)
                            );
                            columns[3]
                                .add(egui::Label::new(value).truncate())
                                .on_hover_text(note);
                        } else {
                            columns[3].small(RichText::new("—").color(palette.secondary));
                        }
                        columns[4].label(delta.as_deref().unwrap_or("—"));
                    });
                }
            },
        );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Tokens, core_counts};

    #[test]
    fn overflow_prices_include_the_existing_other_models_row() {
        let row = |usd, tokens| Usage {
            usd,
            tokens,
            unpriced: 0,
        };
        let mut series = BTreeMap::from([
            ("named", row(0.25, 50)),
            ("overflow", row(0.125, 25)),
            (OTHER_MODELS, row(0.5, 100)),
        ]);
        group_overflow(
            &mut series,
            &[("named", Color32::WHITE), (OTHER_MODELS, Color32::GRAY)],
        );
        assert_eq!(series.len(), 2);
        assert_eq!(series["named"].usd, 0.25);
        assert_eq!(series[OTHER_MODELS].usd, 0.625);
        assert_eq!(series[OTHER_MODELS].tokens, 125);
    }

    fn fixture(usd: f64, unpriced_tokens: u64) -> (ChartDay, ModelReport) {
        let date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let usage = ModelUsage {
            tokens: Tokens {
                input: 100,
                ..Tokens::default()
            },
            cost_usd: usd,
            unpriced_tokens,
        };
        (
            ChartDay {
                date,
                tokens: Some(core_counts(100, 0)),
            },
            ModelReport {
                day: date,
                tools: [(Tool::Codex, usage)].into(),
                models: [(Tool::Codex, [("gpt-5.4".into(), usage)].into())].into(),
            },
        )
    }

    #[test]
    fn partial_cost_preserves_unpriced_tokens_and_unknown_is_not_zero() {
        let (day, report) = fixture(0.004, 60);
        let controls = Controls::default();
        let result = price_day(&day, Some(&report), None, false, &controls)
            .usage
            .unwrap();
        assert_eq!(result.cost(), Some(0.004));
        assert_eq!(result.unpriced, 60);

        let (day, report) = fixture(0.0, 100);
        let result = price_day(&day, Some(&report), None, false, &controls)
            .usage
            .unwrap();
        assert_eq!(result.cost(), None);

        let (_, report) = fixture(0.0, 0);
        let result = price_day(&day, Some(&report), None, false, &controls)
            .usage
            .unwrap();
        assert_eq!(result.cost(), Some(0.0));
    }

    #[test]
    fn a_model_filter_combines_the_same_model_from_two_tools() {
        let (mut day, mut report) = fixture(0.004, 0);
        day.tokens = Some(core_counts(100, 25));
        let second = ModelUsage {
            tokens: Tokens {
                input: 25,
                ..Tokens::default()
            },
            cost_usd: 0.002,
            unpriced_tokens: 0,
        };
        report.tools.insert(Tool::Claude, second);
        report
            .models
            .insert(Tool::Claude, [("gpt-5.4".into(), second)].into());
        let mut controls = Controls::default();
        controls.models.insert("gpt-5.4".into());
        controls.tools.insert(Tool::Claude.id().to_owned());
        assert_eq!(
            price_day(&day, Some(&report), Some(125), true, &controls)
                .usage
                .unwrap()
                .cost(),
            Some(0.006)
        );
        assert_eq!(
            price_day(&day, Some(&report), None, false, &controls)
                .usage
                .unwrap()
                .cost(),
            Some(0.002)
        );
        assert!(
            price_day(&day, Some(&report), None, true, &controls)
                .usage
                .is_none()
        );
    }

    #[test]
    fn mismatched_archived_totals_and_filtered_model_totals_hide_cost() {
        let (mut day, report) = fixture(0.004, 0);
        let controls = Controls::default();
        assert!(
            price_day(&day, Some(&report), Some(99), true, &controls)
                .usage
                .is_none()
        );
        assert_eq!(
            price_day(&day, Some(&report), Some(100), true, &controls)
                .usage
                .unwrap()
                .cost(),
            Some(0.004)
        );
        day.tokens = Some(core_counts(101, 0));
        assert!(
            price_day(&day, Some(&report), None, false, &controls)
                .usage
                .is_none()
        );
    }
}
