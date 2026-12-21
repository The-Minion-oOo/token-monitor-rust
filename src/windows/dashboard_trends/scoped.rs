use super::*;
use crate::history::{DailyTotal, History};
use crate::hub::history::dashboard::trends::TrendDays;
use crate::hub::history::dashboard::trends::{TrendAmount, TrendDay, TrendSeries};
use crate::usage::ModelUsage;
use crate::windows::dashboard_window::{DeviceMode, RetainedTrends};
use chrono::{Datelike, Days};
use serde::Serialize;

pub(in crate::windows) struct Frame {
    pub scope: DeviceMode,
    pub today: NaiveDate,
    pub report: Option<RetainedTrends>,
    pub aliases: Aliases,
    pub currency: currency::Display,
}

#[derive(Default)]
pub(in crate::windows) struct LocalDays {
    days: Option<Arc<[DailyTotal]>>,
    models: Option<Arc<ModelTrends>>,
    report: Option<Arc<TrendDays>>,
}

impl LocalDays {
    pub(in crate::windows) fn report(
        &mut self,
        history: Option<&History>,
        models: Option<&Arc<ModelTrends>>,
    ) -> Option<Arc<TrendDays>> {
        let history = history?;
        let changed_models = match (&self.models, models) {
            (Some(old), Some(current)) => !Arc::ptr_eq(old, current),
            (None, None) => false,
            _ => true,
        };
        if changed_models
            || self
                .days
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &history.days))
        {
            self.report = Some(Arc::new(
                history
                    .days
                    .iter()
                    .map(|day| (day.day, local_day(day, models.map(Arc::as_ref))))
                    .collect(),
            ));
            self.days = Some(Arc::clone(&history.days));
            self.models = models.cloned();
        }
        self.report.clone()
    }
}

fn amount(tokens: u64, price: Option<&ModelUsage>) -> TrendAmount {
    let (usd, unpriced) = price.map_or((0.0, tokens), |price| {
        (price.cost_usd, price.unpriced_tokens)
    });
    TrendAmount {
        tokens: tokens.into(),
        usd,
        unpriced: unpriced.into(),
    }
}

fn local_day(day: &DailyTotal, models: Option<&ModelTrends>) -> TrendDay {
    let model_counts = models.and_then(|report| report.days.get(&day.day));
    let prices = models
        .and_then(|report| report.pricing.as_ref())
        .and_then(|reports| reports.get(&day.day))
        .filter(|report| report.tool_totals() == day.tokens.map(u128::from));
    let mut total = TrendDay::default();
    for (tool, tokens) in Tool::ALL.into_iter().zip(day.tokens) {
        if tokens == 0 {
            continue;
        }
        let tool_amount = amount(tokens, prices.and_then(|report| report.tools.get(&tool)));
        total.total.add(tool_amount);
        total.tools.insert(tool.id().to_owned(), tool_amount);
        let (matching, _) = super::super::model_chart::reconcile_tool_models(
            model_counts.and_then(|counts| counts.get(&tool)),
            tokens.into(),
        );
        for (name, &tokens) in matching.into_iter().flatten() {
            let price = prices
                .and_then(|report| report.models.get(&tool))
                .and_then(|prices| prices.get(name))
                .filter(|row| row.tokens.total() == tokens);
            total
                .models
                .entry(name.clone())
                .or_default()
                .add(amount(tokens, price));
        }
    }
    crate::hub::history::dashboard::trends::validate_series(total.total, &mut total.models);
    total
}

pub(in crate::windows) struct Point<'a> {
    pub date: NaiveDate,
    pub amount: Option<TrendAmount>,
    pub series: BTreeMap<&'a str, TrendAmount>,
    pub recorded: bool,
}

#[derive(Clone, PartialEq, Serialize)]
pub(in crate::windows) struct Evidence {
    scope: DeviceMode,
    by_model: bool,
    pricing: bool,
    candles: bool,
    partial: bool,
    chart_tokens: BTreeMap<NaiveDate, Option<u128>>,
    ledger: Option<dashboard_trend_costs::LedgerPresentation>,
}

fn series(day: &TrendDay, by_model: bool) -> &TrendSeries {
    if by_model { &day.models } else { &day.tools }
}

