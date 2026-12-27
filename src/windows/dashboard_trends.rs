use super::appearance::Palette;
use super::dashboard_day::DayDetail;
use super::dashboard_drawer::Drawer;
use super::{
    Aliases, BenchmarkEvent, ChartDay, Period, TrayApp, TrendBreakdown, activity::ActivityView,
    chart_days, currency, data_card, emit_benchmark, history_date,
};
use crate::desktop_locale;
use crate::history::History;
use crate::usage::{DetailView, ModelTrends, Tool};
use chrono::{Local, NaiveDate};
use eframe::egui::{self, Color32, RichText, Ui};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

mod panel;
#[cfg(test)]
mod panel_tests;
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
    fn series_filter(
        &mut self,
        breakdown: TrendBreakdown,
    ) -> (&'static str, &mut String, &mut BTreeSet<String>) {
        match breakdown {
            TrendBreakdown::Tool => ("tools", &mut self.tool_query, &mut self.tools),
            TrendBreakdown::Model => ("models", &mut self.model_query, &mut self.models),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::DailyTotal;

    #[test]
    fn the_recent_history_has_the_day_before_the_last_thirty() {
        let day = |date: &str| date.parse::<NaiveDate>().unwrap();
        let today = day("2026-12-24");
        let row = |date, tokens| DailyTotal::new(day(date), crate::usage::core_counts(tokens, 0));
        let history = |days: Vec<DailyTotal>| History {
            untracked: Default::default(),
            through: today,
            days: days.into(),
        };
        // The collector reads from `window_start`, and the oldest day needs the one before it.
        for today in [
            today,
            day("2026-12-31"),
            day("2026-12-01"),
            day("2027-03-01"),
        ] {
            let oldest = chart_days(Period::Last30, today, None, None)[0].date;
            assert!(crate::history::window_start(today) < oldest, "{today}");
        }
        let recent = history(vec![row("2026-11-25", 40)]);
        let retained = history(vec![row("2026-11-24", 30), row("2026-11-25", 41)]);
        let total = |date, retained, extended| {
            day_before(day(date), Some(&recent), retained, extended).total()
        };
        assert_eq!(total("2026-11-24", Some(&retained), false), Some(30));
        assert_eq!(total("2026-11-24", None, false), None);
        // Each range prefers the history its own rows come from.
        assert_eq!(total("2026-11-25", Some(&retained), false), Some(40));
        assert_eq!(total("2026-11-25", Some(&retained), true), Some(41));
    }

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
    ledger: panel::LedgerPresentation,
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
    reported_presentation: Option<Presentation>,
    reported_scoped: Option<scoped::Evidence>,
    reported_toolbar: Option<toolbar::Geometry>,
    panel: Option<panel::Panel>,
    /// The series picked in the legend.
    solo: Option<String>,
    page: usize,
    /// The ledger day in the drawer.
    day: Option<DayDetail>,
    drawer: Drawer,
}

impl Default for View {
    fn default() -> Self {
        Self {
            period: Period::Last30,
            breakdown: TrendBreakdown::Tool,
            controls: Controls::default(),
            reported_presentation: None,
            reported_scoped: None,
            reported_toolbar: None,
            panel: None,
            solo: None,
            page: 0,
            day: None,
            drawer: Drawer::default(),
        }
    }
}

impl View {
    fn separate_toolbar(
        &mut self,
        ui: &mut Ui,
        aliases: &Aliases,
        benchmark: bool,
        options: &[(String, String)],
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
        self.page = 0;
        self.close_day();
    }

    pub(super) fn close_day(&mut self) {
        self.day = None;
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

    pub(super) fn draw(&mut self, ui: &mut Ui, frame: Option<&Frame>, benchmark: bool) {
        self.draw_window(ui, frame.map(panel::Input::Local), benchmark);
    }
}

pub(super) struct Frame {
    pub query: Query,
    /// Names this frame, so the page can tell when to prepare it again.
    stamp: u64,
    today: NaiveDate,
    days: Vec<ChartDay>,
    /// The day before the range, for the oldest row's change.
    before: Option<Box<ChartDay>>,
    history_error: Option<&'static str>,
    extended_status: Option<&'static str>,
    model_report: Option<Arc<ModelTrends>>,
    model_error: Option<&'static str>,
    aliases: Aliases,
    currency: currency::Display,
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            query,
            stamp: _,
            today,
            days,
            before,
            history_error,
            extended_status,
            model_report,
            model_error,
            aliases,
            currency,
        } = other;
        self.query == *query
            && self.today == *today
            && self.days == *days
            && self.before == *before
            && self.history_error == *history_error
            && self.extended_status == *extended_status
            && super::dashboard::same_report(&self.model_report, model_report)
            && self.model_error == *model_error
            && self.aliases == *aliases
            && self.currency == *currency
    }
}

/// The day before a range, first from the history that its own days come from.
fn day_before(
    date: NaiveDate,
    recent: Option<&History>,
    retained: Option<&History>,
    extended: bool,
) -> ChartDay {
    let [first, then] = if extended {
        [retained, recent]
    } else {
        [recent, retained]
    };
    let tokens = super::saved_tokens(first, date).or_else(|| super::saved_tokens(then, date));
    ChartDay {
        date,
        tokens,
        other_tokens: 0,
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
        // All already starts at the first day with usage.
        let before = days
            .first()
            .filter(|_| query.extended != Some(ExtendedRange::All))
            .and_then(|day| day.date.pred_opt())
            .map(|date| {
                let retained = activity.retained_history(today);
                Box::new(day_before(
                    date,
                    history,
                    retained,
                    query.extended.is_some(),
                ))
            });
        let model_start = if query.extended.is_some() {
            crate::calendar::activity_start(today)
        } else {
            crate::history::window_start(today)
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Frame {
            query,
            stamp: NEXT.fetch_add(1, Ordering::Relaxed),
            today,
            days,
            before,
            history_error: self.history_error.or(self.message),
            extended_status: activity.trend_status(today),
            model_report: model_report
                .filter(|report| report.through == today && report.first <= model_start)
                .cloned(),
            model_error,
            aliases: self.model_settings.aliases.clone(),
            currency: self.currency.display(),
        }
    }
}
