use super::*;
use crate::history::{DailyTotal, History};
use crate::hub::history::dashboard::trends::TrendSeries;
pub(super) use crate::hub::history::dashboard::trends::{TrendAmount, TrendDay, TrendDays};
use crate::usage::ModelUsage;
use crate::windows::dashboard_window::{DeviceMode, RetainedTrends};
use chrono::Days;
use serde::Serialize;

pub(super) const TOOL_UNAVAILABLE: &str = "Tool unavailable";

#[derive(Clone, PartialEq)]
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

/// Prices can be older than the tokens. What was used since has no price yet.
fn amount(tokens: u64, price: Option<&ModelUsage>) -> TrendAmount {
    let known = price.and_then(|price| Some((price, tokens.checked_sub(price.tokens.total())?)));
    let (usd, unpriced) = known.map_or((0.0, tokens), |(price, later)| {
        (price.cost_usd, price.unpriced_tokens + later)
    });
    TrendAmount {
        tokens: tokens.into(),
        usd,
        unpriced: unpriced.into(),
    }
}

/// This PC's days with usage, in the form other devices report theirs.
pub(super) fn local_days<'a>(
    days: impl Iterator<Item = &'a ChartDay>,
    models: Option<&ModelTrends>,
) -> TrendDays {
    days.filter(|day| day.total().is_some_and(|tokens| tokens > 0))
        .filter_map(|day| {
            let total = DailyTotal::new(day.date, day.tokens?);
            Some((day.date, local_day(&total, models)))
        })
        .collect()
}

fn local_day(day: &DailyTotal, models: Option<&ModelTrends>) -> TrendDay {
    let model_counts = models.and_then(|report| report.days.get(&day.day));
    let prices = models
        .and_then(|report| report.pricing.as_ref())
        .and_then(|reports| reports.get(&day.day));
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
                .and_then(|prices| prices.get(name));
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

pub(super) struct Point<'a> {
    pub date: NaiveDate,
    /// `None` when nothing was recorded.
    pub amount: Option<TrendAmount>,
    pub series: BTreeMap<&'a str, TrendAmount>,
    /// Part of the usage has no name, so the filter can't tell whether it matches.
    pub unnamed: bool,
}

#[derive(Clone, PartialEq, Serialize)]
pub(in crate::windows) struct Evidence {
    pub(super) scope: DeviceMode,
    pub(super) by_model: bool,
    pub(super) pricing: bool,
    pub(super) candles: bool,
    pub(super) partial: bool,
    pub(super) chart_tokens: BTreeMap<NaiveDate, Option<u128>>,
    pub(super) ledger: panel::LedgerPresentation,
}

pub(super) fn series(day: &TrendDay, by_model: bool) -> &TrendSeries {
    if by_model { &day.models } else { &day.tools }
}

/// The days in the chosen range, and the usage of the day before it.
pub(super) fn project<'a>(
    days: &'a TrendDays,
    today: NaiveDate,
    query: Query,
    picks: &BTreeSet<String>,
) -> (Option<TrendAmount>, Vec<Point<'a>>) {
    let last = crate::hub::history::dashboard::trends::latest_producer_date(today);
    let mut available = days.range(..=last);
    let Some((&oldest, _)) = available.next() else {
        return Default::default();
    };
    let end = available
        .next_back()
        .map_or(oldest, |(&last, _)| last)
        .max(today);
    let count = match query.extended {
        Some(ExtendedRange::All) => None,
        Some(range) => Some(range.days()),
        None if query.period == Period::Last7 => Some(7),
        None => Some(30),
    };
    let start = count.map_or(oldest, |count| {
        end.checked_sub_days(Days::new(count - 1))
            .unwrap_or(NaiveDate::MIN)
    });
    let by_model = query.breakdown == TrendBreakdown::Model;
    let point = |date| {
        let mut point = Point {
            date,
            amount: None,
            series: BTreeMap::new(),
            unnamed: false,
        };
        let Some(day) = days.get(&date) else {
            return point;
        };
        let mut sum = TrendAmount::default();
        for (key, &value) in series(day, by_model) {
            if picks.is_empty() || picks.contains(key) {
                sum.add(value);
                point
                    .series
                    .entry(series_label(key, by_model))
                    .or_default()
                    .add(value);
            }
        }
        if picks.is_empty() {
            let tokens = day.total.tokens.saturating_sub(sum.tokens);
            // Adding the parts again can leave a rounding error.
            let usd = Some(day.total.usd - sum.usd).filter(|usd| *usd > 1e-9);
            if tokens > 0 || usd.is_some() {
                let title = if by_model {
                    super::super::model_chart::UNAVAILABLE
                } else {
                    TOOL_UNAVAILABLE
                };
                point.series.entry(title).or_default().add(TrendAmount {
                    tokens,
                    usd: usd.unwrap_or_default(),
                    unpriced: day.total.unpriced.saturating_sub(sum.unpriced).min(tokens),
                });
            }
            sum = day.total;
        } else {
            let named: u128 = series(day, by_model).values().map(|row| row.tokens).sum();
            point.unnamed = day.total.tokens > named;
        }
        point.amount = (!point.unnamed || !point.series.is_empty()).then_some(sum);
        point
    };
    let before = start.pred_opt().and_then(|date| point(date).amount);
    let points = start.iter_days().take_while(|&date| date <= end);
    (before, points.map(point).collect())
}

pub(super) fn partial_in_plot(report: &RetainedTrends, points: &[Point<'_>]) -> bool {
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

pub(super) fn series_label(key: &str, by_model: bool) -> &str {
    if !by_model && let Some(tool) = Tool::ALL.into_iter().find(|tool| tool.id() == key) {
        return tool.name();
    }
    key
}

impl View {
    pub(super) fn report_scoped_evidence(&mut self, evidence: Evidence) {
        if self.reported_scoped.as_ref() != Some(&evidence) {
            self.reported_scoped = Some(evidence.clone());
            emit_benchmark(BenchmarkEvent::ScopedTrends { evidence });
        }
    }

    pub(in crate::windows) fn draw_scoped(&mut self, ui: &mut Ui, frame: &Frame, benchmark: bool) {
        self.draw_window(ui, Some(panel::Input::Devices(frame)), benchmark);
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
        let (_, points) = project(&report.days, today, Query::default(), &BTreeSet::new());
        assert_eq!(points.last().unwrap().date, tomorrow);
        assert!(
            points
                .iter()
                .any(|point| point.date == today && point.amount.is_some())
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
        let (_, all) = project(&report.days, date, Query::default(), &BTreeSet::new());
        let day = all.last().unwrap();
        assert_eq!(day.series.len(), 6);
        assert_eq!(
            day.series
                .values()
                .map(|amount| amount.tokens)
                .sum::<u128>(),
            7
        );
        let (_, only_unknown) = project(
            &report.days,
            date,
            Query::default(),
            &BTreeSet::from(["new-tool".to_owned()]),
        );
        assert_eq!(only_unknown.last().unwrap().amount, Some(one));
    }
}