fn project<'a>(
    report: &'a RetainedTrends,
    today: NaiveDate,
    query: Query,
    picks: &BTreeSet<&str>,
) -> Vec<Point<'a>> {
    let last = crate::hub::history::dashboard::trends::latest_producer_date(today);
    let mut available = report.days.range(..=last);
    let Some((&oldest, _)) = available.next() else {
        return Vec::new();
    };
    let end = available
        .next_back()
        .map_or(oldest, |(&last, _)| last)
        .max(today);
    let offset = match query.extended {
        Some(ExtendedRange::All) => 369,
        Some(range) => range.days() - 1,
        None => match query.period {
            Period::Week => u64::from(end.weekday().num_days_from_monday()),
            Period::Last7 => 6,
            _ => 29,
        },
    };
    let start = end
        .checked_sub_days(Days::new(offset))
        .unwrap_or(NaiveDate::MIN);
    let start = if query.extended == Some(ExtendedRange::All) {
        start.max(oldest)
    } else {
        start
    };
    let by_model = query.breakdown == TrendBreakdown::Model;
    start
        .iter_days()
        .take_while(|&date| date <= end)
        .map(|date| {
            let mut point = Point {
                date,
                amount: None,
                series: BTreeMap::new(),
                recorded: false,
            };
            let Some(day) = report.days.get(&date) else {
                return point;
            };
            point.recorded = true;
            let series = series(day, by_model);
            let unattributed = day
                .total
                .tokens
                .saturating_sub(series.values().map(|row| row.tokens).sum());
            for (key, &value) in series {
                if picks.is_empty() || picks.contains(key.as_str()) {
                    point
                        .series
                        .entry(series_label(key, by_model))
                        .or_default()
                        .add(value);
                }
            }
            if picks.is_empty() {
                point.amount = Some(day.total);
                let mut used = TrendAmount::default();
                for value in point.series.values() {
                    used.add(*value);
                }
                let residual = TrendAmount {
                    tokens: unattributed,
                    usd: (day.total.usd - used.usd).max(0.0),
                    unpriced: day
                        .total
                        .unpriced
                        .saturating_sub(used.unpriced)
                        .min(unattributed),
                };
                if residual.tokens > 0 || residual.usd > 0.0 {
                    let title = if by_model {
                        super::super::model_chart::UNAVAILABLE
                    } else {
                        "Tool unavailable"
                    };
                    point.series.entry(title).or_default().add(residual);
                }
            } else if unattributed == 0 {
                let mut amount = TrendAmount::default();
                for value in point.series.values() {
                    amount.add(*value);
                }
                point.amount = Some(amount);
            }
            point
        })
        .collect()
}

fn partial_in_plot(report: &RetainedTrends, points: &[Point<'_>]) -> bool {
    report.partial
        || points
            .first()
            .zip(points.last())
            .is_some_and(|(first, last)| {
                report
                    .missing_detail
                    .iter()
                    .any(|date| (first.date..=last.date).contains(date))
            })
}

fn series_label(key: &str, by_model: bool) -> &str {
    if !by_model && let Some(tool) = Tool::ALL.into_iter().find(|tool| tool.id() == key) {
        return tool.name();
    }
    key
}

impl View {
    fn report_scoped_evidence(&mut self, evidence: Evidence) {
        if self.reported_scoped.as_ref() != Some(&evidence) {
            self.reported_scoped = Some(evidence.clone());
            emit_benchmark(BenchmarkEvent::ScopedTrends { evidence });
        }
    }

    pub(in crate::windows) fn draw_scoped(&mut self, ui: &mut Ui, frame: &Frame, benchmark: bool) {
        self.controls.dates(ui, &mut self.period);
        ui.horizontal_wrapped(|ui| {
            self.controls.chart_controls(ui, &mut self.breakdown);
            let Some(report) = &frame.report else {
                return;
            };
            let by_model = self.breakdown == TrendBreakdown::Model;
            let keys: BTreeSet<_> = report
                .days
                .values()
                .flat_map(|day| series(day, by_model).keys())
                .collect();
            if by_model {
                selection(
                    ui,
                    "models",
                    &mut self.controls.model_query,
                    &mut self.controls.models,
                    |selected| {
                        keys.into_iter()
                            .chain(selected.iter())
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .map(|key| {
                                (
                                    super::super::model_label(&frame.aliases, key).to_owned(),
                                    key.clone(),
                                )
                            })
                            .collect()
                    },
                );
            } else {
                selection(
                    ui,
                    "tools",
                    &mut self.controls.tool_query,
                    &mut self.controls.tools,
                    |selected| {
                        keys.into_iter()
                            .chain(selected.iter())
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .map(|key| (series_label(key, false).to_owned(), key.clone()))
                            .collect()
                    },
                );
            }
        });
        let by_model = self.breakdown == TrendBreakdown::Model;
        let picks = if by_model {
            self.controls.models.iter().map(String::as_str).collect()
        } else {
            self.controls.tools.iter().map(String::as_str).collect()
        };
        let points = frame.report.as_ref().map_or_else(Vec::new, |report| {
            project(report, frame.today, self.query(), &picks)
        });
        let partial = frame
            .report
            .as_ref()
            .is_some_and(|report| partial_in_plot(report, &points));
        let mut evidence = benchmark.then(|| Evidence {
            scope: frame.scope,
            by_model,
            pricing: self.controls.pricing,
            candles: self.controls.graph == Graph::Candles,
            partial,
            chart_tokens: BTreeMap::new(),
            ledger: None,
        });
        if partial {
            ui.small("Some devices did not provide daily History.");
        }
        if points.is_empty() {
            ui.small(if frame.report.is_some() {
                "No recorded daily history."
            } else {
                "Device History is unavailable."
            });
            if let Some(evidence) = evidence {
                self.report_scoped_evidence(evidence);
            }
            return;
        }
        let days: Vec<_> = points
            .iter()
            .map(|point| ChartDay {
                date: point.date,
                tokens: point.amount.map(|_| [0; Tool::ALL.len()]),
            })
            .collect();
        let counts = points
            .iter()
            .map(|point| {
                point
                    .series
                    .iter()
                    .filter_map(|(&name, row)| (row.tokens > 0).then_some((name, row.tokens)))
                    .collect()
            })
            .collect();
        let incomplete = points.iter().map(|point| point.amount.is_none()).collect();
        let palette = Palette::workspace(ui);
        let chart = if by_model {
            ModelChart::from_series(counts, palette, incomplete)
        } else {
            ModelChart::from_tool_series(counts, palette, incomplete)
        };
        if let Some(evidence) = &mut evidence {
            evidence.chart_tokens = days
                .iter()
                .enumerate()
                .map(|(i, day)| {
                    (
                        day.date,
                        day.tokens
                            .map(|_| chart.segments(i).map(|(_, _, tokens)| tokens).sum()),
                    )
                })
                .collect();
        }
        let no_aliases = Aliases::default();
        let aliases = if by_model {
            &frame.aliases
        } else {
            &no_aliases
        };
        let ledger = egui::ScrollArea::vertical()
            .id_salt("dashboard-trends")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !self.controls.pricing {
                    self.controls
                        .draw(ui, &days, &days, BarMode::Model(&chart, aliases), false);
                    ui.add_space(8.0);
                }
                dashboard_trend_costs::draw_scoped(
                    ui,
                    &points,
                    &chart,
                    &self.controls,
                    by_model,
                    (aliases, frame.currency, !picks.is_empty(), benchmark),
                )
            })
            .inner;
        if let Some(mut evidence) = evidence {
            evidence.ledger = ledger;
            self.report_scoped_evidence(evidence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn far_future_history_does_not_move_the_current_device_range() {
        let today = "2026-12-16".parse().unwrap();
        let tomorrow = "2026-12-17".parse().unwrap();
        let future = "2099-01-01".parse().unwrap();
        let report = RetainedTrends {
            days: Arc::new(BTreeMap::from([
                (today, TrendDay::default()),
                (tomorrow, TrendDay::default()),
                (future, TrendDay::default()),
            ])),
            partial: false,
            missing_detail: Arc::from([future]),
        };
        let points = project(&report, today, Query::default(), &BTreeSet::new());
        assert_eq!(points.last().unwrap().date, tomorrow);
        assert!(
            points
                .iter()
                .any(|point| point.date == today && point.recorded)
        );
        assert!(!points.iter().any(|point| point.date == future));
        assert!(!partial_in_plot(&report, &points));
        let report = RetainedTrends {
            missing_detail: Arc::from([today]),
            ..report.clone()
        };
        assert!(partial_in_plot(&report, &points));
    }

    #[test]
    fn tool_projection_preserves_colliding_labels_and_all_tool_segments() {
        let date = "2026-12-16".parse().unwrap();
        let one = TrendAmount {
            tokens: 1,
            usd: 0.0,
            unpriced: 1,
        };
        let report = RetainedTrends {
            days: Arc::new(
                [(
                    date,
                    TrendDay {
                        total: TrendAmount {
                            tokens: 7,
                            usd: 0.0,
                            unpriced: 7,
                        },
                        tools: [
                            "codex", "Codex", "claude", "cursor", "new-tool", "amp", "goose",
                        ]
                        .map(|name| (name.to_owned(), one))
                        .into(),
                        models: BTreeMap::new(),
                    },
                )]
                .into(),
            ),
            partial: false,
            missing_detail: Arc::default(),
        };
        let all = project(&report, date, Query::default(), &BTreeSet::new());
        let day = all.last().unwrap();
        let counts = day
            .series
            .iter()
            .map(|(&name, row)| (name, row.tokens))
            .collect();
        let chart = ModelChart::from_tool_series(vec![counts], Palette::DARK, vec![false]);
        assert_eq!(chart.segments(0).count(), 6);
        assert_eq!(
            chart.segments(0).map(|(_, _, tokens)| tokens).sum::<u128>(),
            7
        );
        let only_unknown = project(
            &report,
            date,
            Query::default(),
            &BTreeSet::from(["new-tool"]),
        );
        assert_eq!(only_unknown.last().unwrap().amount, Some(one));
    }
}
