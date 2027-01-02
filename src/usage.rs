pub(crate) use crate::scanner_report::Unsorted;
#[cfg(test)]
pub(crate) use crate::scanner_report::core_counts;
pub(crate) use crate::scanner_report::{
    ByTool, ModelReport, ModelUsage, OTHER_MODELS, Tokens, Tool, empty_tool_counts,
    shared_model_label,
};
use crate::scanner_report::{
    Contribution, Counters, Graph, GraphCoverage, LeftOut, Outline, Rows, SCANNER_ALIASES,
    ScannerModelReport, ScannerRow, SessionTime, WholeReports, WindowBatch, add_cost,
    read_matched_model_report, read_model_report, read_model_report_with_coverage, retry_after,
};
mod agent_sources;
mod amp_cache;
mod changed;
mod claude_activity;
pub(crate) mod codex_work;
mod dashboard_work;
mod device_work;
mod home_sessions;
pub(crate) mod kept;
mod live_totals;
mod project_roots;
mod today_retry;
pub use dashboard_work::WorkReport;
#[cfg(test)]
pub(crate) use dashboard_work::fixture as dashboard_work_fixture;
pub(crate) use dashboard_work::{Entry as WorkEntry, Row as WorkSessionRow};
pub(crate) use device_work::{DevicesWork, joined_projects};
pub(crate) use live_totals::follow_lifetime;
pub(crate) mod opencode_claims;
mod prices;
mod source_paths;
pub(crate) mod tokscale_inputs;
mod watch_fallback;
#[cfg_attr(not(windows), path = "usage/without_wsl.rs")]
pub(crate) mod wsl;

use crate::collection::Cadence;
use crate::history::{self, DailyTotal, History, Store};
use crate::live_rate::ModelCounters;
use crate::platform::{ROAMING_FOLDER, child_job, in_background, path_units, roaming_app_data};
use crate::projects::{Project, ProjectRange, ProjectReport};
use crate::recap;
use crate::session_history::{SessionIndex, SessionRange};
use crate::transcripts::{self, TitleCache, Transcript, Turns};
use crate::tray_quota::{self, Observation};
use chrono::{Datelike, Local, NaiveDate, Utc};
use home_sessions::HomeSessions;
pub(crate) use home_sessions::saved_home_sessions;
pub(crate) use home_sessions::{
    ClaudeProcessSession, HOME_DEFAULT_ROWS, HOME_MAX_ROWS, HomeSession, SessionPreviews,
    minutes_left, with_other_devices, with_subagents,
};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecursiveMode, Watcher};
use project_roots::{ProjectRoots, Projects};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

#[cfg(windows)]
pub(crate) use crate::platform::known_folder;
pub(crate) use agent_sources::pi_header;
pub(crate) use source_paths::personal;
pub(crate) use source_paths::{
    ToolSource, buddy_roots, codebuddy_extension_roots, dsh_sessions, reasonix_state,
    session_stores, t3_databases, tool_sources,
};

/// The worker's waits. Its tests run them 100 times faster.
const fn wait_millis(millis: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { millis / 100 } else { millis })
}

const DEBOUNCE: Duration = wait_millis(1500);
const MAX_DEBOUNCE: Duration = wait_millis(5000);
/// How soon the list of sessions looks at the logs after a tool wrote, and how often at most.
const HOME_SOON: Duration = wait_millis(400);
const HOME_SPACING: Duration = wait_millis(1000);
const CLOCK_CHECK: Duration = Duration::from_secs(30);
const RETRY: Duration = wait_millis(10_000);
const HISTORY_QUIET: Duration = wait_millis(3000);
const HISTORY_RETRY: Duration = wait_millis(30_000);
/// Steady writes can delay a background scan this long before it runs anyway.
const BACKGROUND_WAIT: Duration = wait_millis(10_000);
/// Quick retries for a full scan that disagrees with its pricing graph.
const UNMATCHED_RETRIES: u32 = 3;
/// Minimum gap between activity-driven model scans.
const MODEL_SPACING: Duration = wait_millis(30_000);
const REUSE_WINDOW: Duration = Duration::from_secs(15);
/// How long a stopped collector may take before it is left behind.
const STOP_WAIT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 5000 });
/// Today is read again and again, so a tool that hangs must not hold up the others for long.
const TODAY_TIMEOUT: Duration = Duration::from_secs(30);
const SCAN_TIMEOUT: Duration = Duration::from_secs(120);
/// All logs since the start can be many.
const LIFETIME_TIMEOUT: Duration = Duration::from_secs(300);
const STOPPED: &str = "The scanner stopped before returning a report.";
const SCAN_TIMED_OUT: &str = "The scanner timed out before returning a report.";
const LIVE_THREADS: usize = 4;
const COLD_START_THREADS: usize = 8;
const RAYON_THREADS: &str = "RAYON_NUM_THREADS";
const REPORT_LIMIT: u64 = if cfg!(test) {
    1024 * 1024
} else {
    40 * 1024 * 1024
};
/// Session history covers seven ranges in one report, which is read as it arrives.
const SESSION_REPORT_LIMIT: u64 = 7 * REPORT_LIMIT;
const UNREADABLE_OUTPUT: &str = "Could not read the scanner output.";
const SESSION_GROUP: &str = "client,session,model";
const SESSION_WORKSPACE_GROUP: &str = "client,workspace,session,model";

fn scanner_clients(config: &Config, cursor_ready: bool) -> String {
    if let Some(scope) = &config.agent_archive {
        return scope.clients_for(|tool| {
            config.tracks(tool)
                && (cursor_ready || tool != Tool::Cursor)
                && (config.antigravity_cache_ready || tool != Tool::Antigravity)
        });
    }
    let aliases = SCANNER_ALIASES
        .into_iter()
        .filter(|(id, tool)| *id != tool.scanner_id() && config.tracks(*tool))
        .map(|(id, _)| id);
    Tool::ALL
        .into_iter()
        .filter(|&tool| cursor_ready || tool != Tool::Cursor)
        .filter(|&tool| config.antigravity_cache_ready || tool != Tool::Antigravity)
        .filter(|&tool| config.tracks(tool))
        .map(Tool::scanner_id)
        .chain(aliases)
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Session {
    pub tool: Tool,
    pub id: String,
    pub last_active_ms: Option<i64>,
    pub tokens: Tokens,
    pub models: BTreeMap<String, Tokens>,
    #[serde(skip)]
    pub projects: BTreeSet<String>,
    #[serde(skip)]
    pub local_cost: SessionCost,
    #[serde(skip)]
    pub native_total: Option<u64>,
    #[serde(skip)]
    pub recorded_calls: Option<u64>,
    #[serde(skip)]
    pub metadata: SessionMetadata,
}

/// What the scanner reports about a session beside its usage.
#[derive(Clone, Debug, Default)]
pub struct SessionMetadata {
    pub title: Option<String>,
    pub started_ms: Option<i64>,
    /// The session that started this one, such as for a subagent.
    pub parent: Option<String>,
    /// The part of the usage that recorded how long it took.
    pub timed: Counters,
    /// No log has the session any more, so this is what was saved of it.
    pub kept: bool,
}

impl Session {
    pub fn total(&self) -> u64 {
        self.native_total.unwrap_or_else(|| self.tokens.total())
    }

    /// The last activity, or the start when that is all the source recorded.
    pub fn seen_ms(&self) -> Option<i64> {
        self.last_active_ms
            .filter(|&ms| ms > 0)
            .or(self.metadata.started_ms)
    }

    pub fn usage_available(&self) -> bool {
        self.tool != Tool::Reasonix || self.native_total.is_some()
    }

    pub fn provider_name(&self) -> &'static str {
        if self.tool == Tool::Cursor
            && (self
                .id
                .strip_prefix("sand-subagent-")
                .is_some_and(|suffix| !suffix.is_empty())
                || self.models.iter().any(|(name, tokens)| {
                    tokens.total() > 0
                        && name
                            .strip_prefix("grok-bot-")
                            .is_some_and(|suffix| !suffix.is_empty())
                }))
        {
            "Grok Bot"
        } else {
            self.tool.name()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SessionCost {
    pub usd: f64,
    pub unpriced: u64,
}

impl SessionCost {
    pub(crate) fn add(&mut self, other: &Self) {
        self.usd += other.usd;
        self.unpriced += other.unpriced;
    }

    fn record(&mut self, tool: Tool, cost: Option<f64>, tokens: u64) {
        // Grouped rows omit pricing provenance for zeroes.
        let priced = cost.is_some_and(|value| {
            (value > 0.0 || (value == 0.0 && tool == Tool::LmStudio))
                && add_cost(&mut self.usd, value).is_ok()
        });
        if !priced {
            self.unpriced += tokens;
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Snapshot {
    pub day: NaiveDate,
    pub total: u64,
    pub tools: BTreeMap<Tool, Tokens>,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    group_by: String,
    entries: Rows<ScannerRow>,
    #[serde(default)]
    sessions: Rows<SessionTime>,
    #[serde(default)]
    workspaces: Vec<Workspace>,
    #[cfg_attr(desktop, serde(skip_serializing))]
    error: Option<IgnoredAny>,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Workspace {
    workspace_key: String,
    /// The folder, when the scanner could work it out from the key.
    path: Option<String>,
}

impl SessionTime {
    fn metadata(self) -> SessionMetadata {
        let text = |value: Option<String>| {
            value
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        SessionMetadata {
            title: text(self.title).map(|title| title.chars().take(160).collect()),
            // Zero means the source recorded no time.
            started_ms: self.first_active_ms.filter(|&ms| ms > 0),
            parent: text(self.parent_session_id).filter(|id| *id != self.session_id),
            timed: Counters::default(),
            kept: self.kept,
        }
    }
}

struct TodayScan {
    snapshot: Snapshot,
    partial: bool,
    models: Option<Box<ModelReport>>,
    counters: ModelCounters,
}

impl TodayScan {
    fn save(
        &self,
        config: &Config,
        store: &mut Store,
        scanner_key: Option<&str>,
    ) -> (Option<DailyTotal>, bool) {
        if self.partial {
            return (None, false);
        }
        claim_sessions(config, store);
        let archived = store.record(&self.snapshot).ok();
        let cached = !config.preserve_deleted
            || scanner_key.is_some_and(|key| store.save_today(&self.snapshot, key).is_ok());
        let failed = archived.is_none() || !cached;
        (archived, failed)
    }
}

fn read_today(report: Report, day: NaiveDate, live_rate: bool) -> Result<TodayScan, &'static str> {
    let partial = report.partial();
    let models = live_totals::live_models(&report, day).map(Box::new);
    let mut counters = ModelCounters::new();
    let snapshot = read_usage(report, day, None, live_rate.then_some(&mut counters))?;
    Ok(TodayScan {
        snapshot,
        partial,
        models,
        counters,
    })
}

fn read_usage(
    report: Report,
    day: NaiveDate,
    projects: Option<&Projects>,
    mut counters: Option<&mut ModelCounters>,
) -> Result<Snapshot, &'static str> {
    let expected = match projects {
        Some(_) => SESSION_WORKSPACE_GROUP,
        None => SESSION_GROUP,
    };
    if report.group_by != expected {
        return Err("The scanner did not return session usage.");
    }
    let mut times: BTreeMap<_, _> = report
        .sessions
        .into_iter()
        .map(|time| ((time.client.tool, time.session_id.clone()), time))
        .collect();
    let mut by_session = BTreeMap::new();
    let mut tools: BTreeMap<Tool, Tokens> = BTreeMap::new();
    let mut total = 0_u64;
    for row in report.entries {
        let tool = row.client.tool;
        let tokens = row.tokens()?;
        let performance = row.timed(tokens);
        if let Some(counters) = counters.as_deref_mut()
            && let Some(performance) = performance
        {
            counters
                .entry((tool, tool.shared_model(&row.model).into_owned()))
                .or_default()
                .add(performance);
        }
        total = total
            .checked_add(tokens.total())
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        tools.entry(tool).or_default().add(tokens)?;
        if let Some(id) = row
            .session_id
            .filter(|id| !id.is_empty() && tool != Tool::Reasonix)
        {
            let key = (tool, id);
            let session = by_session.entry(key.clone()).or_insert_with(|| {
                let time = times.remove(&key);
                Session {
                    tool,
                    id: key.1,
                    last_active_ms: time.as_ref().and_then(|time| time.last_active_ms),
                    tokens: Tokens::default(),
                    models: BTreeMap::new(),
                    projects: BTreeSet::new(),
                    local_cost: SessionCost::default(),
                    native_total: None,
                    recorded_calls: projects.is_some().then_some(0),
                    metadata: time.map(SessionTime::metadata).unwrap_or_default(),
                }
            });
            session.tokens.add(tokens)?;
            session.metadata.timed.add(performance.unwrap_or_default());
            if let Some(projects) = projects {
                if let Some(project) =
                    projects.of(row.workspace_key.as_deref(), tool, Some(&session.id))
                {
                    session.projects.insert(project.label.clone());
                }
                session.recorded_calls = session
                    .recorded_calls
                    .zip(row.message_count)
                    .and_then(|(total, count)| total.checked_add(count));
                session.local_cost.record(tool, row.cost, tokens.total());
            }
            session
                .models
                .entry(tool.local_model(row.model))
                .or_default()
                .add(tokens)?;
        }
    }
    let mut sessions: Vec<_> = by_session.into_values().collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.last_active_ms));
    Ok(Snapshot {
        day,
        total,
        tools,
        sessions,
    })
}

pub struct RecentModelReports {
    pub today: ModelReport,
    pub month: ModelReport,
    pub(crate) overview: BTreeMap<NaiveDate, OverviewDay>,
    pub(crate) ranges: Vec<(SessionRange, ModelReport)>,
    /// False when usage changed between the model report and its pricing graph.
    pub(crate) graph_matched: bool,
}

impl RecentModelReports {
    pub(crate) fn range(&self, range: SessionRange) -> Option<&ModelReport> {
        self.ranges
            .iter()
            .find(|(entry, _)| *entry == range)
            .map(|(_, report)| report)
    }
}

pub(crate) fn snapshot_totals(snapshot: &Snapshot) -> ByTool<u64> {
    Tool::ALL.map(|tool| snapshot.tools.get(&tool).map_or(0, |tokens| tokens.total()))
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct OverviewCounts {
    pub messages: Option<u64>,
    pub active_ms: Option<u64>,
}

impl OverviewCounts {
    pub(crate) const ZERO: Self = Self {
        messages: Some(0),
        active_ms: Some(0),
    };

    pub(crate) fn add(self, other: Self) -> Self {
        let add = |first: Option<u64>, second: Option<u64>| first?.checked_add(second?);
        Self {
            messages: add(self.messages, other.messages),
            active_ms: add(self.active_ms, other.active_ms),
        }
    }

    pub(crate) fn with_fallback(self, other: Self) -> Self {
        Self {
            messages: self.messages.or(other.messages),
            active_ms: self.active_ms.or(other.active_ms),
        }
    }
}

pub(crate) fn dashboard_token_parts(tokens: &Tokens) -> [u128; 4] {
    [
        u128::from(tokens.input),
        u128::from(tokens.cache_read),
        u128::from(tokens.cache_write),
        u128::from(tokens.output) + u128::from(tokens.reasoning),
    ]
}

pub(crate) struct OverviewDay {
    pub tokens: ByTool<u64>,
    pub counts: OverviewCounts,
    pub parts: [u128; 4],
}

impl OverviewDay {
    fn from_graph<'graph>(
        row: &'graph Contribution,
        omitted_active_ms: Option<u64>,
        mut observe_model: impl FnMut(&'graph crate::scanner_report::GraphRow, u64),
    ) -> Option<Self> {
        let mut tokens = empty_tool_counts::<u64>();
        let mut parts = [0; 4];
        for client in &row.clients {
            let tool = client.client.tool;
            let counts = client.tokens.counts(tool).ok()?;
            let total = counts.total();
            tokens[tool.index()] = tokens[tool.index()].checked_add(total)?;
            observe_model(client, total);
            for (sum, part) in parts.iter_mut().zip(dashboard_token_parts(&counts)) {
                *sum += part;
            }
        }
        let messages = row
            .clients
            .iter()
            .filter(|client| client.client.tool != Tool::Reasonix)
            .try_fold(0_u64, |sum, client| sum.checked_add(client.messages?));
        Some(Self {
            tokens,
            counts: OverviewCounts {
                messages,
                active_ms: row.active_ms(omitted_active_ms),
            },
            parts,
        })
    }
}

pub struct LifetimeReport {
    pub models: ModelReport,
    /// Today's share of `models`, when the pricing graph confirms it.
    pub(crate) today: Option<ModelReport>,
    pub(crate) overview: Option<Box<LifetimeOverview>>,
}

pub(crate) struct LifetimeOverview {
    pub today: ByTool<u64>,
    pub counts: OverviewCounts,
    pub peak_tokens: u128,
    pub active_dates: Box<[NaiveDate]>,
    pub(crate) dates_complete: bool,
    pub(crate) date_tokens: Arc<BTreeMap<NaiveDate, u128>>,
    pub current_streak: usize,
    pub favorite_model: Option<String>,
    pub activity_prices: BTreeMap<NaiveDate, ActivityDayPrice>,
    /// This year's usage by day and tool, when the daily prices are verified.
    pub year: Option<YearUsage>,
    /// The last year by day and model, when the daily prices are verified.
    pub days: Option<DailyUsage>,
    pub archive: Option<Arc<crate::hub_wire::ArchiveHistory>>,
    /// What the recap can only learn about a year during it.
    pub recap_note: Option<(i32, recap::YearNote)>,
}

pub(crate) type YearDays = BTreeMap<NaiveDate, BTreeMap<Tool, ModelUsage>>;
/// What each tool used of each model on a day.
pub(crate) type DailyUsage = BTreeMap<NaiveDate, BTreeMap<(Tool, String), ModelUsage>>;

pub(crate) struct YearUsage {
    pub days: Arc<YearDays>,
    /// Different after every change and in every report, so sums of the days can be kept.
    pub revision: u64,
}

impl YearUsage {
    fn new(days: YearDays) -> Self {
        static REVISIONS: AtomicU64 = AtomicU64::new(0);
        Self {
            days: days.into(),
            revision: REVISIONS.fetch_add(1, Ordering::Relaxed),
        }
    }

    fn set(&mut self, day: NaiveDate, tools: &BTreeMap<Tool, ModelUsage>) {
        if self.days.get(&day) != Some(tools) {
            let mut days = Arc::unwrap_or_clone(std::mem::take(&mut self.days));
            days.insert(day, tools.clone());
            *self = Self::new(days);
        }
    }
}

#[derive(Clone)]
pub(crate) struct ActivityDayPrice {
    pub tokens: ByTool<u64>,
    pub usd: f64,
    pub unpriced: u128,
}

fn lifetime_overview(
    graph: &Graph,
    models: &ModelReport,
    coverage: GraphCoverage,
    report_complete: bool,
) -> Option<LifetimeOverview> {
    let graph_prices_match = coverage == GraphCoverage::Matched;
    let omitted = graph.omitted_daily_active_ms();
    let mut dates = BTreeMap::new();
    let mut totals = empty_tool_counts::<u128>();
    let mut today = empty_tool_counts::<u64>();
    let mut counts = OverviewCounts::ZERO;
    let mut peak_tokens = 0;
    let mut rolling_models = BTreeMap::<std::borrow::Cow<'_, str>, u128>::new();
    let mut activity_prices = BTreeMap::new();
    let mut year = graph_prices_match.then(YearDays::new);
    let mut days = graph_prices_match.then(DailyUsage::new);
    let rolling_start = history::activity_start(models.day);
    let calendar_start = crate::calendar::home_activity_start(models.day);
    for row in &graph.contributions {
        if row.date > models.day {
            return None;
        }
        if row.date.year() == models.day.year()
            && let Some(days) = &mut year
        {
            let day = days.entry(row.date).or_default();
            let added = row.clients.iter().try_for_each(|client| {
                let usage = day.entry(client.client.tool).or_default();
                client.usage().and_then(|row| usage.add(row))
            });
            // A year with a gap would understate what the usage was worth.
            if added.is_err() {
                year = None;
            }
        }
        if row.date >= rolling_start
            && let Some(models) = &mut days
        {
            let day = models.entry(row.date).or_default();
            let added = row.clients.iter().try_for_each(|client| {
                let tool = client.client.tool;
                let model = tool.shared_model(&client.model_id).into_owned();
                let usage = day.entry((tool, model)).or_default();
                client.usage().and_then(|row| usage.add(row))
            });
            if added.is_err() {
                days = None;
            }
        }
        let price_calendar_day = graph_prices_match && row.date >= calendar_start;
        let mut known_usd = 0.0;
        let mut unpriced = 0;
        let day = OverviewDay::from_graph(row, omitted, |client, total| {
            if row.date >= rolling_start && total > 0 {
                let label = client.client.tool.shared_model(&client.model_id);
                *rolling_models.entry(label).or_default() += u128::from(total);
            }
            if price_calendar_day {
                if let Some(usd) = client.known_cost() {
                    known_usd += usd;
                } else {
                    unpriced += u128::from(total);
                }
            }
        })?;
        if price_calendar_day && known_usd.is_finite() {
            activity_prices.insert(
                row.date,
                ActivityDayPrice {
                    tokens: day.tokens,
                    usd: known_usd,
                    unpriced,
                },
            );
        }
        let day_tokens = day.tokens.into_iter().map(u128::from).sum();
        if dates.insert(row.date, day_tokens).is_some() {
            return None;
        }
        peak_tokens = peak_tokens.max(day_tokens);
        for (total, tokens) in totals.iter_mut().zip(day.tokens) {
            *total = total.checked_add(u128::from(tokens))?;
        }
        if row.date == models.day {
            today = day.tokens;
        }
        counts = counts.add(day.counts);
    }
    let complete = totals == models.tool_totals();
    let dated_activity = cfg!(desktop)
        && report_complete
        && coverage == GraphCoverage::DatedSubset
        && !graph.partial()
        && peak_tokens > 0;
    if !complete && !dated_activity {
        return None;
    }
    counts.active_ms = graph.reported_active_ms().or(counts.active_ms);
    let current_streak = std::iter::successors(Some(models.day), |day| day.pred_opt())
        .take_while(|day| dates.get(day).is_some_and(|&tokens| tokens > 0))
        .count();
    let favorite_model = rolling_models
        .into_iter()
        .max_by(|(a, left), (b, right)| left.cmp(right).then_with(|| b.cmp(a)))
        .map(|(label, _)| label.into_owned());
    let active_dates: Box<[_]> = dates
        .iter()
        .filter_map(|(&day, &tokens)| (tokens > 0).then_some(day))
        .collect();
    let ends = complete
        .then_some(&active_dates)
        .and_then(|dates| dates.first().zip(dates.last()));
    let recap_note = ends
        .zip(recap::Records::read(&graph.time_metrics))
        .and_then(|((&first, &last), records)| recap::year_note([first, last], records));
    Some(LifetimeOverview {
        today,
        counts,
        peak_tokens,
        active_dates,
        dates_complete: complete,
        date_tokens: Arc::new(dates),
        current_streak,
        favorite_model,
        activity_prices,
        year: year.map(YearUsage::new),
        days,
        archive: (graph_prices_match && report_complete)
            .then(|| crate::hub_wire::ArchiveHistory::read(graph, models).map(Arc::new))
            .flatten(),
        recap_note,
    })
}

fn overview_days(
    graph: Option<&Graph>,
    first: NaiveDate,
    through: NaiveDate,
) -> BTreeMap<NaiveDate, OverviewDay> {
    let Some(graph) = graph else {
        return BTreeMap::new();
    };
    let omitted_active_ms = graph.omitted_daily_active_ms();
    let mut days = BTreeMap::new();
    for row in &graph.contributions {
        if !(first..=through).contains(&row.date) {
            continue;
        }
        days.entry(row.date)
            .and_modify(|day| *day = None)
            .or_insert_with(|| OverviewDay::from_graph(row, omitted_active_ms, |_, _| {}));
    }
    days.into_iter()
        .filter_map(|(date, day)| day.map(|day| (date, day)))
        .collect()
}

impl ModelReport {
    pub fn matches_today(&self, snapshot: &Snapshot) -> bool {
        self.day == snapshot.day
            && Tool::ALL.into_iter().all(|tool| {
                self.tools
                    .get(&tool)
                    .map_or(Tokens::default(), |row| row.tokens)
                    == snapshot.tools.get(&tool).copied().unwrap_or_default()
            })
    }

    pub fn matches_totals(&self, day: NaiveDate, totals: ByTool<u128>) -> bool {
        self.day == day && self.tool_totals() == totals
    }

    pub fn covers_today(&self, today: &Snapshot) -> bool {
        self.day == today.day
            && today.tools.iter().all(|(tool, tokens)| {
                self.tools.get(tool).map_or(0, |usage| usage.tokens.total()) >= tokens.total()
            })
    }
}

pub type DailyModels = BTreeMap<Tool, BTreeMap<String, u64>>;

/// What one model used in a period. Parts that nobody reported stay unknown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ModelTotal {
    pub name: String,
    pub tokens: u64,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub unclassified: Option<u64>,
}

#[derive(Clone)]
pub struct ModelTrends {
    pub first: NaiveDate,
    pub through: NaiveDate,
    pub days: BTreeMap<NaiveDate, DailyModels>,
    pub pricing: Option<BTreeMap<NaiveDate, ModelReport>>,
    pub pricing_error: Option<&'static str>,
}

pub(crate) fn parse_lifetime(
    bytes: &[u8],
    graph: Option<&[u8]>,
    day: NaiveDate,
) -> Result<LifetimeReport, &'static str> {
    let report: ScannerModelReport = serde_json::from_slice(bytes)
        .map_err(|_| "The scanner returned an unreadable All Time report.")?;
    let graph: Option<Graph> = graph
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| "The scanner returned an unreadable All Time pricing report.")?;
    lifetime_from_graph(report, graph.as_ref(), day)
}

fn lifetime_from_graph(
    report: ScannerModelReport,
    graph: Option<&Graph>,
    day: NaiveDate,
) -> Result<LifetimeReport, &'static str> {
    let report_complete = report.entries.left_out().is_empty();
    let report_complete = report_complete && !report.retained_partial;
    let (models, coverage) =
        read_model_report_with_coverage(report, graph.iter().flat_map(|g| &g.contributions), day)?;
    let overview = graph
        .and_then(|graph| lifetime_overview(graph, &models, coverage, report_complete))
        .map(Box::new);
    let today = graph.and_then(|graph| live_totals::verified_today(graph, &models));
    Ok(LifetimeReport {
        models,
        today,
        overview,
    })
}

pub fn month_start(day: NaiveDate) -> NaiveDate {
    day.with_day(1)
        .expect("every calendar month has a first day")
}

const BASE_MODEL_WINDOWS: [(&str, SessionRange); 2] = [
    ("today", SessionRange::Today),
    ("month", SessionRange::ThisMonth),
];

const EXTRA_MODEL_WINDOWS: [(&str, SessionRange); 4] = [
    ("yesterday", SessionRange::Yesterday),
    ("week", SessionRange::ThisWeek),
    ("last7", SessionRange::Last7Days),
    ("last30", SessionRange::Last30Days),
];

struct RecentModelWindows {
    today: ScannerModelReport,
    month: ScannerModelReport,
    extra: BTreeMap<String, ScannerModelReport>,
}

fn decode_recent_model_windows(bytes: &[u8]) -> Result<RecentModelWindows, &'static str> {
    let batch = serde_json::from_slice::<WindowBatch<ScannerModelReport>>(bytes)
        .or_else(|_| {
            // A malformed optional window must not discard the original reports.
            serde_json::from_slice::<WindowBatch<serde_json::Value>>(bytes).map(|raw| WindowBatch {
                error: raw.error,
                schema_version: raw.schema_version,
                windows: raw
                    .windows
                    .into_iter()
                    .filter_map(|(key, value)| Some((key, serde_json::from_value(value).ok()?)))
                    .collect(),
            })
        })
        .map_err(|_| "The scanner returned unreadable recent model reports.")?;
    recent_model_windows(batch)
}

fn recent_model_windows(
    mut batch: WindowBatch<ScannerModelReport>,
) -> Result<RecentModelWindows, &'static str> {
    if batch.schema_version != 1 {
        return Err("The scanner returned incomplete model windows.");
    }
    let today = batch
        .windows
        .remove("today")
        .ok_or("The Today model window is missing.")?;
    let month = batch
        .windows
        .remove("month")
        .ok_or("The Month model window is missing.")?;
    Ok(RecentModelWindows {
        today,
        month,
        extra: batch.windows,
    })
}

fn parse_recent_models(
    windows: RecentModelWindows,
    graph: Option<&[u8]>,
    day: NaiveDate,
) -> Result<RecentModelReports, &'static str> {
    let graph: Option<Graph> = graph
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| "The scanner returned an unreadable monthly pricing graph.")?;
    recent_from_graph(windows, graph.as_ref(), day)
}

fn recent_from_graph(
    mut windows: RecentModelWindows,
    graph: Option<&Graph>,
    day: NaiveDate,
) -> Result<RecentModelReports, &'static str> {
    let dates = graph.iter().flat_map(|graph| &graph.contributions);
    let overview = overview_days(graph, history::window_start(day), day);
    let first = month_start(day);
    let matched_window = |window, bounds: Option<(NaiveDate, NaiveDate)>| {
        let (first, last) = bounds?;
        let graph_days = graph?
            .contributions
            .iter()
            .filter(|row| (first..=last).contains(&row.date));
        if graph_days
            .clone()
            .any(|row| !overview.contains_key(&row.date))
        {
            return None;
        }
        read_matched_model_report(window, graph_days, day).ok()
    };
    let ranges = EXTRA_MODEL_WINDOWS
        .into_iter()
        .filter_map(|(name, range)| {
            let window = windows.extra.remove(name)?;
            matched_window(window, range.bounds(day)).map(|report| (range, report))
        })
        .collect();
    let (today, today_matched) = read_model_report_with_coverage(
        windows.today,
        dates.clone().filter(|d| d.date == day),
        day,
    )?;
    let (month, month_matched) = read_model_report_with_coverage(
        windows.month,
        dates.filter(|d| first <= d.date && d.date <= day),
        day,
    )?;
    Ok(RecentModelReports {
        overview,
        today,
        month,
        graph_matched: today_matched == GraphCoverage::Matched
            && month_matched == GraphCoverage::Matched,
        ranges,
    })
}

#[derive(Clone)]
pub struct Config {
    pub scanner: PathBuf,
    pub cache: PathBuf,
    pub(crate) agent_archive: Option<Arc<AgentArchiveScope>>,
    pub(crate) tokscale_inputs: Arc<tokscale_inputs::Inputs>,
    pub home: PathBuf,
    pub scanner_home: PathBuf,
    pub codex_home: PathBuf,
    pub claude_home: PathBuf,
    pub cursor_cache: PathBuf,
    pub cursor_error: Option<&'static str>,
    pub antigravity_cache: PathBuf,
    pub antigravity_cache_ready: bool,
    pub amp_exports: PathBuf,
    pub(crate) amp_mirror: Arc<amp_cache::Mirror>,
    /// Tools whose usage is neither collected nor counted.
    pub untracked: BTreeSet<Tool>,
    pub codex_work: codex_work::Choice,
    pub(crate) codex_work_walk: Arc<codex_work::Walk>,
    pub(crate) whole_reports: Arc<WholeReports>,
    /// What was saved of the sessions that no log has any more.
    pub(crate) kept: Arc<kept::Archive>,
    /// The tools with usage that the last reports had in rows nobody can read.
    pub(crate) left_out: Arc<LeftOut>,
    pub scan_wsl: bool,
    pub(crate) wsl_sources: Arc<wsl::Sources>,
    pub extra_roots: BTreeMap<Tool, Vec<PathBuf>>,
    /// Reports leave out the titles of sessions while this is on.
    pub(crate) hide_titles: Arc<AtomicBool>,
    /// The sessions of Home are read only after new usage and while a state can change.
    pub(crate) calm_sessions: Arc<AtomicBool>,
    pub cadence: Cadence,
    pub auto_prices: bool,
    pub trend_interval: Duration,
    pub preserve_deleted: bool,
}

impl Config {
    pub(crate) fn default_tokscale_config(home: &std::path::Path) -> PathBuf {
        // Tokscale doesn't use the usual folder of macOS.
        if cfg!(target_os = "macos") {
            return home.join(".config/tokscale");
        }
        roaming_app_data()
            .unwrap_or_else(|| home.join(ROAMING_FOLDER))
            .join("tokscale")
    }

    pub(crate) fn hides_titles(&self) -> bool {
        self.hide_titles.load(Ordering::Relaxed)
    }

    pub(crate) fn tracks(&self, tool: Tool) -> bool {
        !self.untracked.contains(&tool)
    }

    fn cursor_ready(&self) -> bool {
        self.cursor_error.is_none() && self.cursor_conflict().is_ok_and(|conflict| !conflict)
    }

    pub(crate) fn uses_private_cursor_cache(&self) -> bool {
        let private = self.cache.join("cursor-cache");
        self.cursor_cache == private
            || (private.is_dir()
                && self
                    .cursor_cache
                    .canonicalize()
                    .is_ok_and(|source| private.canonicalize().is_ok_and(|path| path == source)))
    }

    pub(crate) fn cursor_conflict(&self) -> std::io::Result<bool> {
        let private = self.cache.join("cursor-cache");
        if !private.is_dir() || self.uses_private_cursor_cache() {
            return Ok(false);
        }
        source_paths::has_cursor_exports(private)
    }
    pub fn state_root(&self) -> PathBuf {
        if let Some(scope) = &self.agent_archive {
            return scope.state.clone();
        }
        self.cache.with_file_name("usage")
    }

    pub fn default_roots(&self) -> [(Tool, PathBuf); 4] {
        crate::scanner_report::transcript_roots(&self.codex_home, &self.claude_home)
    }

    pub fn roots(&self) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
        let running = wsl::RunningDistributions::default();
        self.roots_for(&running)
    }

    fn roots_for(
        &self,
        running: &wsl::RunningDistributions,
    ) -> impl Iterator<Item = (Tool, PathBuf)> + use<> {
        let recorded = self.codex_work_logs().map(|path| (Tool::Codex, path));
        let extras = self
            .scan_folders(running)
            .into_iter()
            .flat_map(|(tool, paths)| paths.into_iter().map(move |path| (tool, path)));
        self.default_roots()
            .into_iter()
            .chain(extras)
            .chain(recorded)
    }

    /// The configured folders, including those that might be temporarily unreachable.
    fn source_roots(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        let external = self
            .tokscale_inputs
            .user_folders(&self.cache, &wsl::RunningDistributions::default());
        self.default_roots()
            .into_iter()
            .chain(
                self.extra_roots
                    .iter()
                    .flat_map(|(&tool, paths)| paths.iter().cloned().map(move |path| (tool, path))),
            )
            .chain(
                external
                    .into_iter()
                    .flat_map(|(tool, paths)| paths.into_iter().map(move |path| (tool, path))),
            )
    }

    /// The recorded tasks of ChatGPT, once there are any.
    fn codex_work_logs(&self) -> Option<PathBuf> {
        let logs = codex_work::logs(self);
        (self.codex_work.show && logs.is_dir()).then_some(logs)
    }

    pub(crate) fn opencode_databases(&self) -> Vec<PathBuf> {
        source_paths::opencode_databases(&self.scanner_home, &Default::default())
    }

    pub(crate) fn antigravity_conversations(
        &self,
        running: &wsl::RunningDistributions,
    ) -> Vec<PathBuf> {
        source_paths::antigravity_conversations(&self.scanner_home, running)
    }

    fn scan_folders(&self, running: &wsl::RunningDistributions) -> BTreeMap<Tool, Vec<PathBuf>> {
        self.tokscale_inputs.folders(
            &self.cache,
            &self.extra_roots,
            &self.default_roots(),
            running,
        )
    }

    /// The app’s recorded tasks and a separate WSL scan use environment roots.
    fn scan_path_env(&self, wsl_paths: impl IntoIterator<Item = (Tool, PathBuf)>) -> String {
        let value = self
            .codex_work_logs()
            .filter(|path| path.to_str().is_some_and(|text| !text.contains(',')))
            .map_or_else(String::new, |path| format!("codex:{}", path.display()));
        scan_path_env(value, wsl_paths)
    }

    /// The folders that can come to hold the usage of another account.
    fn history_sources(&self) -> history::Sources {
        let cursor = self
            .cursor_error
            .is_none()
            .then(|| self.cursor_cache.to_string_lossy().into_owned());
        let antigravity = serde_json::to_string(&(
            self.scanner_home.to_string_lossy(),
            self.antigravity_cache_ready
                .then(|| self.antigravity_cache.to_string_lossy()),
        ))
        .expect("source paths encode as strings");
        let amp = serde_json::to_string(&(
            source_paths::amp_legacy(&self.scanner_home).to_string_lossy(),
            self.amp_exports.to_string_lossy(),
        ))
        .expect("source paths encode as strings");
        history::Sources {
            cursor,
            antigravity: Some(antigravity),
            amp: Some(amp),
            untracked: self.untracked.clone(),
            ..Default::default()
        }
    }

    fn source_key(&self) -> String {
        let external = self
            .tokscale_inputs
            .user_folders(&self.cache, &wsl::RunningDistributions::default());
        let paths: Vec<_> = self
            .default_roots()
            .into_iter()
            .map(|(_, path)| path)
            .chain([self.home.clone(), self.cache.clone()])
            .chain((self.scanner_home != self.home).then(|| self.scanner_home.clone()))
            .map(|path| path_units(&path))
            .collect();
        if !external.is_empty() {
            serde_json::to_string(&(paths, &self.extra_roots, self.scan_wsl, external))
                .expect("configured source paths are UTF-8")
        } else if self.scan_wsl {
            serde_json::to_string(&(paths, &self.extra_roots, "wsl"))
                .expect("configured source paths are UTF-8")
        } else if self.extra_roots.is_empty() {
            // Keep the existing archive and Today cache when no roots were added.
            serde_json::to_string(&paths).expect("source paths encode as integers")
        } else {
            serde_json::to_string(&(paths, &self.extra_roots))
                .expect("configured source paths are UTF-8")
        }
    }
}

#[cfg(any(test, desktop))]
impl Config {
    #[cfg(test)]
    pub(crate) fn fixture(root: &Path) -> Self {
        Self::isolated(
            root.join("scanner"),
            root.join("tokscale"),
            root.join("home"),
        )
    }

    #[cfg(any(windows, test))]
    fn isolated(scanner: PathBuf, cache: PathBuf, home: PathBuf) -> Self {
        Self {
            scanner,
            codex_home: home.join(".codex"),
            claude_home: home.join(".claude"),
            cursor_cache: cache.with_file_name("cursor-cache"),
            antigravity_cache: cache.with_file_name("antigravity-cache"),
            amp_exports: cache.with_file_name("amp-cache"),
            cache,
            agent_archive: None,
            scanner_home: home.clone(),
            cursor_error: None,
            antigravity_cache_ready: false,
            amp_mirror: Default::default(),
            home,
            untracked: [Tool::CatPaw].into(),
            codex_work: Default::default(),
            codex_work_walk: Default::default(),
            whole_reports: Default::default(),
            kept: Default::default(),
            tokscale_inputs: Default::default(),
            left_out: Default::default(),
            scan_wsl: false,
            wsl_sources: Default::default(),
            extra_roots: BTreeMap::new(),
            hide_titles: Default::default(),
            calm_sessions: Default::default(),
            cadence: Default::default(),
            auto_prices: false,
            trend_interval: Duration::from_secs(900),
            preserve_deleted: true,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
struct Calendar {
    day: NaiveDate,
    zone: String,
}

impl Calendar {
    fn read() -> Result<Self, &'static str> {
        let zone = iana_time_zone::get_timezone()
            .map_err(|_| "Could not determine the local time zone.")?;
        Ok(Self {
            day: Local::now().date_naive(),
            zone,
        })
    }
}

fn scan_path_env(mut value: String, paths: impl IntoIterator<Item = (Tool, PathBuf)>) -> String {
    // Win32 environment variable values have a 32,767-character limit.
    if value.encode_utf16().count() >= 32_767 {
        value.clear();
    }
    let mut units = value.encode_utf16().count();
    for (tool, path) in paths {
        if path.to_str().is_none_or(|text| text.contains(',')) {
            continue;
        }
        let entry = format!("{}:{}", wsl::folder_client(tool), path.display());
        let added = entry.encode_utf16().count() + usize::from(!value.is_empty());
        if units + added >= 32_767 {
            break;
        }
        if !value.is_empty() {
            value.push(',');
        }
        value.push_str(&entry);
        units += added;
    }
    value
}

#[cfg(windows)]
#[derive(Default)]
pub(crate) struct AgentWsl(wsl::Sources);

#[cfg(windows)]
pub(crate) struct AgentWslInput {
    pub(crate) folders: String,
    pub(crate) copies: Vec<(PathBuf, String)>,
    // Keeps the staged usage alive for the entire set of scanner calls.
    _roots: wsl::Roots,
}

#[cfg(windows)]
impl AgentWslInput {
    pub(crate) fn same_report(base: &serde_json::Value, copy: &serde_json::Value) -> bool {
        wsl::same_report(base, copy)
    }

    pub(crate) fn merge(report: &mut serde_json::Value, copied: serde_json::Value) {
        wsl::merge_scanner_reports(report, copied);
    }
}

#[cfg(windows)]
impl AgentWsl {
    pub(crate) fn inputs(
        &self,
        cache: &Path,
        clients: &[crate::scanner_report::ScannerClient],
    ) -> AgentWslInput {
        let now = Instant::now();
        let roots = self
            .0
            .read(cache, &|| now.elapsed() >= Duration::from_secs(12));
        let paths = roots
            .scan_paths()
            .filter(|(tool, _)| clients.iter().any(|client| client.tool == *tool));
        AgentWslInput {
            folders: scan_path_env(String::new(), paths),
            copies: roots.agent_copies(clients),
            _roots: roots,
        }
    }
}

pub(crate) struct AgentArchiveScope {
    clients: Vec<crate::scanner_report::ScannerClient>,
    environment: Vec<(&'static str, OsString)>,
    state: PathBuf,
}

impl AgentArchiveScope {
    fn clients_for(&self, includes: impl Fn(Tool) -> bool) -> String {
        self.clients
            .iter()
            .filter(|client| includes(client.tool))
            .map(|client| client.id)
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[cfg(any(windows, all(desktop, test)))]
pub(crate) struct AgentArchive(Config);

#[cfg(any(windows, all(desktop, test)))]
impl AgentArchive {
    pub(crate) fn open(
        scanner: PathBuf,
        cache: PathBuf,
        home: PathBuf,
        scan_wsl: bool,
        clients: Vec<crate::scanner_report::ScannerClient>,
        environment: Vec<(&'static str, OsString)>,
    ) -> Self {
        use sha2::{Digest, Sha256};
        let source = |key: &str| {
            environment
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| PathBuf::from(value))
                .filter(|path| path.is_absolute())
        };
        let mut config = Config::isolated(scanner, cache, home);
        config.untracked = Tool::ALL
            .into_iter()
            .filter(|tool| !clients.iter().any(|client| client.tool == *tool))
            .collect();
        config.scan_wsl = scan_wsl;
        config.cursor_cache = config.cache.join("cursor-cache");
        config.antigravity_cache_ready = config.tracks(Tool::Antigravity);
        config.hide_titles.store(true, Ordering::Relaxed);
        if let Some(home) = source("CODEX_HOME") {
            config.codex_home = home;
        }
        if let Some(home) = source("CLAUDE_CONFIG_DIR") {
            config.claude_home = home;
        }
        let mut scope: Vec<_> = clients.iter().map(|client| client.id).collect();
        scope.sort_unstable();
        let key = format!("{:x}", Sha256::digest(scope.join(",").as_bytes()));
        let state = config.cache.with_file_name("session-archive").join(key);
        config.agent_archive = Some(Arc::new(AgentArchiveScope {
            clients,
            environment,
            state,
        }));
        config.kept.open(&config);
        Self(config)
    }

    pub(crate) fn refresh(&self) -> Result<(), &'static str> {
        let calendar = Calendar::read()?;
        let before = Instant::now();
        self.0.kept.update(
            &self.0,
            &calendar.zone,
            || before.elapsed() >= Duration::from_secs(60),
            || false,
            None,
        )
    }

    pub(crate) fn read(&self, arguments: Vec<OsString>) -> Result<Vec<u8>, &'static str> {
        let mut scanner = Command::new(&self.0.scanner);
        let mut arguments = arguments.into_iter();
        while let Some(arg) = arguments.next() {
            if arg == "--client" {
                let _ = arguments.next();
            } else {
                scanner.arg(arg);
            }
        }
        let started = Instant::now();
        let cancelled = || started.elapsed() >= Duration::from_secs(60);
        let by_session = scanner
            .get_args()
            .any(|arg| arg == SESSION_GROUP || arg == SESSION_WORKSPACE_GROUP);
        if !by_session {
            return scan_with_sources(&self.0, scanner, cancelled);
        }
        let check = |report: &Report| report.error.is_none() && !report.partial();
        let unfinished = "The scanner could not finish this report.";
        let encoded = if scanner.get_args().any(|arg| arg == "--window") {
            let batch: WindowBatch<Report> =
                read_with_sources(&self.0, scanner, REPORT_LIMIT, read_json, cancelled)?
                    .map_err(|_| UNREADABLE_OUTPUT)?;
            if batch.error.is_some() || !batch.windows.values().all(check) {
                return Err(unfinished);
            }
            serde_json::to_vec(&serde_json::json!({
                "schemaVersion": batch.schema_version,
                "windows": batch.windows,
            }))
        } else {
            let report: Report =
                read_with_sources(&self.0, scanner, REPORT_LIMIT, read_json, cancelled)?
                    .map_err(|_| UNREADABLE_OUTPUT)?;
            if !check(&report) {
                return Err(unfinished);
            }
            serde_json::to_vec(&report)
        };
        encoded.map_err(|_| UNREADABLE_OUTPUT)
    }
}

#[cfg(test)]
fn scan_today(
    config: &Config,
    calendar: &Calendar,
    stopping: &AtomicBool,
    live_rate: bool,
    cold_start: bool,
) -> Result<TodayScan, &'static str> {
    scan_today_while(config, calendar, stopping, live_rate, cold_start, || ())
        .map(|(today, _)| today)
}

/// `meanwhile` is called again and again while the scanner works.
fn scan_today_while(
    config: &Config,
    calendar: &Calendar,
    stopping: &AtomicBool,
    live_rate: bool,
    cold_start: bool,
    meanwhile: impl Fn(),
) -> Result<(TodayScan, Report), &'static str> {
    let date = calendar.day.to_string();
    let arguments = ["--since", &date, "--until", &date];
    let mut command = report_command(config, &calendar.zone, SESSION_GROUP, arguments);
    let processors = thread::available_parallelism().map_or(1, usize::from);
    limit_threads(&mut command, processors, cold_start, |name| {
        std::env::var_os(name)
    });
    let stopped = || {
        meanwhile();
        stopping.load(Ordering::Relaxed)
    };
    let report: Report = read_with_sources(config, command, REPORT_LIMIT, read_json, stopped)?
        .map_err(|_| "The scanner returned an unreadable report.")?;
    let today = read_today(report.clone(), calendar.day, live_rate)?;
    Ok((today, report))
}

/// When the list of sessions looks at their logs. Whether a session works is written there long
/// before a scan has counted its usage.
#[derive(Default)]
struct HomePace {
    /// How many changes it knows.
    seen: u64,
    due: Option<Instant>,
    last: Option<Instant>,
}

impl HomePace {
    /// Takes note of the changes so far. Returns when to look, if there is something new.
    fn note(&mut self, changes: u64, now: Instant) -> Option<Instant> {
        if std::mem::replace(&mut self.seen, changes) != changes {
            let rested = self.last.map_or(now, |last| last + HOME_SPACING);
            self.due.get_or_insert(rested.max(now + HOME_SOON));
        }
        self.due
    }

    fn is_due(&mut self, changes: u64, now: Instant) -> bool {
        self.note(changes, now).is_some_and(|due| now >= due)
    }

    fn looked(&mut self, now: Instant) {
        (self.due, self.last) = (None, Some(now));
    }
}

/// What the list of sessions on Home needs for a look at their logs.
struct HomeLook<'a> {
    config: &'a Config,
    agents: &'a agent_sources::AgentRoots,
    home: &'a mut HomeSessions,
    titles: &'a mut TitleCache,
    project_roots: &'a mut ProjectRoots,
}

impl HomeLook<'_> {
    fn rows(&mut self, limit: u8, cancelled: impl Fn() -> bool) -> Option<SessionPreviews> {
        let running = wsl::RunningDistributions::default();
        let projects = |sessions, deadline| {
            let cancelled = || cancelled() || Instant::now() >= deadline;
            Projects::of_sessions(
                sessions,
                self.config,
                self.agents,
                self.titles,
                self.project_roots,
                &running,
                &cancelled,
            )
        };
        let limit = usize::from(limit);
        let rows = (self.home).update(
            self.config,
            Utc::now(),
            limit,
            &running,
            projects,
            &cancelled,
        )?;
        self.home.published(&rows);
        Some(rows)
    }
}

fn scan_tool_today(
    config: &Config,
    calendar: &Calendar,
    tool: Tool,
    stopping: &AtomicBool,
    manual: bool,
) -> Result<TodayScan, &'static str> {
    let mut scope = config.clone();
    scope
        .untracked
        .extend(Tool::ALL.into_iter().filter(|&other| other != tool));
    if manual {
        scope.left_out = Default::default();
    }
    let clients = scanner_clients(&scope, scope.cursor_ready());
    if clients.is_empty() {
        return Err("The scan could not verify this tool's usage.");
    }
    let day = calendar.day.to_string();
    let command = report_command(
        &scope,
        &calendar.zone,
        SESSION_GROUP,
        ["--since", &day, "--until", &day],
    );
    let stopped = || stopping.load(Ordering::Relaxed);
    let mut report: Report = read_live_mode(
        &scope,
        command,
        REPORT_LIMIT,
        read_json,
        stopped,
        ScanMode::Isolated,
    )?
    .map_err(|_| "The scanner returned an unreadable report.")?;
    if report.partial() || !agent_report_in_scope(&report.outline(), &clients) {
        return Err("The scan could not verify this tool's usage.");
    }
    kept::complete_today_tool(config, calendar, tool, &mut report, &stopped)?;
    read_today(report, calendar.day, false)
}

fn scan_sessions(
    config: &Config,
    calendar: &Calendar,
    store: &Store,
    titles: &mut TitleCache,
    agents: &agent_sources::AgentRoots,
    project_roots: &mut ProjectRoots,
    cancelled: impl Fn() -> bool,
) -> Result<SessionIndex, &'static str> {
    // One scan reports every range the list can show.
    let ranges = BASE_MODEL_WINDOWS
        .into_iter()
        .chain(EXTRA_MODEL_WINDOWS)
        .filter_map(|(name, range)| Some((name, range, range.bounds(calendar.day)?)));
    let windows = ranges
        .clone()
        .map(|(name, _, (first, last))| format!("{name}:{first}:{last}"))
        .chain(["all::".to_owned()])
        .flat_map(|window| ["--window".to_owned(), window]);
    let command = report_command(config, &calendar.zone, SESSION_WORKSPACE_GROUP, windows);
    let batch: WindowBatch<Report> =
        read_with_sources(config, command, SESSION_REPORT_LIMIT, read_json, &cancelled)?
            .map_err(|_| "The scanner returned unreadable session history.")?;
    let mut windows = batch.windows;
    let report = windows
        .remove("all")
        .filter(|_| batch.schema_version == 1)
        .ok_or("The scanner did not return session history.")?;
    let projects = Projects::read(&report, config, agents, titles, project_roots, &cancelled);
    let mut snapshot = read_usage(report, calendar.day, Some(&projects), None)?;
    let ranges = ranges
        .map(|(name, range, _)| {
            let report = windows
                .remove(name)
                .ok_or("The scanner did not return every session range.")?;
            let mut usage = read_usage(report, calendar.day, Some(&projects), None)?;
            if range.only_tracked() {
                usage.sessions.retain(|row| config.tracks(row.tool));
            }
            Ok((range, usage.sessions))
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    let mut catalog = titles.scan(
        config,
        session_source_roots(config, agents, &cancelled),
        &snapshot.sessions,
        &cancelled,
    );
    transcripts::append_reasonix_sessions(
        config,
        &mut snapshot.sessions,
        &mut catalog.sources,
        &cancelled,
    );
    let retained = store.retained_sessions(calendar.day, &snapshot.sessions, &cancelled);
    let mut retained_titles = titles.scan_detail_titles(
        config,
        &mut catalog,
        retained
            .rows
            .iter()
            .filter(|row| row.tool == Tool::Codex)
            .map(|row| row.id.as_str()),
        &cancelled,
    );
    let hidden = config.hides_titles();
    if hidden {
        remove_titles(&mut snapshot.sessions, &mut catalog.sources);
        remove_titles(&mut [], &mut retained_titles);
    }
    let mut index = SessionIndex::new(snapshot.sessions, catalog.sources);
    index.add_ranges(calendar.day, ranges);
    index.add_retained(retained, retained_titles);
    index.more_titles = catalog.more_titles;
    if hidden {
        index
            .rows
            .iter_mut()
            .for_each(|row| row.title_hidden = true);
    }
    Ok(index)
}

fn remove_titles(sessions: &mut [Session], sources: &mut transcripts::Sources) {
    for session in sessions {
        session.metadata.title = None;
    }
    for source in sources.values_mut() {
        source.title = None;
    }
}

fn session_source_roots<'a>(
    config: &'a Config,
    agents: &'a agent_sources::AgentRoots,
    cancelled: &impl Fn() -> bool,
) -> impl Iterator<Item = (Tool, PathBuf)> + 'a {
    let wsl = if config.scan_wsl {
        config.wsl_sources.read(&config.cache, cancelled)
    } else {
        wsl::Roots::default()
    };
    config
        .roots()
        .chain(wsl.title_roots())
        .chain(agents.transcripts.iter().cloned())
        .chain(source_paths::buddy_roots(&config.scanner_home))
}

fn read_projects(
    report: &Report,
    folders: &Projects,
    day: NaiveDate,
    range: ProjectRange,
) -> Result<ProjectReport, &'static str> {
    if report.group_by != SESSION_WORKSPACE_GROUP {
        return Err("The scanner did not return project usage.");
    }
    let mut projects = BTreeMap::new();
    let mut totals = empty_tool_counts::<u128>();
    for row in &report.entries {
        let tool = row.client.tool;
        let tokens = row.tokens()?;
        totals[tool.index()] += u128::from(tokens.total());
        let folder = folders.of(
            row.workspace_key.as_deref(),
            tool,
            row.session_id.as_deref(),
        );
        // Folders with one name are one project, as in the lists of several devices.
        let name = folder.map(|folder| crate::hub::projects::shared_key(&folder.label));
        let project = projects.entry(name.clone()).or_insert_with(|| {
            let name = folder.map_or("Unassigned", |folder| &folder.label);
            Project::new(folder.map(|folder| folder.path.clone()), name.to_owned())
        });
        if let Some(folder) = folder
            && project.key.as_ref() != Some(&folder.path)
        {
            project.key = name;
            if folder.label < project.name {
                project.name.clone_from(&folder.label);
            }
        }
        project.add(
            tool,
            tool.local_model(row.model.clone()),
            row.session_id.clone().filter(|_| tool != Tool::Reasonix),
            tokens,
        )?;
        project.cost.record(tool, row.cost, tokens.total());
    }
    let mut rows: Vec<_> = projects.into_values().collect();
    rows.sort_by_key(|project| std::cmp::Reverse(project.tokens.total()));
    Ok(ProjectReport::new(day, range, rows, totals))
}

fn scan_projects(
    config: &Config,
    calendar: &Calendar,
    range: ProjectRange,
    titles: &mut TitleCache,
    agents: &agent_sources::AgentRoots,
    project_roots: &mut ProjectRoots,
    cancelled: impl Fn() -> bool,
) -> Result<ProjectReport, &'static str> {
    let report = project_entries(config, calendar, range, &cancelled)?;
    let folders = Projects::read(&report, config, agents, titles, project_roots, &cancelled);
    read_projects(&report, &folders, calendar.day, range)
}

fn project_entries(
    config: &Config,
    calendar: &Calendar,
    range: ProjectRange,
    cancelled: impl Fn() -> bool,
) -> Result<Report, &'static str> {
    let arguments = range.bounds(calendar.day).map(|(start, until)| {
        [
            "--since".into(),
            start.to_string(),
            "--until".into(),
            until.to_string(),
        ]
    });
    let arguments = arguments.into_iter().flatten();
    let command = report_command(config, &calendar.zone, SESSION_WORKSPACE_GROUP, arguments);
    let mut report: Report =
        read_with_sources(config, command, REPORT_LIMIT, read_json, cancelled)?
            .map_err(|_| "The scanner returned unreadable project usage.")?;
    if range.only_tracked() {
        report.entries.retain(|row| config.tracks(row.client.tool));
        report.sessions.retain(|row| config.tracks(row.client.tool));
    }
    Ok(report)
}

fn complete_history(report: &Report) -> Result<(), &'static str> {
    if report.error.is_some() || report.partial() {
        return Err("The scanner did not return complete history.");
    }
    Ok(())
}

/// One recent raw daily batch for the rolling history and Activity reads. Retained usage is
/// reconciled again for each consumer, so a retained result never feeds back into the archive.
#[derive(Default)]
struct DailyReports(Option<DailyReport>);

type DailyRevision = (u64, u64, tokscale_inputs::PriceStamp);
type DailyReuse<'a> = (&'a mut DailyReports, &'a dyn Fn() -> Option<DailyRevision>);

#[derive(Default)]
struct ScanReuse {
    daily: DailyReports,
    archive: Option<PreparedArchive>,
}

struct PreparedArchive {
    windows: kept::PreparedWindows,
    revision: DailyRevision,
    read_at: Instant,
    calendar: Calendar,
}

impl PreparedArchive {
    fn current(&self, revision: Option<DailyRevision>, calendar: &Calendar) -> bool {
        revision == Some(self.revision)
            && self.read_at.elapsed() < REUSE_WINDOW
            && self.calendar == *calendar
    }
}

struct DailyReport {
    revision: DailyRevision,
    read_at: Instant,
    dates: Vec<NaiveDate>,
    zone: String,
    clients: String,
    raw: Vec<u8>,
}

impl DailyReports {
    fn take(
        &mut self,
        revision: DailyRevision,
        dates: &[NaiveDate],
        zone: &str,
        clients: &str,
    ) -> Option<(Vec<NaiveDate>, Vec<u8>)> {
        let held = self.0.take()?;
        (held.revision == revision
            && held.read_at.elapsed() < REUSE_WINDOW
            && dates.iter().all(|day| held.dates.contains(day))
            && held.zone == zone
            && held.clients == clients)
            .then_some((held.dates, held.raw))
    }
}

/// Reads the days since `first`, after those `earlier` ones.
fn scan_history(
    config: &Config,
    calendar: &Calendar,
    earlier: Vec<NaiveDate>,
    first: NaiveDate,
    reuse: Option<DailyReuse<'_>>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Snapshot>, &'static str> {
    let days = first.iter_days().take_while(|day| *day < calendar.day);
    let dates: Vec<_> = earlier.into_iter().chain(days).collect();
    let arguments = day_windows(&dates);
    let zone = &calendar.zone;
    let command = report_command(config, zone, SESSION_GROUP, arguments);
    let unreadable = |_| "The scanner returned an unreadable history report.";
    let mut batch: WindowBatch<Report> = if let Some((cache, current, revision)) =
        reuse.and_then(|(cache, current)| Some((cache, current, current()?)))
    {
        let started = Instant::now();
        let clients = scanner_clients(config, config.cursor_ready());
        let held = cache.take(revision, &dates, zone, &clients);
        let held = held.filter(|_| current() == Some(revision) && !cancelled());
        let (raw, earlier) = match held {
            Some((earlier, raw)) => (raw, Some(earlier)),
            None => (
                read_live(
                    config,
                    retry_command(&command),
                    REPORT_LIMIT,
                    read_bytes,
                    &cancelled,
                )?
                .map_err(|_| UNREADABLE_OUTPUT)?,
                None,
            ),
        };
        let mut batch = serde_json::from_slice::<WindowBatch<Report>>(&raw);
        if let (Some(earlier), Ok(batch)) = (&earlier, &mut batch) {
            keep_days(batch, earlier, &dates);
        }
        if earlier.is_none()
            && raw.len() <= 16 * 1024 * 1024
            && batch.as_ref().is_ok_and(|batch| {
                batch.schema_version == 1
                    && batch.error.is_none()
                    && batch.windows.len() == dates.len()
                    && dates.iter().enumerate().all(|(index, _)| {
                        batch
                            .windows
                            .get(&format!("d{index}"))
                            .is_some_and(|report| complete_history(report).is_ok())
                    })
            })
            && current() == Some(revision)
            && scanner_clients(config, config.cursor_ready()) == clients
            && !cancelled()
        {
            cache.0 = Some(DailyReport {
                revision,
                read_at: started,
                dates: dates.clone(),
                zone: zone.clone(),
                clients,
                raw,
            });
        }
        kept::complete_raw(config, &command, started, &mut batch, &cancelled, None)?;
        batch.map_err(unreadable)?
    } else {
        read_with_sources(config, command, REPORT_LIMIT, read_json, cancelled)?
            .map_err(unreadable)?
    };
    if batch.windows.len() != dates.len() {
        return Err("The scanner did not return all history dates.");
    }
    read_days(&mut batch, dates, None)
}

/// Leaves these days of a report about more of them, under the names of [`day_windows`].
fn keep_days<T>(batch: &mut WindowBatch<T>, earlier: &[NaiveDate], dates: &[NaiveDate]) {
    let mut all = std::mem::take(&mut batch.windows);
    let place = |day| earlier.iter().position(|own| own == day);
    let days = dates.iter().enumerate().filter_map(|(index, day)| {
        let report = all.remove(&format!("d{}", place(day)?))?;
        Some((format!("d{index}"), report))
    });
    batch.windows = days.collect();
}

fn day_windows(dates: &[NaiveDate]) -> impl Iterator<Item = String> {
    let windows = dates.iter().enumerate();
    windows.flat_map(|(i, day)| ["--window".to_owned(), format!("d{i}:{day}:{day}")])
}

fn read_days(
    batch: &mut WindowBatch<Report>,
    dates: Vec<NaiveDate>,
    projects: Option<&Projects>,
) -> Result<Vec<Snapshot>, &'static str> {
    if batch.schema_version != 1 {
        return Err("The scanner did not return all history dates.");
    }
    dates
        .into_iter()
        .enumerate()
        .map(|(i, day)| {
            let report = batch
                .windows
                .remove(&format!("d{i}"))
                .ok_or("A history date is missing from the report.")?;
            complete_history(&report)?;
            read_usage(report, day, projects, None)
        })
        .collect()
}

/// What a Hub is sent about sessions.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
#[repr(u8)]
pub(crate) enum SessionSharing {
    #[default]
    Off,
    Usage,
    /// With the names of the projects.
    Projects,
}

impl SessionSharing {
    fn read(value: &AtomicU8) -> Self {
        match value.load(Ordering::Relaxed) {
            0 => Self::Off,
            1 => Self::Usage,
            _ => Self::Projects,
        }
    }
}

/// The days of [`scan_history`] with the prices and the projects of their sessions, then today
/// and, with projects, the projects of all time.
struct SharedScan {
    days: Vec<Snapshot>,
    today: Snapshot,
    projects: Option<crate::hub::projects::ProjectReport>,
}

struct ProjectReader<'a> {
    agents: &'a agent_sources::AgentRoots,
    titles: &'a mut TitleCache,
    roots: &'a mut ProjectRoots,
}

fn scan_shared_history(
    config: &Config,
    calendar: &Calendar,
    earlier: Vec<NaiveDate>,
    first: NaiveDate,
    reader: Option<ProjectReader<'_>>,
    cancelled: impl Fn() -> bool,
) -> Result<SharedScan, &'static str> {
    let days = first.iter_days().take_while(|day| *day <= calendar.day);
    let dates: Vec<_> = earlier.into_iter().chain(days).collect();
    let everything: &[&str] = match reader {
        Some(_) => &["--window", "all::"],
        None => &[],
    };
    let everything = everything.iter().map(|&word| word.to_owned());
    let windows = day_windows(&dates).chain(everything);
    let command = report_command(config, &calendar.zone, SESSION_WORKSPACE_GROUP, windows);
    let mut batch: WindowBatch<Report> =
        read_with_sources(config, command, SESSION_REPORT_LIMIT, read_json, &cancelled)?
            .map_err(|_| "The scanner returned an unreadable history report.")?;
    let mut folders = Projects::default();
    let mut projects = None;
    if let Some(reader) = reader {
        let report = batch
            .windows
            .remove("all")
            .ok_or("The scanner did not return project usage.")?;
        complete_history(&report)?;
        let ProjectReader {
            agents,
            titles,
            roots,
        } = reader;
        folders = Projects::read(&report, config, agents, titles, roots, &cancelled);
        let report = read_projects(&report, &folders, calendar.day, ProjectRange::AllTime)?;
        projects = Some(crate::hub::projects::ProjectReport::of_computer(&report));
    }
    let mut days = read_days(&mut batch, dates, Some(&folders))?;
    let today = days.pop().ok_or("The scanner did not return today.")?;
    Ok(SharedScan {
        days,
        today,
        projects,
    })
}

fn run_report(
    config: &Config,
    zone: &str,
    group: &str,
    arguments: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let command = report_command(config, zone, group, arguments);
    scan_with_sources(config, command, cancelled)
}

fn report_command(
    config: &Config,
    zone: &str,
    group: &str,
    arguments: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Command {
    let common = [
        "--offline",
        "--bucket-timezone",
        zone,
        "--json",
        "--group-by",
        group,
        "--no-spinner",
    ];
    let mut command = Command::new(&config.scanner);
    command.args(common).args(arguments);
    command
}

fn scan_lifetime(
    config: &Config,
    calendar: &Calendar,
    cancelled: impl Fn() -> bool,
) -> Result<LifetimeReport, &'static str> {
    let report = run_report(
        config,
        &calendar.zone,
        "client,model",
        std::iter::empty::<&str>(),
        &cancelled,
    )?;
    let graph = scan_model_graph(config, graph_command(config, &calendar.zone), cancelled)?;
    parse_lifetime(&report, graph.as_deref(), calendar.day)
}

fn scan_recent_models(
    config: &Config,
    calendar: &Calendar,
    cancelled: impl Fn() -> bool,
) -> Result<RecentModelReports, &'static str> {
    let read = |extra| {
        let bytes = run_report(
            config,
            &calendar.zone,
            "client,model",
            recent_model_arguments(calendar.day, extra),
            &cancelled,
        )?;
        decode_recent_model_windows(&bytes)
    };
    let windows = read(true).or_else(|error| if cancelled() { Err(error) } else { read(false) })?;
    let mut graph = graph_command(config, &calendar.zone);
    graph.args([
        "--since",
        &history::window_start(calendar.day).to_string(),
        "--until",
        &calendar.day.to_string(),
    ]);
    let graph = scan_model_graph(config, graph, cancelled)?;
    let mut reports = parse_recent_models(windows, graph.as_deref(), calendar.day)?;
    keep_tracked_ranges(config, &mut reports);
    Ok(reports)
}

fn recent_model_arguments(day: NaiveDate, extra: bool) -> impl Iterator<Item = String> {
    BASE_MODEL_WINDOWS
        .into_iter()
        .chain(EXTRA_MODEL_WINDOWS.into_iter().filter(move |_| extra))
        .filter_map(move |(name, range)| {
            let (first, last) = range.bounds(day)?;
            (first <= last).then(|| format!("{name}:{first}:{last}"))
        })
        .flat_map(|window| ["--window".to_owned(), window])
}

fn keep_tracked_ranges(config: &Config, recent: &mut RecentModelReports) {
    for (_, report) in &mut recent.ranges {
        report.tools.retain(|&tool, _| config.tracks(tool));
        report.models.retain(|&tool, _| config.tracks(tool));
    }
}

struct PairedModels {
    recent: RecentModelReports,
    lifetime: LifetimeReport,
    prepared: Option<kept::PreparedWindows>,
}

/// When both model reads are already due, their daily windows and the full graph can travel together.
fn scan_model_pair(
    config: &Config,
    calendar: &Calendar,
    archive_prices: Option<tokscale_inputs::PriceStamp>,
    cancelled: impl Fn() -> bool,
) -> Option<PairedModels> {
    let arguments =
        recent_model_arguments(calendar.day, true).chain(["--window".into(), "all::".into()]);
    let (report, mut prepared) = if let Some(prices) = archive_prices {
        let (report, prepared) =
            kept::read_paired_models(config, calendar, arguments, prices, &cancelled).ok()?;
        (report, Some(prepared))
    } else {
        (
            run_report(
                config,
                &calendar.zone,
                "client,model",
                arguments,
                &cancelled,
            )
            .ok()?,
            None,
        )
    };
    let graph = match &mut prepared {
        Some(prepared) => {
            kept::read_paired_graph(config, &calendar.zone, prepared, &cancelled).ok()?
        }
        None => {
            scan_model_graph(config, graph_command(config, &calendar.zone), &cancelled).ok()??
        }
    };
    let (mut recent, lifetime) = parse_model_pair(&report, &graph, calendar.day)?;
    keep_tracked_ranges(config, &mut recent);
    (!cancelled()).then_some(PairedModels {
        recent,
        lifetime,
        prepared,
    })
}

fn parse_model_pair(
    report: &[u8],
    graph: &[u8],
    day: NaiveDate,
) -> Option<(RecentModelReports, LifetimeReport)> {
    let mut batch: WindowBatch<ScannerModelReport> = serde_json::from_slice(report).ok()?;
    if batch.error.is_some() {
        return None;
    }
    let lifetime = batch.windows.remove("all")?;
    let recent = recent_model_windows(batch).ok()?;
    let graph: Graph = serde_json::from_slice(graph).ok()?;
    let recent = recent_from_graph(recent, Some(&graph), day).ok()?;
    let lifetime = lifetime_from_graph(lifetime, Some(&graph), day).ok()?;
    // Keep the regular scans as the fallback when only part of the shared work is ready.
    (recent.graph_matched && lifetime.today.is_some()).then_some((recent, lifetime))
}

fn scan_model_trends(
    config: &Config,
    calendar: &Calendar,
    first: NaiveDate,
    include_pricing: bool,
    cancelled: impl Fn() -> bool,
) -> Result<ModelTrends, &'static str> {
    let mut graph = graph_command(config, &calendar.zone);
    graph.args([
        "--since",
        &first.to_string(),
        "--until",
        &calendar.day.to_string(),
    ]);
    let bytes = scan_with_sources(config, graph, &cancelled)?;
    let graph: Graph = serde_json::from_slice(&bytes)
        .map_err(|_| "The scanner returned unreadable model trends.")?;
    let (pricing, pricing_error) = match include_pricing
        .then(|| daily_model_prices(config, calendar, first, &graph, &cancelled))
    {
        Some(Ok(prices)) => (Some(prices), None),
        Some(Err(error)) => (None, Some(error)),
        None => (None, None),
    };
    let mut days = BTreeMap::<_, DailyModels>::new();
    for day in graph.contributions {
        if !(first..=calendar.day).contains(&day.date) {
            continue;
        }
        for row in day.clients {
            let tool = row.client.tool;
            let tokens = row.tokens.counts(tool)?.total();
            if tokens > 0 {
                let sum = days
                    .entry(day.date)
                    .or_default()
                    .entry(tool)
                    .or_default()
                    .entry(tool.shared_model(&row.model_id).into_owned())
                    .or_default();
                *sum = sum
                    .checked_add(tokens)
                    .ok_or("The model token total is too large.")?;
            }
        }
    }
    Ok(ModelTrends {
        first,
        through: calendar.day,
        days,
        pricing,
        pricing_error,
    })
}

fn daily_model_prices(
    config: &Config,
    calendar: &Calendar,
    first: NaiveDate,
    graph: &Graph,
    cancelled: impl Fn() -> bool,
) -> Result<BTreeMap<NaiveDate, ModelReport>, &'static str> {
    let dates: Vec<_> = first
        .iter_days()
        .take_while(|day| *day <= calendar.day)
        .collect();
    let args = dates
        .iter()
        .enumerate()
        .flat_map(|(i, day)| ["--window".to_owned(), format!("d{i}:{day}:{day}")]);
    let bytes = run_report(config, &calendar.zone, "client,model", args, &cancelled)?;
    parse_daily_model_prices(&bytes, graph, &dates, cancelled)
}

fn parse_daily_model_prices(
    bytes: &[u8],
    graph: &Graph,
    dates: &[NaiveDate],
    cancelled: impl Fn() -> bool,
) -> Result<BTreeMap<NaiveDate, ModelReport>, &'static str> {
    let mut batch: WindowBatch<ScannerModelReport> = serde_json::from_slice(bytes)
        .map_err(|_| "The scanner returned unreadable daily cost totals.")?;
    if batch.schema_version != 1 || dates.len() != batch.windows.len() {
        return Err("The scanner did not return all daily cost totals.");
    }
    let mut contributors = BTreeMap::<_, Vec<_>>::new();
    for bucket in &graph.contributions {
        contributors.entry(bucket.date).or_default().push(bucket);
    }
    dates
        .iter()
        .enumerate()
        .map(|(i, &day)| {
            if cancelled() {
                return Err("Daily cost check stopped.");
            }
            let report = batch
                .windows
                .remove(&format!("d{i}"))
                .ok_or("A daily cost date is missing from the scanner report.")?;
            let entries = contributors.get(&day).into_iter().flatten().copied();
            let priced = read_model_report(report, entries, day)?;
            Ok((day, priced))
        })
        .collect()
}

fn graph_command(config: &Config, zone: &str) -> Command {
    let mut graph = Command::new(&config.scanner);
    graph.args([
        "graph",
        "--offline",
        "--bucket-timezone",
        zone,
        "--no-spinner",
    ]);
    graph
}

fn scan_model_graph(
    config: &Config,
    graph: Command,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    if cancelled() {
        return Err("Model scan interrupted.");
    }
    // A missing graph still leaves verifiable token counts for the base windows.
    let graph = scan_with_sources(config, graph, &cancelled).ok();
    if cancelled() {
        return Err("Model scan interrupted.");
    }
    Ok(graph)
}

fn scan_with_sources(
    config: &Config,
    command: Command,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    read_with_sources(config, command, REPORT_LIMIT, read_bytes, cancelled)?
        .map_err(|_| UNREADABLE_OUTPUT)
}

/// Reads a report and adds the usage that was saved of deleted sessions.
fn read_with_sources<T: Output + kept::Completed + Send + 'static>(
    config: &Config,
    command: Command,
    limit: u64,
    read: impl FnOnce(&mut dyn Read) -> T + Send + 'static,
    cancelled: impl Fn() -> bool,
) -> Result<T, &'static str> {
    kept::read_complete(config, command, limit, read, &cancelled)
}

/// Reads a report of what the logs have now.
fn read_live<T: Output + Send + 'static>(
    config: &Config,
    command: Command,
    limit: u64,
    read: impl FnOnce(&mut dyn Read) -> T + Send + 'static,
    cancelled: impl Fn() -> bool,
) -> Result<T, &'static str> {
    read_live_mode(config, command, limit, read, cancelled, ScanMode::Normal)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    Normal,
    Isolated,
}

fn read_live_mode<T: Output + Send + 'static>(
    config: &Config,
    mut command: Command,
    limit: u64,
    read: impl FnOnce(&mut dyn Read) -> T + Send + 'static,
    cancelled: impl Fn() -> bool,
    mode: ScanMode,
) -> Result<T, &'static str> {
    let cursor = config.cursor_ready();
    let arguments: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    #[cfg(test)]
    if let Some(report) = config.kept.generated(config, &arguments) {
        return Ok(read(&mut report.as_slice()));
    }
    config.amp_mirror.prepare(config)?;
    codex_work::leave_out_logged(config, &wsl::RunningDistributions::default());
    let clients = scanner_clients(config, cursor);
    command.arg("--client").arg(&clients);
    let mut wsl = if config.scan_wsl {
        config.wsl_sources.read(&config.cache, &cancelled)
    } else {
        wsl::Roots::default()
    };
    let verify = || {
        config.amp_mirror.verify(config)?;
        if cursor && !config.cursor_ready() {
            return Err("Cursor export folders changed while the scanner was reading them.");
        }
        Ok(())
    };
    // The scanner refuses an empty list, as when Cursor is the only tracked tool and its
    // exports can't be read.
    let empty = clients.is_empty().then(|| empty_report(&arguments));
    if !wsl.has_homes() {
        let result = match empty {
            Some(report) => read(&mut report.as_slice()),
            None => read_scanner(config, command, &wsl, limit, read, &cancelled, mode)?,
        };
        verify()?;
        return Ok(result);
    }
    // Reports of single homes can only be added to a complete report.
    let report = match empty {
        Some(report) => report,
        None => {
            let again = retry_command(&command);
            let mut report =
                read_scanner(config, command, &wsl, limit, read_bytes, &cancelled, mode);
            if matches!(report, Err(SCAN_TIMED_OUT)) && wsl.joined() && !cancelled() {
                // A slow distribution must not hold up the usage of Windows.
                config.wsl_sources.separate(&mut wsl);
                report = read_scanner(config, again, &wsl, limit, read_bytes, &cancelled, mode);
            }
            report?.map_err(|_| UNREADABLE_OUTPUT)?
        }
    };
    verify()?;
    let report = wsl::add_homes(config, &arguments, &wsl, report, limit, &cancelled, mode)?;
    Ok(read(&mut report.as_slice()))
}

fn retry_command(command: &Command) -> Command {
    let mut retry = Command::new(command.get_program());
    retry.args(command.get_args());
    for (name, value) in command.get_envs() {
        match value {
            // Only limit_threads sets an explicit cap. A user's override is inherited.
            Some(_) if name == RAYON_THREADS => retry.env(name, LIVE_THREADS.to_string()),
            Some(value) => retry.env(name, value),
            None => retry.env_remove(name),
        };
    }
    retry
}

/// What the scanner returns for these arguments when it finds nothing.
fn empty_report(arguments: &[OsString]) -> Vec<u8> {
    let values = |name: &'static str| {
        let named = arguments.windows(2).filter(move |pair| pair[0] == name);
        named.filter_map(|pair| pair[1].to_str())
    };
    let report = serde_json::json!({
        "groupBy": values("--group-by").next(),
        "entries": [],
    });
    let windows: serde_json::Map<_, _> = values("--window")
        .filter_map(|window| Some((window.split(':').next()?.to_owned(), report.clone())))
        .collect();
    let report = if arguments.first().is_some_and(|command| command == "graph") {
        serde_json::json!({"contributions": [], "timeMetrics": {"totalActiveTimeMs": 0}})
    } else if windows.is_empty() {
        report
    } else {
        serde_json::json!({"schemaVersion": 1, "windows": windows})
    };
    report.to_string().into_bytes()
}

fn read_json<T: serde::de::DeserializeOwned>(report: &mut dyn Read) -> serde_json::Result<T> {
    serde_json::from_reader(BufReader::new(report))
}

fn read_bytes(report: &mut dyn Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    report.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn run_scanner(
    config: &Config,
    command: Command,
    wsl: &wsl::Roots,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    read_scanner(
        config,
        command,
        wsl,
        REPORT_LIMIT,
        read_bytes,
        cancelled,
        ScanMode::Normal,
    )?
    .map_err(|_| UNREADABLE_OUTPUT)
}

/// What the catalogs on this computer say about a model, in USD per token.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct KnownPrice {
    #[serde(default)]
    pub(crate) matched_key: String,
    #[serde(default)]
    pub(crate) source: String,
    pricing: KnownRates,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KnownRates {
    input_cost_per_token: Option<f64>,
    output_cost_per_token: Option<f64>,
    cache_read_input_token_cost: Option<f64>,
    cache_creation_input_token_cost: Option<f64>,
}

impl KnownPrice {
    /// Reads the saved catalogs without a connection.
    pub(crate) fn find(config: &Config, model: &str) -> Option<Self> {
        const LONGEST: Duration = Duration::from_secs(15);
        let mut command = Command::new(&config.scanner);
        command.args(["--offline", "pricing", model, "--json", "--no-spinner"]);
        let start = Instant::now();
        let late = || start.elapsed() >= LONGEST;
        let found = run_scanner(config, command, &wsl::Roots::default(), late).ok()?;
        serde_json::from_slice(&found).ok()
    }

    /// Input, output, cache read and cache write in USD per million tokens. The scanner
    /// doesn't say what a cache write for one hour costs.
    pub(crate) fn per_million(&self) -> [Option<f64>; 4] {
        let rates = &self.pricing;
        [
            rates.input_cost_per_token,
            rates.output_cost_per_token,
            rates.cache_read_input_token_cost,
            rates.cache_creation_input_token_cost,
        ]
        .map(|rate| {
            let rate = rate.filter(|rate| rate.is_finite() && *rate >= 0.0)?;
            Some((rate * 1e12).round() / 1e6)
        })
    }
}

/// The scanner opens the folders that these variables name, and that starts a stopped
/// distribution. It gets a missing folder instead, because without the variable it would read
/// the default one.
fn hide_stopped_folders(
    command: &mut Command,
    inherited: impl Iterator<Item = (OsString, OsString)>,
    missing: &Path,
    running: &wsl::RunningDistributions,
) {
    let set = command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())));
    let stopped: Vec<_> = inherited
        .filter(|(name, _)| command.get_envs().all(|(own, _)| own != name))
        .chain(set)
        .filter(|(_, value)| !running.reaches(Path::new(value)))
        .collect();
    command.envs(stopped.into_iter().map(|(name, _)| (name, missing)));
}

/// What was read from the scanner.
trait Output {
    fn outline(&self) -> Outline;
}

impl Output for io::Result<Vec<u8>> {
    fn outline(&self) -> Outline {
        self.as_ref()
            .map_or_else(|_| Outline::default(), |report| Outline::read(report))
    }
}

impl Output for serde_json::Result<Report> {
    fn outline(&self) -> Outline {
        self.as_ref()
            .map_or_else(|_| Outline::default(), Output::outline)
    }
}

impl Output for Report {
    fn outline(&self) -> Outline {
        let mut outline = Outline {
            error: self.error.is_some(),
            left_out: self.sessions.left_out().clone(),
            ..Outline::default()
        };
        outline.add(&self.entries, |row| row.client);
        outline.add(&self.sessions, |row| row.client);
        outline
    }
}

impl Output for serde_json::Result<WindowBatch<Report>> {
    fn outline(&self) -> Outline {
        let Ok(batch) = self else {
            return Outline::default();
        };
        let mut outline = Outline {
            error: batch.error.is_some(),
            tools: Some(BTreeSet::new()),
            left_out: BTreeSet::new(),
        };
        for report in batch.windows.values() {
            outline.error |= report.error.is_some();
            outline.add(&report.entries, |row| row.client);
            outline.add(&report.sessions, |row| row.client);
        }
        outline
    }
}

/// Cap repeat scans, and give the first uncached Windows scan more room to paint Today.
fn limit_threads(
    command: &mut Command,
    processors: usize,
    cold_start: bool,
    chosen: impl Fn(&str) -> Option<OsString>,
) {
    let limit = if cold_start {
        processors.min(COLD_START_THREADS)
    } else {
        LIVE_THREADS
    };
    let names = [RAYON_THREADS, "RAYON_RS_NUM_CPUS"];
    if processors > LIVE_THREADS && names.iter().all(|name| chosen(name).is_none()) {
        command.env(RAYON_THREADS, limit.to_string());
    }
}

/// Runs the scanner while `read` takes its output on another thread.
/// How long the scanner may take for these arguments.
fn time_limit(arguments: &[OsString]) -> Duration {
    let named = |name: &str| {
        let pairs = arguments.windows(2).filter(|pair| pair[0] == name);
        let values = pairs.map(|pair| pair[1].to_string_lossy());
        values.collect::<Vec<_>>()
    };
    let (since, windows) = (named("--since"), named("--window"));
    if !since.is_empty() && since == named("--until") {
        TODAY_TIMEOUT
    } else if !since.is_empty()
        || !windows.is_empty() && !windows.iter().any(|window| window.ends_with("::"))
    {
        SCAN_TIMEOUT
    } else {
        LIFETIME_TIMEOUT
    }
}

fn agent_report_in_scope(outline: &Outline, clients: &str) -> bool {
    outline.tools.as_ref().is_none_or(|tools| {
        tools
            .iter()
            .all(|reported| clients.split(',').any(|selected| selected == *reported))
    })
}

fn read_scanner<T: Output + Send + 'static>(
    config: &Config,
    mut command: Command,
    wsl: &wsl::Roots,
    limit: u64,
    read: impl FnOnce(&mut dyn Read) -> T + Send + 'static,
    cancelled: impl Fn() -> bool,
    mode: ScanMode,
) -> Result<T, &'static str> {
    if cancelled() {
        return Err(STOPPED);
    }
    let running = wsl::RunningDistributions::default();
    let paths = config.scan_folders(&running);
    config
        .tokscale_inputs
        .prepare(&config.cache, &paths, &running)
        .map_err(|_| "Could not prepare Tokscale’s scanner settings.")?;
    let extra = config.scan_path_env(wsl.scan_paths());
    if let Some(scope) = &config.agent_archive {
        command
            .env_clear()
            .envs(scope.environment.iter().map(|(key, value)| (*key, value)))
            .env("TOKSCALE_PRICING_CACHE_ONLY", "1");
    }
    command
        .env("HOME", &config.scanner_home)
        .env("USERPROFILE", &config.home)
        .env("CODEX_HOME", &config.codex_home)
        .env("CLAUDE_CONFIG_DIR", &config.claude_home)
        .env("TOKSCALE_CONFIG_DIR", &config.cache)
        .env("TOKSCALE_EXTRA_DIRS", extra)
        .env_remove(crate::hub::SECRET_ENV);
    if std::env::var_os("TOKSCALE_HEADLESS_DIR").is_some_and(|path| !Path::new(&path).is_absolute())
    {
        command.env_remove("TOKSCALE_HEADLESS_DIR");
    }
    let inherit = config.agent_archive.is_none();
    hide_stopped_folders(
        &mut command,
        inherit.then(std::env::vars_os).into_iter().flatten(),
        &config.cache.join("stopped-distribution"),
        &running,
    );
    let arguments: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    let mut child = in_background(&mut command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start Tokscale. Check the scanner path.")?;
    let mut job = child_job(&child);
    let stdout = child.stdout.take().expect("scanner output is piped");
    let read_report = thread::spawn(move || {
        let mut report = stdout.take(limit + 1);
        let value = read(&mut report);
        (value, report.limit() == 0)
    });
    let time_limit = time_limit(&arguments);
    #[cfg(all(test, windows))]
    let time_limit = config
        .wsl_sources
        .time_limit
        .lock()
        .unwrap()
        .unwrap_or(time_limit);
    let start = Instant::now();
    let result = loop {
        let stopped = cancelled();
        if stopped || start.elapsed() >= time_limit {
            let _ = child.kill();
            let _ = child.wait();
            break Err(if stopped { STOPPED } else { SCAN_TIMED_OUT });
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.success()),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Could not read the scanner status.");
            }
        }
    };
    if result.is_err() {
        // A wrapper's own children can hold the pipe open and block the join.
        drop(job.take());
    }
    let (value, too_large) = read_report.join().map_err(|_| UNREADABLE_OUTPUT)?;
    if too_large {
        // The scanner fails too once nothing reads the rest of its report.
        return Err("The scanner's report is too large to read.");
    }
    let ended = result?;
    let outline = value.outline();
    let strict = mode == ScanMode::Isolated;
    let strict = strict || config.agent_archive.is_some();
    if strict && (!ended || outline.error) {
        return Err("The scanner could not finish this report.");
    }
    if mode == ScanMode::Isolated && (outline.tools.is_none() || !outline.left_out.is_empty()) {
        return Err("The scan could not verify this tool's usage.");
    }
    if strict {
        let clients = arguments
            .windows(2)
            .find(|pair| pair[0] == "--client")
            .and_then(|pair| pair[1].to_str())
            .unwrap_or_default();
        if !agent_report_in_scope(&outline, clients) {
            return Err("The scanner reported a client outside the selected collection scope.");
        }
    }
    if !config
        .whole_reports
        .accept_scan(arguments, outline, ended, &config.left_out)
    {
        return Err("The scanner could not finish this report.");
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetailView {
    Sessions,
    Projects(ProjectRange),
    DashboardWork(ProjectRange),
    Activity,
    ModelTrends { pricing: bool, extended: bool },
    Recap,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DetailSurface {
    Main,
    Dashboard,
    DashboardWork,
}

impl DetailSurface {
    const ALL: [Self; 3] = [Self::Main, Self::Dashboard, Self::DashboardWork];

    fn index(self) -> usize {
        match self {
            Self::Main => 0,
            Self::Dashboard => 1,
            Self::DashboardWork => 2,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DetailDemand {
    view: Option<DetailView>,
    revision: u64,
    due: Option<Instant>,
    explicit: bool,
    /// When the view first missed usage written since its last scan.
    behind: Option<Instant>,
    failures: u32,
}

impl DetailDemand {
    fn select(&mut self, view: Option<DetailView>, revision: u64, now: Instant) {
        *self = Self {
            view,
            revision,
            due: view.map(|_| now),
            explicit: view.is_some(),
            behind: None,
            failures: 0,
        };
    }

    fn schedule(&mut self, due: Instant) {
        self.due = self.view.map(|_| due);
    }

    /// Waits for a pause in writing, but only for a bounded time.
    fn changed(&mut self, due: Instant, now: Instant) {
        if self.view == Some(DetailView::Recap) {
            return;
        }
        let limit = *self.behind.get_or_insert(now) + BACKGROUND_WAIT;
        self.schedule(due.min(limit));
    }

    fn overdue(&self, now: Instant) -> bool {
        self.behind
            .is_some_and(|since| now.duration_since(since) >= BACKGROUND_WAIT)
    }

    fn wake_if_idle(&mut self, due: Instant) {
        if self.view.is_some_and(|view| view != DetailView::Recap) {
            self.due.get_or_insert(due);
        }
    }
}

pub struct ActivityReport {
    pub(crate) history: History,
    pub(crate) warning: Option<&'static str>,
    pub(crate) retained_active_dates: Option<Box<[NaiveDate]>>,
}

pub enum DetailReport {
    Sessions(SessionIndex),
    Projects(Box<ProjectReport>),
    DashboardWork(Box<WorkReport>),
    Activity(ActivityReport),
    ModelTrends {
        report: ModelTrends,
        activity: Option<ActivityReport>,
    },
    Recap(Box<recap::Report>),
}

/// Tells the history which sessions other logs have too, after a scan.
fn claim_sessions(config: &Config, store: &mut Store) {
    store.count_codex_work(codex_work::counted(config));
    store.claim(config.wsl_sources.claims());
    if config.preserve_deleted {
        store.opencode.refresh(config);
    }
}

fn scan_activity(
    config: &Config,
    calendar: &Calendar,
    store: &mut Store,
    reuse: Option<DailyReuse<'_>>,
    cancelled: impl Fn() -> bool,
) -> Result<ActivityReport, &'static str> {
    let first = crate::calendar::activity_scan_start(calendar.day);
    let warning = scan_history(
        config,
        calendar,
        store.earlier_days(first),
        first,
        reuse,
        &cancelled,
    )
    .and_then(|mut days| {
        // Empty days need no new file. Saved session totals survive log removal.
        claim_sessions(config, store);
        let mut saved = store.drop_moved(&days).is_ok();
        days.retain(|day| day.day >= first);
        for day in days {
            if cancelled() {
                break;
            }
            let empty = day.total == 0 && day.sessions.is_empty();
            saved &= if empty && config.preserve_deleted {
                store.settle(&day).is_ok()
            } else {
                store.record(&day).is_ok()
            };
        }
        saved
            .then_some(())
            .ok_or("Some activity days could not be saved.")
    })
    .err();
    if cancelled() {
        return Err("Activity check stopped.");
    }
    let archive = store.activity(calendar.day);
    let warning = warning.or_else(|| {
        (!archive.rolling_complete).then_some("Some retained activity days could not be read.")
    });
    Ok(ActivityReport {
        history: archive.history,
        warning,
        retained_active_dates: archive.active_dates,
    })
}

/// Everything the yearly recap tells about. It is read once a visit: a story keeps its figures.
fn scan_recap(
    config: &Config,
    calendar: &Calendar,
    titles: &mut TitleCache,
    agents: &agent_sources::AgentRoots,
    project_roots: &mut ProjectRoots,
    cancelled: impl Fn() -> bool,
) -> Result<recap::Report, &'static str> {
    let graph = scan_model_graph(config, graph_command(config, &calendar.zone), &cancelled)?;
    let graph = graph.ok_or(UNREADABLE_OUTPUT)?;
    let graph: Graph = serde_json::from_slice(&graph).map_err(|_| UNREADABLE_OUTPUT)?;
    let history = recap::History::local(&graph)?;
    drop(graph);
    let work = dashboard_work::scan(
        config,
        calendar,
        ProjectRange::AllTime,
        titles,
        agents,
        project_roots,
        cancelled,
    )?;
    Ok(recap::Report {
        history,
        sessions: recap::sessions(&work),
    })
}

pub(crate) struct ToolScan {
    pub tool: Tool,
    pub sequence: u64,
    pub prices: u64,
    pub snapshot: Snapshot,
    pub models: Option<Box<ModelReport>>,
}

impl ToolScan {
    fn merge(self, fresh: TodayScan) -> Result<TodayScan, &'static str> {
        let mut today = TodayScan {
            snapshot: self.snapshot,
            models: self.models,
            partial: false,
            counters: ModelCounters::new(),
        };
        today.replace_tool(self.tool, fresh)?;
        today.finish_partitions()?;
        Ok(today)
    }
}

impl TodayScan {
    fn empty(day: NaiveDate) -> Result<Self, &'static str> {
        let report = serde_json::json!({ "groupBy": SESSION_GROUP, "entries": [] });
        let report = serde_json::from_value(report).map_err(|_| UNREADABLE_OUTPUT)?;
        read_today(report, day, false)
    }

    fn replace_tool(&mut self, tool: Tool, fresh: TodayScan) -> Result<(), &'static str> {
        let snapshot = &mut self.snapshot;
        if fresh.partial
            || fresh.snapshot.day != snapshot.day
            || fresh.snapshot.tools.keys().any(|&actual| actual != tool)
            || fresh
                .snapshot
                .sessions
                .iter()
                .any(|session| session.tool != tool)
        {
            return Err("The scan could not verify this tool's usage.");
        }
        snapshot.tools.remove(&tool);
        snapshot.tools.extend(fresh.snapshot.tools);
        snapshot.sessions.retain(|row| row.tool != tool);
        snapshot.sessions.extend(fresh.snapshot.sessions);
        self.models =
            self.models
                .take()
                .zip(fresh.models)
                .and_then(|(mut previous, mut current)| {
                    if previous.day != snapshot.day || current.day != snapshot.day {
                        return None;
                    }
                    previous.tools.remove(&tool);
                    previous.models.remove(&tool);
                    if let Some(amount) = current.tools.remove(&tool) {
                        previous.tools.insert(tool, amount);
                    }
                    if let Some(amount) = current.models.remove(&tool) {
                        previous.models.insert(tool, amount);
                    }
                    // The timing samples were read at different points.
                    previous.timing = None;
                    Some(previous)
                });
        Ok(())
    }

    fn finish_partitions(&mut self) -> Result<(), &'static str> {
        self.snapshot.total = self
            .snapshot
            .tools
            .values()
            .try_fold(0_u64, |total, tokens| total.checked_add(tokens.total()))
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        self.snapshot
            .sessions
            .sort_by_key(|row| std::cmp::Reverse(row.last_active_ms));
        Ok(())
    }
}

#[cfg(all(test, windows))]
#[test]
fn tool_scan_replaces_one_complete_report_even_at_zero() {
    let day = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
    let tokens = |input| Tokens {
        input,
        ..Default::default()
    };
    let scan = || ToolScan {
        tool: Tool::Claude,
        sequence: 1,
        prices: 0,
        snapshot: Snapshot {
            day,
            total: 900,
            tools: BTreeMap::from([(Tool::Codex, tokens(600)), (Tool::Claude, tokens(300))]),
            sessions: vec![],
        },
        models: None,
    };
    let fresh = |day, partial, tools| TodayScan {
        snapshot: Snapshot {
            day,
            total: 0,
            tools,
            sessions: vec![],
        },
        partial,
        models: None,
        counters: ModelCounters::new(),
    };
    let updated = scan().merge(fresh(day, false, BTreeMap::new())).unwrap();
    assert_eq!(
        updated.snapshot.tools,
        BTreeMap::from([(Tool::Codex, tokens(600))])
    );
    assert_eq!(updated.snapshot.total, 600);
    assert!(scan().merge(fresh(day, true, BTreeMap::new())).is_err());
    assert!(
        scan()
            .merge(fresh(day.succ_opt().unwrap(), false, BTreeMap::new()))
            .is_err()
    );
    assert!(
        scan()
            .merge(fresh(
                day,
                false,
                BTreeMap::from([(Tool::Codex, tokens(1))])
            ))
            .is_err()
    );
}

enum Request {
    ToolScan(Box<ToolScan>),
    RefreshPrices,
    PriceSchedule,
    PricingChanged,
    TrayQuota(bool),
    HomeSessions,
    ModelReadout(ModelWatch),
    HubSessionDays,
    HubTitles,
    Refresh {
        today_only: bool,
    },
    FullScan,
    Detail {
        surface: DetailSurface,
        revision: u64,
        view: Option<DetailView>,
    },
    Titles,
    Changed,
    Stop,
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum ModelWatch {
    Off = 0,
    Recent = 1,
    Lifetime = 2,
    Both = 3,
}

impl ModelWatch {
    pub(crate) fn with_recent(self, recent: bool) -> Self {
        match (self, recent) {
            (Self::Off, true) => Self::Recent,
            (Self::Lifetime, true) => Self::Both,
            _ => self,
        }
    }

    pub(crate) fn with_lifetime(self, lifetime: bool) -> Self {
        match (self, lifetime) {
            (Self::Off, true) => Self::Lifetime,
            (Self::Recent, true) => Self::Both,
            _ => self,
        }
    }
}

fn spaced(last: Option<Instant>, due: Instant) -> Instant {
    last.map_or(due, |last| due.max(last + MODEL_SPACING))
}

/// New usage that Smart mode noted between two checks.
#[derive(Default)]
struct SmartActivity {
    noted: Arc<AtomicBool>,
    waiting: bool,
}

impl SmartActivity {
    /// Takes in what was noted, before a scan reads the files. What arrives during that scan
    /// stays for the next check.
    fn check(&mut self, unsure: bool) -> bool {
        self.waiting |= self.noted.swap(false, Ordering::Relaxed) || unsure;
        self.waiting
    }

    /// A scan succeeded. Returns whether the check before it found something.
    fn scanned(&mut self) -> bool {
        std::mem::take(&mut self.waiting)
    }
}

/// Tracks how long a due scan has been waiting for a pause in activity.
fn overdue(due: Option<Instant>, waiting: &mut Option<Instant>, now: Instant) -> bool {
    due.is_some_and(|due| now >= due)
        && now.duration_since(*waiting.get_or_insert(now)) >= BACKGROUND_WAIT
}

fn schedule_model_readouts(
    watch: u8,
    soon: Instant,
    recent: &mut Option<Instant>,
    lifetime: &mut Option<Instant>,
) {
    for (flag, deadline) in [
        (ModelWatch::Recent, recent),
        (ModelWatch::Lifetime, lifetime),
    ] {
        if watch & flag as u8 != 0 {
            *deadline = Some(deadline.map_or(soon, |due| due.min(soon)));
        }
    }
}

pub struct RateReport {
    pub counters: ModelCounters,
    pub observed_at: Instant,
    revision: u64,
}

/// How a full scan ended, from best to worst.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum FullScan {
    #[default]
    Done,
    HistoryFailed,
    Failed,
}

/// The reports a full scan still waits for after Today: history, All Time and recent models.
#[derive(Default)]
struct FullScanProgress {
    waiting: [bool; 3],
    outcome: FullScan,
}

impl FullScanProgress {
    const HISTORY: usize = 0;
    const LIFETIME: usize = 1;
    const RECENT: usize = 2;

    fn start(&mut self) {
        *self = Self {
            waiting: [true; 3],
            outcome: FullScan::Done,
        };
    }

    fn finish(&mut self, part: usize, outcome: FullScan) -> Option<FullScan> {
        if !std::mem::take(&mut self.waiting[part]) {
            return None;
        }
        self.outcome = self.outcome.max(outcome);
        (self.waiting == [false; 3]).then_some(self.outcome)
    }

    fn fail(&mut self) -> Option<FullScan> {
        std::mem::take(&mut self.waiting)
            .contains(&true)
            .then_some(FullScan::Failed)
    }
}

pub enum Update {
    FullScan(FullScan),
    ToolScan(Tool, Result<(), &'static str>),
    ArchiveCleared(bool),
    Lifetime(u64, Result<LifetimeReport, &'static str>),
    RecentModels(u64, Result<RecentModelReports, &'static str>),
    PriceRefresh(Result<(), &'static str>),
    Reset,
    SourceIdle,
    TrayQuota(Option<Observation>),
    Cached(Snapshot),
    /// All Time as it was saved.
    CachedLifetime(ModelReport),
    Data {
        snapshot: Snapshot,
        partial: bool,
        /// The combined scan timed out and was retried in complete tool partitions.
        isolated: bool,
        /// The last [`Collector::refresh`] asked for before the scan started.
        refresh: u64,
        sequence: u64,
        /// Today by model with the scanner's unverified costs, and the price
        /// revision they were read at.
        models: Option<(u64, Box<ModelReport>)>,
        archived: Option<Box<DailyTotal>>,
        rate: Option<RateReport>,
    },
    HomeSessions(NaiveDate, SessionPreviews),
    History {
        history: History,
        reconciled: bool,
        retained_days: Vec<NaiveDate>,
    },
    HistoryError(&'static str),
    /// Usage that couldn't be collected although the scan finished.
    /// What the totals are missing from WSL, and of the saved usage.
    Notice(Option<String>, Option<&'static str>),
    HubSessionDays(
        NaiveDate,
        Result<history::SharedDays, history::SessionDayError>,
    ),
    HubTitles(u64, Option<crate::transcripts::SharedTitles>),
    Detail {
        surface: DetailSurface,
        revision: u64,
        result: Result<DetailReport, &'static str>,
    },
    Turns {
        revision: u64,
        result: Result<Turns, &'static str>,
    },
    /// Why Today could not be read, and the last refresh asked for before that scan.
    Error(&'static str, u64),
}

pub struct Collector {
    requests: Sender<Request>,
    pub updates: Receiver<Update>,
    /// Where the threads that read a conversation send it.
    turns: (Sender<Update>, Arc<dyn Fn() + Send + Sync>),
    stopping: Arc<AtomicBool>,
    refresh_pending: Arc<AtomicBool>,
    refresh_revision: Arc<AtomicU64>,
    detail_revisions: Arc<[AtomicU64; DetailSurface::ALL.len()]>,
    turn_revision: Arc<AtomicU64>,
    watching_sessions: Arc<AtomicBool>,
    watching_home: Arc<AtomicU8>,
    calm_sessions: Arc<AtomicBool>,
    watching_counts: Arc<AtomicU8>,
    sharing_session_days: Arc<AtomicU8>,
    hub_title_epoch: Arc<AtomicU64>,
    rate_revision: Arc<AtomicU64>,
    price_revision: Arc<AtomicU64>,
    auto_prices: Arc<AtomicBool>,
    worker: Option<Worker>,
    _codex_work: Option<codex_work::Observer>,
}

impl Collector {
    pub fn start(config: Config, live_rate: bool, wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::start_after(config, live_rate, wake, None, false)
    }

    /// `clear_archive` deletes the retained history between the old scans and the new ones.
    pub fn restart(
        &mut self,
        config: Config,
        live_rate: bool,
        clear_archive: bool,
        wake: impl Fn() + Send + Sync + 'static,
    ) {
        self.stop();
        self._codex_work = None;
        let updates = std::mem::replace(&mut self.updates, mpsc::channel().1);
        let previous = self.worker.take().map(|worker| (worker, updates));
        *self = Self::start_after(config, live_rate, wake, previous, clear_archive);
    }

    fn start_after(
        config: Config,
        live_rate: bool,
        wake: impl Fn() + Send + Sync + 'static,
        previous: Option<(Worker, Receiver<Update>)>,
        clear_archive: bool,
    ) -> Self {
        let (requests, incoming) = mpsc::channel();
        let (publish, updates) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let turns = (publish.clone(), Arc::clone(&wake));
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stopping);
        let refresh_pending = Arc::new(AtomicBool::new(false));
        let refresh_worker = Arc::clone(&refresh_pending);
        let refresh_revision = Arc::new(AtomicU64::new(0));
        let refreshes = Arc::clone(&refresh_revision);
        let detail_revisions = Arc::new(std::array::from_fn(|_| AtomicU64::new(0)));
        let worker_detail_revisions = Arc::clone(&detail_revisions);
        let turn_revision = Arc::new(AtomicU64::new(0));
        let watching_sessions = Arc::new(AtomicBool::new(false));
        let watch_titles = Arc::clone(&watching_sessions);
        let watching_home = Arc::new(AtomicU8::new(0));
        let show_home = Arc::clone(&watching_home);
        let calm_sessions = Arc::clone(&config.calm_sessions);
        let watching_counts = Arc::new(AtomicU8::new(ModelWatch::Off as u8));
        let show_counts = Arc::clone(&watching_counts);
        let sharing_session_days = Arc::new(AtomicU8::new(SessionSharing::Off as u8));
        let share_days = Arc::clone(&sharing_session_days);
        let hub_title_epoch = Arc::new(AtomicU64::new(0));
        let share_titles = Arc::clone(&hub_title_epoch);
        let watch_shared_titles = Arc::clone(&hub_title_epoch);
        // Even revisions have live rate disabled.
        let rate_revision = Arc::new(AtomicU64::new(u64::from(live_rate)));
        let rate_requested = Arc::clone(&rate_revision);
        let price_revision = Arc::new(AtomicU64::new(0));
        let price_requested = Arc::clone(&price_revision);
        let auto_prices = Arc::new(AtomicBool::new(config.auto_prices));
        let background_prices = Arc::clone(&auto_prices);
        let forward = requests.clone();
        let left_behind = Arc::new(AtomicBool::new(false));
        let observer = codex_work::Observer::start(&config);
        let worker = {
            let left_behind = Arc::clone(&left_behind);
            thread::spawn(move || {
                let mut uncached_start = cfg!(desktop) && previous.is_none();
                if let Some((worker, updates)) = previous {
                    // A settings change must finish the old scans before loading the new scope.
                    worker.finish(STOP_WAIT);
                    let clear = clear_archive.then(|| config.state_root());
                    if clear.is_some() {
                        // An old look that still hangs can't bring anything back after this.
                        config.kept.close();
                    }
                    if let Some(cleared) = finish_clear(&updates, clear) {
                        let _ = publish.send(Update::ArchiveCleared(cleared));
                        wake();
                    }
                    if stop_worker.load(Ordering::Relaxed) {
                        return;
                    }
                }
                wsl::clean_leftovers(&config.cache);
                let interval = config.cadence.interval();
                let smart = config.cadence == Cadence::Smart;
                let mut activity = SmartActivity::default();
                let activity_event = Arc::clone(&activity.noted);
                let source_revision = Arc::new(AtomicU64::new(0));
                let source_events = Arc::clone(&source_revision);
                let pending = Arc::new(AtomicBool::new(false));
                let pending_event = Arc::clone(&pending);
                let reset = Arc::new(AtomicBool::new(false));
                let reset_event = Arc::clone(&reset);
                let native_error = Arc::new(AtomicBool::new(false));
                let mut roots = source_paths::watch_roots(&config);
                let codex_db_dir = config.codex_home.join("sqlite");
                let codex_sessions = config.codex_home.join("sessions");
                let quota_sources = Arc::new(tray_quota::Sources::default());
                let quota_events = Arc::clone(&quota_sources);
                let quota_root = codex_sessions.clone();
                let title_dir = codex_db_dir.clone();
                let event_roots = roots.clone();
                let fixed_root_count = roots.len();
                let mut agents = agent_sources::AgentRoots::default();
                let dynamic_roots = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
                let dynamic_events = Arc::clone(&dynamic_roots);
                let codex_home = config.codex_home.clone();
                let title_pending = Arc::new(AtomicBool::new(false));
                let title_event = Arc::clone(&title_pending);
                let changed_tools = Arc::new(Mutex::new(changed::Changed::default()));
                let changed_event = Arc::clone(&changed_tools);
                let tool_sources = changed::Sources::new(&config);
                let source_changed = Arc::new(move |paths: &[PathBuf], usage: bool| {
                    quota_events.note_changes(&quota_root, paths);
                    if (cfg!(desktop) && paths.is_empty())
                        || paths.iter().any(|path| title_file(&codex_home, path))
                    {
                        if smart {
                            activity_event.store(true, Ordering::Relaxed);
                        }
                        if ((!smart && watch_titles.load(Ordering::Relaxed))
                            || watch_shared_titles.load(Ordering::Relaxed) != 0)
                            && !title_event.swap(true, Ordering::Relaxed)
                        {
                            let _ = forward.send(Request::Titles);
                        }
                    }
                    if usage {
                        let mut changed = changed_event.lock().expect("the changed tools lock");
                        changed.note(&tool_sources, paths);
                        drop(changed);
                        source_events.fetch_add(1, Ordering::Relaxed);
                        if smart {
                            activity_event.store(true, Ordering::Relaxed);
                        } else if !pending_event.swap(true, Ordering::Relaxed) {
                            let _ = forward.send(Request::Changed);
                        }
                    }
                });
                let start_watcher = {
                    let native_error = Arc::clone(&native_error);
                    let source_changed = Arc::clone(&source_changed);
                    let codex_home = config.codex_home.clone();
                    move || {
                        let dynamic = Arc::clone(&dynamic_events);
                        let native_error = Arc::clone(&native_error);
                        let reset = Arc::clone(&reset_event);
                        let changed = Arc::clone(&source_changed);
                        let fixed = event_roots.clone();
                        let title_dir = title_dir.clone();
                        let codex_home = codex_home.clone();
                        let mut native_wals = watch_fallback::NativeWals::default();
                        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                            let Ok(mut event) = event else {
                                reset.store(true, Ordering::Relaxed);
                                if !native_error.swap(true, Ordering::Relaxed) {
                                    changed(&[], true);
                                }
                                return;
                            };
                            if request_watch_rescan(&event, &reset) {
                                changed(&[], true);
                                return;
                            }
                            if matches!(event.kind, EventKind::Access(_)) {
                                return;
                            }
                            let empty = event.paths.is_empty();
                            event.paths.retain(|path| !watch_shm(path));
                            {
                                let removal = matches!(event.kind, EventKind::Remove(_));
                                event.paths.retain(|path| native_wals.keep(path, removal));
                                drop_folder_changes(&mut event);
                            }
                            if !empty && event.paths.is_empty() {
                                return;
                            }
                            let dynamic = dynamic.lock().expect("Agent watch roots lock");
                            let roots = fixed.iter().chain(dynamic.iter());
                            let topology = matches!(
                                event.kind,
                                EventKind::Create(CreateKind::Folder | CreateKind::Any)
                                    | EventKind::Remove(RemoveKind::Folder | RemoveKind::Any)
                                    | EventKind::Modify(ModifyKind::Name(_))
                            ) && event.paths.iter().any(|path| {
                                roots.clone().any(|root| root.starts_with(path))
                                    || title_dir.starts_with(path)
                            });
                            if topology {
                                reset.store(true, Ordering::Relaxed);
                            }
                            let usage = empty
                                || event.paths.iter().any(|path| {
                                    !title_file(&codex_home, path)
                                        && (path == &title_dir
                                            || roots.clone().any(|root| {
                                                source_paths::relevant_change(root, path)
                                            }))
                                });
                            drop(dynamic);
                            changed(&event.paths, usage);
                        })
                        .ok()
                    }
                };
                let watch_sources = config.cadence.watches_sources();
                let mut watcher = watch_sources.then(&start_watcher).flatten();
                let mut fallback = watch_sources.then(|| {
                    let changed = Arc::clone(&source_changed);
                    let home = config.codex_home.clone();
                    watch_fallback::PollWorker::start(
                        source_paths::windows_wal_roots(&config),
                        Arc::clone(&stop_worker),
                        move |paths| {
                            let usage = paths.is_empty()
                                || paths.iter().any(|path| !title_file(&home, path));
                            changed(paths, usage);
                        },
                    )
                });
                let mut retry_watch = None;
                let mut watch_cooldown = Instant::now();
                let mut watched = BTreeMap::new();
                let mut native_coverage = false;
                let uses_wsl = config.scan_wsl
                    || config
                        .source_roots()
                        .any(|(_, path)| wsl::distribution_name(&path).is_some());
                let source_key = config.source_key();
                let _amp_cleanup = amp_cache::Cleanup::new(&config, left_behind);
                let sources = config.history_sources();
                config.kept.open(&config);
                let state_root = config.state_root();
                let mut active: Option<(Calendar, Store)> = None;
                let mut next_today = Instant::now();
                let mut next_history = Some(next_today);
                let mut history_scanned: Option<Instant> = None;
                let mut reuse = ScanReuse::default();
                let mut full_scan = FullScanProgress::default();
                let mut notice = (None, None);
                let mut history_waiting: Option<Instant> = None;
                let mut next_lifetime = Some(next_today);
                let mut next_recent = Some(next_today);
                let mut models_waiting: Option<Instant> = None;
                let mut models_scanned: Option<Instant> = None;
                // Kinds of model report with no newer Today, as ModelWatch flags.
                let mut models_current = ModelWatch::Off as u8;
                let mut published_prices = [None; 2];
                let mut unmatched_scans = [0_u32; 2];
                let mut model_failures = [0_u32; 2];
                let mut today_failures = 0_u32;
                let mut today_sequence = 0u64;
                let mut today_retry = today_retry::Retry::default();
                let mut history_failures = 0;
                let mut details = [DetailDemand::default(); DetailSurface::ALL.len()];
                let mut next_kept = config.preserve_deleted.then_some(next_today);
                let mut kept_failures = 0;
                let mut kept_waiting: Option<Instant> = None;
                let mut next_shared_titles = None;
                let mut shared_titles = TitleCache::default();
                // The sessions of this month.
                let mut shared_keys = BTreeSet::new();
                let mut titles = TitleCache::default();
                let mut project_roots = ProjectRoots::new(&config);
                let mut home = HomeSessions::default();
                let mut next_home = None;
                let mut home_pace = HomePace::default();
                let mut refresh_prices = false;
                let mut scheduled_prices = false;
                let mut next_prices = None;
                let mut first_today = true;
                let mut force_today = true;
                // The last report with every tool, and when the next one is due.
                let mut last_report: Option<changed::Last> = None;
                let mut whole_due = next_today;
                let mut event_limit = None;
                let mut show_quota = false;
                let mut read_quota = false;
                let mut last_quota = None;
                let send = |update| {
                    if publish.send(update).is_ok() {
                        wake();
                    }
                };
                while !stop_worker.load(Ordering::Relaxed) {
                    let latest = (config.wsl_sources.notice(), config.kept.notice());
                    if notice != latest {
                        if notice.1.is_some() && latest.1.is_none() {
                            // The saved usage counts again, so every report changes.
                            next_today = Instant::now();
                            force_today = true;
                            next_history = Some(next_today);
                            next_lifetime = Some(next_today);
                            next_recent = next_lifetime;
                        }
                        notice.clone_from(&latest);
                        send(Update::Notice(latest.0, latest.1));
                    }
                    let refresh = refreshes.load(Ordering::Relaxed);
                    let now = Instant::now();
                    let automatic = background_prices.load(Ordering::Relaxed);
                    if scheduled_prices != automatic {
                        scheduled_prices = automatic;
                        next_prices = automatic.then_some(now);
                    }
                    if reuse
                        .archive
                        .as_ref()
                        .is_some_and(|archive| archive.read_at.elapsed() >= REUSE_WINDOW)
                    {
                        reuse.archive = None;
                    }
                    let calendar = match Calendar::read() {
                        Ok(calendar) => calendar,
                        Err(message) => {
                            send(Update::Error(message, refresh));
                            // A user-requested stop can wake the retry wait.
                            match incoming.recv_timeout(RETRY) {
                                Ok(Request::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                                Ok(Request::RefreshPrices) => refresh_prices = true,
                                Ok(Request::TrayQuota(enabled)) => {
                                    show_quota = enabled;
                                    read_quota |= quota_sources.set_enabled(enabled);
                                }
                                Ok(Request::PricingChanged) => {
                                    next_lifetime = Some(now);
                                    next_recent = Some(now);
                                }
                                Ok(Request::FullScan) => {
                                    send(Update::FullScan(FullScan::Failed));
                                }
                                Ok(Request::ToolScan(scan)) => {
                                    send(Update::ToolScan(scan.tool, Err(message)))
                                }
                                Ok(Request::HomeSessions) => next_home = Some(now),
                                Ok(Request::HubSessionDays) => next_history = Some(now),
                                Ok(Request::HubTitles) => next_shared_titles = Some(now),
                                Ok(Request::Detail {
                                    surface,
                                    revision,
                                    view,
                                }) => {
                                    details[surface.index()].select(view, revision, now);
                                }
                                Ok(Request::Titles) => {
                                    title_pending.store(false, Ordering::Relaxed);
                                    if share_titles.load(Ordering::Relaxed) != 0 {
                                        next_shared_titles = Some(now + DEBOUNCE);
                                    }
                                }
                                _ => {}
                            }
                            pending.store(false, Ordering::Relaxed);
                            refresh_worker.store(false, Ordering::Relaxed);
                            continue;
                        }
                    };
                    if active
                        .as_ref()
                        .is_none_or(|(previous, _)| previous != &calendar)
                    {
                        if active.is_some() {
                            send(Update::Reset);
                        }
                        let mut store = Store::new(&state_root, &source_key, &calendar.zone)
                            .with_sources(sources.clone());
                        store.count_codex_work(codex_work::counted(&config));
                        if !config.preserve_deleted {
                            store = store.without_archive();
                        }
                        if let Some(key) = scanner_key(&config)
                            && let Some(cached) = store.load_today(calendar.day, &key)
                        {
                            uncached_start = false;
                            send(Update::Cached(cached));
                        }
                        if let Some(key) = scanner_key(&config)
                            && let Some(models) = store.load_models(&key)
                        {
                            send(Update::CachedLifetime(models));
                        }
                        send(Update::History {
                            history: store.history(calendar.day),
                            reconciled: false,
                            retained_days: Vec::new(),
                        });
                        home.clear(calendar.day);
                        {
                            today_retry = today_retry::Retry::default();
                        }
                        next_home = None;
                        active = Some((calendar, store));
                        next_today = now;
                        next_history = Some(now);
                        published_prices = [None; 2];
                        next_lifetime = Some(now);
                        next_recent = next_lifetime;
                        for detail in &mut details {
                            detail.schedule(now);
                        }
                        first_today = true;
                        force_today = true;
                    }
                    let (calendar, store) =
                        active.as_mut().expect("the active calendar is initialized");
                    if std::mem::take(&mut read_quota) || (show_quota && now >= next_today) {
                        let reading = show_quota
                            .then(|| quota_sources.read(&codex_sessions, Utc::now()))
                            .flatten();
                        if reading != last_quota {
                            last_quota.clone_from(&reading);
                            send(Update::TrayQuota(reading));
                        }
                    }
                    let collect_today = now >= next_today;
                    let refresh_watches = collect_today
                        || retry_watch.is_some_and(|due| now >= due)
                        || (now >= watch_cooldown
                            && (reset.load(Ordering::Relaxed)
                                || native_error.load(Ordering::Relaxed)));
                    let mut stable_watches = false;
                    if collect_today || watch_sources && refresh_watches {
                        agents = agent_sources::roots(&config);
                    }
                    if watch_sources && refresh_watches {
                        let next_roots = agents
                            .watch_paths()
                            .chain(source_paths::changing_watch_roots(&config))
                            .collect::<Vec<_>>();
                        let mut previous = dynamic_roots.lock().expect("Agent watch roots lock");
                        let moved = *previous != next_roots;
                        roots.truncate(fixed_root_count);
                        roots.extend(next_roots.iter().cloned());
                        *previous = next_roots;
                        drop(previous);
                        let rebuild = reset.swap(false, Ordering::Relaxed);
                        let restarted = if now >= watch_cooldown {
                            let broken = native_error.swap(false, Ordering::Relaxed);
                            if broken {
                                watcher = None;
                                watched.clear();
                            }
                            if watcher.is_none() {
                                watcher = start_watcher();
                            }
                            watch_cooldown = now + Duration::from_secs(2);
                            broken
                        } else {
                            false
                        };
                        let coverage = update_watches(
                            watcher.as_mut(),
                            &roots,
                            config.tracks(Tool::Codex).then_some(&codex_db_dir),
                            &mut watched,
                            rebuild,
                        );
                        stable_watches = coverage.stable && !moved;
                        native_coverage = coverage.complete;
                        if let Some(fallback) = &mut fallback {
                            retry_watch =
                                (watcher.is_none() || !coverage.missed.is_empty()).then(|| {
                                    retry_watch
                                        .filter(|due| *due > now)
                                        .unwrap_or(now + CLOCK_CHECK)
                                });
                            stable_watches |= fallback.update(coverage.missed, rebuild || moved)
                                && !rebuild
                                && !moved;
                            if !collect_today && (rebuild || restarted || moved) {
                                // Cover writes during replacement of the native subscriptions.
                                source_changed(&[], true);
                            }
                        }
                    }
                    if collect_today {
                        reuse = ScanReuse::default();
                        let fresh = smart && activity.check(!stable_watches || config.scan_wsl);
                        if smart && !force_today && !fresh {
                            send(Update::SourceIdle);
                            next_today = now + interval;
                            continue;
                        }
                        let forced = std::mem::take(&mut force_today);
                        let key = scanner_key(&config);
                        let revision = rate_requested.load(Ordering::Relaxed);
                        let enabled = revision % 2 == 1;
                        let prices = price_requested.load(Ordering::Relaxed);
                        let read_pricing = || {
                            today_retry::Pricing::read(
                                &config,
                                price_requested.load(Ordering::Relaxed),
                            )
                        };
                        let pricing = today_retry::Pricing::read(&config, prices);
                        let cold_start = std::mem::take(&mut uncached_start);
                        let look = std::cell::RefCell::new((
                            &mut home_pace,
                            HomeLook {
                                config: &config,
                                agents: &agents,
                                home: &mut home,
                                titles: &mut titles,
                                project_roots: &mut project_roots,
                            },
                        ));
                        // A scan can take seconds. The list doesn't wait for it.
                        let meanwhile = || {
                            let rows = show_home.load(Ordering::Relaxed);
                            let changes = source_revision.load(Ordering::Relaxed);
                            let Ok(mut look) = look.try_borrow_mut() else {
                                return;
                            };
                            let (pace, look) = &mut *look;
                            if first_today || rows == 0 || !pace.is_due(changes, Instant::now()) {
                                return;
                            }
                            let cancelled = || {
                                stop_worker.load(Ordering::Relaxed)
                                    || refresh_worker.load(Ordering::Relaxed)
                                    || show_home.load(Ordering::Relaxed) != rows
                            };
                            if let Some(rows) = look.rows(rows, cancelled)
                                && Calendar::read().as_ref().ok() == Some(calendar)
                            {
                                send(Update::HomeSessions(calendar.day, rows));
                            }
                            pace.looked(Instant::now());
                        };
                        let tools = std::mem::take(
                            &mut *changed_tools.lock().expect("the changed tools lock"),
                        )
                        .tools();
                        let mut waiting = BTreeSet::new();
                        let quick = tools
                            .filter(|_| !forced && !first_today && now < whole_due)
                            .zip(last_report.as_mut())
                            .filter(|(_, last)| last.fits(key.as_deref(), pricing, calendar.day))
                            .and_then(|(mut tools, last)| {
                                let tool = last.next(&tools)?;
                                tools.remove(&tool);
                                waiting = tools;
                                let stopped = || {
                                    meanwhile();
                                    stop_worker.load(Ordering::Relaxed)
                                };
                                last.scan(&config, calendar, tool, enabled, stopped).ok()
                            });
                        let whole = quick.is_none();
                        let update = match quick {
                            Some(today) => Ok(today),
                            None => scan_today_while(
                                &config,
                                calendar,
                                &stop_worker,
                                enabled,
                                cold_start,
                                meanwhile,
                            )
                            .map(|(today, report)| {
                                last_report = (read_pricing() == pricing)
                                    .then(|| {
                                        let key = key.as_deref();
                                        changed::Last::new(key, pricing, calendar.day, report)
                                    })
                                    .flatten();
                                today
                            }),
                        };
                        let (update, isolated) = match update {
                            Err(SCAN_TIMED_OUT) if read_pricing() == pricing => {
                                let update = today_retry.scan(
                                    &config,
                                    calendar,
                                    key.as_deref(),
                                    pricing,
                                    &stop_worker,
                                );
                                let isolated = update.is_ok();
                                if scanner_key(&config) == key && read_pricing() == pricing {
                                    (update, isolated)
                                } else {
                                    (Err(SCAN_TIMED_OUT), false)
                                }
                            }
                            other => (other, false),
                        };
                        if stop_worker.load(Ordering::Relaxed) {
                            break;
                        }
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        match update {
                            Ok(today) => {
                                if (!today.partial || isolated) && read_pricing() == pricing {
                                    today_retry.remember(key.as_deref(), pricing, &today);
                                }
                                let (archived, save_failed) =
                                    today.save(&config, store, key.as_deref());
                                let TodayScan {
                                    snapshot,
                                    partial,
                                    models,
                                    counters,
                                } = today;
                                let retry_today = isolated && partial;
                                today_failures = if retry_today {
                                    today_failures.saturating_add(1)
                                } else {
                                    0
                                };
                                models_current = ModelWatch::Off as u8;
                                let sample = enabled && !partial;
                                let sample = sample && !isolated;
                                let rate = sample.then_some(RateReport {
                                    counters,
                                    observed_at: Instant::now(),
                                    revision,
                                });
                                home.today(&snapshot);
                                next_home = Some(Instant::now());
                                if next_shared_titles.is_some() {
                                    for row in &snapshot.sessions {
                                        if shared_keys.insert((row.tool, row.id.clone())) {
                                            next_shared_titles = Some(Instant::now());
                                        }
                                    }
                                }
                                {
                                    today_sequence = today_sequence.wrapping_add(1);
                                }
                                send(Update::Data {
                                    snapshot,
                                    partial,
                                    isolated,
                                    refresh,
                                    sequence: today_sequence,
                                    models: models.map(|models| (prices, models)),
                                    archived: archived.map(Box::new),
                                    rate,
                                });
                                if first_today {
                                    send(Update::History {
                                        history: store.history(calendar.day),
                                        reconciled: false,
                                        retained_days: Vec::new(),
                                    });
                                    first_today = false;
                                }
                                if save_failed {
                                    send(Update::HistoryError(
                                        "Could not save usage to the local history.",
                                    ));
                                }
                                let finished = Instant::now();
                                if whole {
                                    whole_due = finished + interval;
                                }
                                next_today = if retry_today {
                                    // Source notifications may have stopped along with the tool.
                                    force_today = true;
                                    if let Some(outcome) = full_scan.fail() {
                                        send(Update::FullScan(outcome));
                                    }
                                    finished + retry_after(RETRY, today_failures).min(interval)
                                } else if whole || waiting.is_empty() {
                                    whole_due
                                } else {
                                    let mut changed =
                                        changed_tools.lock().expect("the changed tools lock");
                                    changed.keep(waiting);
                                    finished
                                };
                                if save_failed {
                                    let retry = finished + HISTORY_RETRY;
                                    next_history =
                                        Some(next_history.map_or(retry, |due| due.min(retry)));
                                }
                                let source_changed = activity.scanned();
                                if config.preserve_deleted {
                                    next_kept.get_or_insert(finished + kept::INTERVAL);
                                }
                                let after_today = finished + HISTORY_QUIET;
                                // Totals and cost follow Today on their own. Message counts
                                // and active time on the Dashboard need the full reports.
                                schedule_model_readouts(
                                    show_counts.load(Ordering::Relaxed),
                                    spaced(models_scanned, after_today),
                                    &mut next_recent,
                                    &mut next_lifetime,
                                );
                                if smart {
                                    // Smart has no timer for these scans, so new activity
                                    // schedules the check against the full reports.
                                    next_history.get_or_insert(
                                        history_scanned.map_or(after_today, |last| {
                                            after_today.max(last + config.trend_interval)
                                        }),
                                    );
                                    next_lifetime.get_or_insert(after_today);
                                    next_recent.get_or_insert(after_today);
                                    if source_changed {
                                        for detail in &mut details {
                                            detail.wake_if_idle(after_today);
                                        }
                                    }
                                }
                            }
                            Err(message) => {
                                send(Update::Error(message, refresh));
                                if let Some(outcome) = full_scan.fail() {
                                    send(Update::FullScan(outcome));
                                }
                                today_failures = today_failures.saturating_add(1);
                                let wait = retry_after(RETRY, today_failures);
                                next_today = Instant::now() + wait.min(interval);
                                force_today = true;
                            }
                        }
                        event_limit = None;
                        continue;
                    }
                    let interrupted = || {
                        stop_worker.load(Ordering::Relaxed)
                            || pending.load(Ordering::Relaxed)
                            || refresh_worker.load(Ordering::Relaxed)
                    };
                    let revisions = details.map(|detail| detail.revision);
                    let detail_changed = |index: usize| {
                        worker_detail_revisions[index].load(Ordering::Relaxed) != revisions[index]
                    };
                    // An overdue scan finishes even when more usage is being written.
                    let background_cancelled = |overdue: bool| {
                        let stopped = if overdue {
                            stop_worker.load(Ordering::Relaxed)
                                || refresh_worker.load(Ordering::Relaxed)
                        } else {
                            interrupted()
                        };
                        stopped || (0..details.len()).any(detail_changed)
                    };
                    let background_interrupted = || background_cancelled(false);
                    let home_rows = show_home.load(Ordering::Relaxed);
                    let written = home_pace.is_due(source_revision.load(Ordering::Relaxed), now);
                    let quiet = event_limit.is_none() && !background_interrupted();
                    if !first_today
                        && home_rows > 0
                        && (written || quiet && next_home.is_some_and(|due| now >= due))
                    {
                        // A look for something new goes on while even more is written.
                        let cancelled = || {
                            background_cancelled(written)
                                || show_home.load(Ordering::Relaxed) != home_rows
                        };
                        let mut look = HomeLook {
                            config: &config,
                            agents: &agents,
                            home: &mut home,
                            titles: &mut titles,
                            project_roots: &mut project_roots,
                        };
                        // A finished preview is shown even if newer usage is waiting by now.
                        if let Some(rows) = look.rows(home_rows, cancelled)
                            && Calendar::read().as_ref().ok() == Some(&*calendar)
                        {
                            send(Update::HomeSessions(calendar.day, rows));
                        }
                        home_pace.looked(Instant::now());
                        next_home = home.retry_at();
                    }
                    if next_shared_titles.is_some_and(|due| now >= due) {
                        let epoch = share_titles.load(Ordering::Relaxed);
                        next_shared_titles = None;
                        if epoch != 0 {
                            let cancelled =
                                || interrupted() || share_titles.load(Ordering::Relaxed) != epoch;
                            let names = shared_titles.shared(
                                &config,
                                shared_keys.iter().cloned(),
                                &Default::default(),
                                cancelled,
                            );
                            if share_titles.load(Ordering::Relaxed) == epoch {
                                let whole = names.as_ref().is_some_and(|(_, more)| !more);
                                let delay = if whole { interval } else { HISTORY_RETRY };
                                send(Update::HubTitles(epoch, names.map(|(names, _)| names)));
                                next_shared_titles = Some(Instant::now() + delay);
                            }
                        }
                    }
                    let price_due = !first_today && next_prices.is_some_and(|at| now >= at);
                    if (refresh_prices || price_due) && event_limit.is_none() && !interrupted() {
                        let manual = std::mem::take(&mut refresh_prices);
                        if !manual {
                            let fresh = prices::fresh_for(&config.cache, SystemTime::now());
                            if !fresh.is_zero() {
                                next_prices = Some(Instant::now() + fresh);
                                continue;
                            }
                        }
                        reuse = ScanReuse::default();
                        let before = prices::revision(&config.cache);
                        let mut command = Command::new(&config.scanner);
                        command.args(["pricing", "refresh", "--json", "--no-spinner"]);
                        let no_wsl = wsl::Roots::default();
                        let cancelled = || {
                            interrupted() || (!manual && !background_prices.load(Ordering::Relaxed))
                        };
                        let result = run_scanner(&config, command, &no_wsl, cancelled);
                        let finished = Instant::now();
                        let delay = if result.is_ok() {
                            prices::INTERVAL
                        } else {
                            prices::RETRY
                        };
                        next_prices = scheduled_prices.then_some(finished + delay);
                        if before != prices::revision(&config.cache) {
                            next_today = finished;
                            force_today = true;
                            next_history = Some(finished);
                            for detail in &mut details {
                                detail.schedule(finished);
                            }
                        }
                        next_lifetime = Some(finished);
                        next_recent = next_lifetime;
                        send(Update::PriceRefresh(result.map(|_| ()).map_err(
                            |_| "Could not finish refreshing pricing catalogs. Try again.",
                        )));
                        continue;
                    }
                    // Reuse one report only while native watches cover its source scope. Unwatched
                    // inputs can change without advancing the revision.
                    let daily_revision = || {
                        if native_error.load(Ordering::Relaxed) {
                            return None;
                        }
                        (native_coverage
                            && !activity.noted.load(Ordering::Relaxed)
                            && !uses_wsl
                            && !interrupted()
                            && !reset.load(Ordering::Relaxed))
                        .then(|| {
                            (
                                source_revision.load(Ordering::Relaxed),
                                price_requested.load(Ordering::Relaxed),
                            )
                        })
                    };
                    let cache_scope = || {
                        let (sources, prices) = daily_revision()?;
                        Some((
                            sources,
                            prices,
                            config.tokscale_inputs.reuse_stamp(&config.cache)?,
                        ))
                    };
                    let next_detail = DetailSurface::ALL
                        .into_iter()
                        .filter_map(|surface| {
                            let index = surface.index();
                            let detail = details[index];
                            let due = detail.due.filter(|due| now >= *due)?;
                            let can_scan = detail.explicit
                                || (event_limit.is_none()
                                    && (detail.overdue(now) || !interrupted()));
                            (can_scan && !detail_changed(index)).then_some((
                                surface,
                                detail.view?,
                                due,
                            ))
                        })
                        .min_by_key(|&(_, _, due)| due);
                    if let Some((surface, view, _)) = next_detail {
                        let index = surface.index();
                        // Opening or refreshing the view gets one bounded attempt
                        // even during source activity. A queued change schedules a
                        // follow-up scan after Today catches up. A view that waited
                        // long enough gets the same.
                        let explicit = std::mem::take(&mut details[index].explicit)
                            || details[index].overdue(now);
                        let cancelled = || {
                            stop_worker.load(Ordering::Relaxed)
                                || detail_changed(index)
                                || (!explicit && interrupted())
                        };
                        let result = match view {
                            DetailView::Sessions => scan_sessions(
                                &config,
                                calendar,
                                store,
                                &mut titles,
                                &agents,
                                &mut project_roots,
                                cancelled,
                            )
                            .map(DetailReport::Sessions),
                            DetailView::Projects(range) => scan_projects(
                                &config,
                                calendar,
                                range,
                                &mut titles,
                                &agents,
                                &mut project_roots,
                                cancelled,
                            )
                            .map(Box::new)
                            .map(DetailReport::Projects),
                            DetailView::DashboardWork(range) => dashboard_work::scan(
                                &config,
                                calendar,
                                range,
                                &mut titles,
                                &agents,
                                &mut project_roots,
                                cancelled,
                            )
                            .map(Box::new)
                            .map(DetailReport::DashboardWork),
                            DetailView::Activity => scan_activity(
                                &config,
                                calendar,
                                store,
                                Some((&mut reuse.daily, &cache_scope)),
                                cancelled,
                            )
                            .map(DetailReport::Activity),
                            DetailView::Recap => scan_recap(
                                &config,
                                calendar,
                                &mut titles,
                                &agents,
                                &mut project_roots,
                                cancelled,
                            )
                            .map(Box::new)
                            .map(DetailReport::Recap),
                            DetailView::ModelTrends { pricing, extended } => {
                                let first = if extended {
                                    crate::calendar::activity_start(calendar.day)
                                } else {
                                    history::window_start(calendar.day)
                                };
                                extended
                                    .then(|| {
                                        scan_activity(
                                            &config,
                                            calendar,
                                            store,
                                            Some((&mut reuse.daily, &cache_scope)),
                                            cancelled,
                                        )
                                    })
                                    .transpose()
                                    .and_then(|activity| {
                                        scan_model_trends(
                                            &config, calendar, first, pricing, cancelled,
                                        )
                                        .map(|report| {
                                            DetailReport::ModelTrends { report, activity }
                                        })
                                    })
                            }
                        };
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        details[index].due = if cancelled() {
                            Some(Instant::now() + HISTORY_QUIET)
                        } else {
                            details[index].behind = None;
                            let failed = match &result {
                                Err(_)
                                | Ok(DetailReport::Activity(ActivityReport {
                                    warning: Some(_),
                                    ..
                                }))
                                | Ok(DetailReport::ModelTrends {
                                    activity:
                                        Some(ActivityReport {
                                            warning: Some(_), ..
                                        }),
                                    ..
                                }) => true,
                                Ok(DetailReport::ModelTrends { report, .. }) => {
                                    report.pricing_error.is_some()
                                }
                                Ok(_) => false,
                            };
                            let failures = &mut details[index].failures;
                            *failures = if failed { *failures + 1 } else { 0 };
                            let delay = match &result {
                                _ if failed => Some(retry_after(HISTORY_RETRY, *failures)),
                                Ok(DetailReport::Sessions(index)) if index.more_titles => {
                                    Some(HISTORY_QUIET)
                                }
                                Ok(DetailReport::DashboardWork(report)) if report.more_titles => {
                                    Some(HISTORY_QUIET)
                                }
                                Ok(DetailReport::Recap(_)) => None,
                                _ => (!smart).then_some(interval),
                            };
                            send(Update::Detail {
                                surface,
                                revision: revisions[index],
                                result,
                            });
                            delay.map(|delay| Instant::now() + delay)
                        };
                        continue;
                    }
                    let next_models = [next_lifetime, next_recent].into_iter().flatten().min();
                    let models_overdue = overdue(next_models, &mut models_waiting, now);
                    if !first_today
                        && event_limit.is_none()
                        && next_models.is_some_and(|due| now >= due)
                        && !background_cancelled(models_overdue)
                    {
                        let revision = price_requested.load(Ordering::Relaxed);
                        let cancelled = || {
                            background_cancelled(models_overdue)
                                || price_requested.load(Ordering::Relaxed) != revision
                        };
                        let due_now = |due: Option<Instant>| due.is_some_and(|due| now >= due);
                        let archive_revision = next_kept
                            .filter(|due| {
                                config.preserve_deleted
                                    && due.saturating_duration_since(now) < REUSE_WINDOW
                            })
                            .and_then(|_| cache_scope());
                        let pair =
                            if !models_overdue && due_now(next_recent) && due_now(next_lifetime) {
                                let current = || {
                                    cancelled()
                                        || archive_revision.is_some_and(|(sources, prices, _)| {
                                            daily_revision() != Some((sources, prices))
                                        })
                                };
                                scan_model_pair(
                                    &config,
                                    calendar,
                                    archive_revision.map(|(_, _, external)| external),
                                    current,
                                )
                            } else {
                                None
                            };
                        let updates = match pair {
                            Some(PairedModels {
                                recent,
                                lifetime,
                                prepared,
                            }) => {
                                reuse.archive =
                                    prepared.zip(archive_revision).map(|(windows, revision)| {
                                        PreparedArchive {
                                            windows,
                                            revision,
                                            read_at: now,
                                            calendar: calendar.clone(),
                                        }
                                    });
                                [
                                    Some(Update::RecentModels(revision, Ok(recent))),
                                    Some(Update::Lifetime(revision, Ok(lifetime))),
                                ]
                            }
                            None if next_recent == next_models => [
                                Some(Update::RecentModels(
                                    revision,
                                    scan_recent_models(&config, calendar, cancelled),
                                )),
                                None,
                            ],
                            None => [
                                Some(Update::Lifetime(
                                    revision,
                                    scan_lifetime(&config, calendar, cancelled),
                                )),
                                None,
                            ],
                        };
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        for update in updates.into_iter().flatten() {
                            let (recent, succeeded, matched) = match &update {
                                Update::RecentModels(_, result) => (
                                    true,
                                    result.is_ok(),
                                    result.as_ref().is_ok_and(|report| report.graph_matched),
                                ),
                                Update::Lifetime(_, result) => (
                                    false,
                                    result.is_ok(),
                                    result.as_ref().is_ok_and(|report| report.today.is_some()),
                                ),
                                _ => unreachable!("only model reads are scheduled here"),
                            };
                            let deadline = if recent {
                                &mut next_recent
                            } else {
                                &mut next_lifetime
                            };
                            *deadline = if cancelled() {
                                Some(Instant::now() + HISTORY_QUIET)
                            } else {
                                let kind = usize::from(recent);
                                let attempts = if succeeded {
                                    model_failures[kind] = 0;
                                    &mut unmatched_scans[kind]
                                } else {
                                    &mut model_failures[kind]
                                };
                                *attempts = if matched { 0 } else { *attempts + 1 };
                                let published = &mut published_prices[kind];
                                // Usage written during the scan can leave it partly priced, so
                                // try again soon. Some sources never match and wait for the
                                // regular schedule after a few attempts.
                                let settled = matched || *attempts > UNMATCHED_RETRIES;
                                if succeeded || settled || *published != Some(revision) {
                                    *published = succeeded.then_some(revision);
                                    if matched
                                        && let Update::Lifetime(_, Ok(report)) = &update
                                        && let Some(key) = scanner_key(&config)
                                    {
                                        let _ = store.save_models(&report.models, &key);
                                    }
                                    send(update);
                                }
                                if succeeded && !pending.load(Ordering::Relaxed) {
                                    models_current |= if recent {
                                        ModelWatch::Recent
                                    } else {
                                        ModelWatch::Lifetime
                                    } as u8;
                                }
                                let part = if recent {
                                    FullScanProgress::RECENT
                                } else {
                                    FullScanProgress::LIFETIME
                                };
                                let outcome = if succeeded {
                                    FullScan::Done
                                } else {
                                    FullScan::Failed
                                };
                                if let Some(outcome) = full_scan.finish(part, outcome) {
                                    send(Update::FullScan(outcome));
                                }
                                models_waiting = None;
                                models_scanned = Some(Instant::now());
                                let delay = if succeeded && settled {
                                    (!smart).then_some(interval)
                                } else if succeeded {
                                    Some(HISTORY_RETRY)
                                } else {
                                    Some(retry_after(HISTORY_RETRY, *attempts))
                                };
                                delay.map(|delay| Instant::now() + delay)
                            };
                        }
                        continue;
                    }
                    let history_overdue = overdue(next_history, &mut history_waiting, now);
                    if !first_today
                        && event_limit.is_none()
                        && next_history.is_some_and(|due| now >= due)
                        && !background_cancelled(history_overdue)
                    {
                        let cancelled = || background_cancelled(history_overdue);
                        let first = history::window_start(calendar.day);
                        let sharing = SessionSharing::read(&share_days);
                        let earlier = store.earlier_days(first);
                        let mut beside = None;
                        let history = if sharing == SessionSharing::Off {
                            scan_history(
                                &config,
                                calendar,
                                earlier,
                                first,
                                Some((&mut reuse.daily, &cache_scope)),
                                cancelled,
                            )
                        } else {
                            let reader =
                                (sharing == SessionSharing::Projects).then_some(ProjectReader {
                                    agents: &agents,
                                    titles: &mut titles,
                                    roots: &mut project_roots,
                                });
                            scan_shared_history(
                                &config, calendar, earlier, first, reader, cancelled,
                            )
                            .map(|scan| {
                                beside = Some((scan.today, scan.projects));
                                scan.days
                            })
                        };
                        if stop_worker.load(Ordering::Relaxed) {
                            break;
                        }
                        if Calendar::read().as_ref().ok() != Some(&*calendar) {
                            continue;
                        }
                        if cancelled() {
                            next_history = Some(Instant::now() + HISTORY_QUIET);
                        } else {
                            history_waiting = None;
                            history_scanned = Some(Instant::now());
                            let mut complete = false;
                            match history {
                                Ok(mut days) => {
                                    let mut saved = store.drop_moved(&days).is_ok();
                                    days.retain(|day| day.day >= first);
                                    home.history(&days, calendar.day);
                                    next_home = Some(Instant::now());
                                    let mut retained_days = Vec::new();
                                    let mut shared = beside.is_some().then(|| Ok(Vec::new()));
                                    let mut room = history::MAX_SHARED_SESSIONS;
                                    claim_sessions(&config, store);
                                    let rows = days.iter().flat_map(|day| &day.sessions);
                                    shared_keys =
                                        rows.map(|row| (row.tool, row.id.clone())).collect();
                                    if next_shared_titles.is_some() {
                                        next_shared_titles = Some(Instant::now());
                                    }
                                    for day in days {
                                        if cancelled() {
                                            break;
                                        }
                                        match store.record(&day) {
                                            Ok(totals) => {
                                                if totals.tokens != snapshot_totals(&day) {
                                                    retained_days.push(day.day);
                                                }
                                                if let Some(Ok(rows)) = &mut shared {
                                                    if let Some(day) =
                                                        store.session_day(&day, totals, &mut room)
                                                    {
                                                        rows.push(day);
                                                    } else {
                                                        shared = Some(Err(
                                                            history::SessionDayError::TooLarge,
                                                        ));
                                                    }
                                                }
                                            }
                                            Err(_) => saved = false,
                                        }
                                    }
                                    if stop_worker.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    if cancelled() {
                                        next_history = Some(Instant::now() + HISTORY_QUIET);
                                        continue;
                                    }
                                    send(Update::History {
                                        history: store.history(calendar.day),
                                        reconciled: saved,
                                        retained_days,
                                    });
                                    // A scan for another choice is followed by one for this.
                                    if sharing != SessionSharing::Off
                                        && SessionSharing::read(&share_days) == sharing
                                    {
                                        let rows = shared.filter(|_| saved).zip(beside).map_or(
                                            Err(history::SessionDayError::Unavailable),
                                            |(rows, (today, projects))| {
                                                Ok(history::SharedDays::new(
                                                    rows?, &today, projects,
                                                ))
                                            },
                                        );
                                        send(Update::HubSessionDays(calendar.day, rows));
                                    }
                                    if !saved {
                                        send(Update::HistoryError(
                                            "Some history days could not be saved.",
                                        ));
                                    }
                                    complete = saved;
                                }
                                Err(message) => send(Update::HistoryError(message)),
                            }
                            history_failures = if complete { 0 } else { history_failures + 1 };
                            let delay = if complete {
                                (!smart).then_some(config.trend_interval.max(interval))
                            } else {
                                Some(retry_after(HISTORY_RETRY, history_failures))
                            };
                            next_history = delay.map(|delay| Instant::now() + delay);
                            let outcome = if complete {
                                FullScan::Done
                            } else {
                                FullScan::HistoryFailed
                            };
                            if let Some(outcome) =
                                full_scan.finish(FullScanProgress::HISTORY, outcome)
                            {
                                send(Update::FullScan(outcome));
                            }
                        }
                        continue;
                    }
                    let kept_overdue = overdue(next_kept, &mut kept_waiting, now);
                    if !first_today
                        && event_limit.is_none()
                        && next_kept.is_some_and(|due| now >= due)
                        && !background_cancelled(kept_overdue)
                    {
                        let prepared = reuse
                            .archive
                            .take()
                            .filter(|archive| archive.current(cache_scope(), calendar));
                        let cancelled = || {
                            background_cancelled(kept_overdue)
                                || prepared.as_ref().is_some_and(|archive| {
                                    let (sources, prices, _) = archive.revision;
                                    daily_revision() != Some((sources, prices))
                                })
                        };
                        let waiting =
                            || pending.load(Ordering::Relaxed) || Instant::now() >= next_today;
                        let saved = (config.kept).update(
                            &config,
                            &calendar.zone,
                            cancelled,
                            waiting,
                            prepared.as_ref().map(|archive| &archive.windows),
                        );
                        if saved == Err(kept::SAVE_ERROR) {
                            send(Update::HistoryError(
                                "Could not save usage to the local history.",
                            ));
                        }
                        next_kept = if saved.is_ok() {
                            (kept_failures, kept_waiting) = (0, None);
                            None
                        } else if cancelled() || saved == Err(kept::PAUSED) {
                            Some(Instant::now() + HISTORY_QUIET)
                        } else {
                            kept_failures += 1;
                            Some(Instant::now() + retry_after(HISTORY_RETRY, kept_failures))
                        };
                        continue;
                    }
                    let wake_at = if first_today || event_limit.is_some() {
                        next_today
                    } else {
                        [
                            next_history,
                            next_models,
                            details.iter().filter_map(|detail| detail.due).min(),
                            next_home.filter(|_| {
                                show_home.load(Ordering::Relaxed) > 0 && !background_interrupted()
                            }),
                            next_shared_titles,
                            next_kept,
                            next_prices.filter(|_| !interrupted()),
                        ]
                        .into_iter()
                        .flatten()
                        .fold(next_today, Instant::min)
                    };
                    let home_due = home_pace
                        .note(source_revision.load(Ordering::Relaxed), Instant::now())
                        .filter(|_| !first_today && show_home.load(Ordering::Relaxed) > 0);
                    let wake_at = [
                        retry_watch,
                        home_due,
                        (reset.load(Ordering::Relaxed) || native_error.load(Ordering::Relaxed))
                            .then_some(watch_cooldown),
                    ]
                    .into_iter()
                    .flatten()
                    .fold(wake_at, Instant::min);
                    let wait = wake_at
                        .saturating_duration_since(Instant::now())
                        .min(CLOCK_CHECK);
                    match incoming.recv_timeout(wait) {
                        Ok(Request::TrayQuota(enabled)) => {
                            show_quota = enabled;
                            read_quota |= quota_sources.set_enabled(enabled);
                        }
                        Ok(Request::HomeSessions) => next_home = Some(Instant::now()),
                        // A source that never matches or keeps failing waits for its schedule.
                        Ok(Request::ModelReadout(watch)) => schedule_model_readouts(
                            [ModelWatch::Lifetime, ModelWatch::Recent]
                                .into_iter()
                                .zip(unmatched_scans.into_iter().zip(model_failures))
                                .filter(|&(_, (misses, failures))| {
                                    misses.max(failures) > UNMATCHED_RETRIES
                                })
                                .fold(watch as u8 & !models_current, |watch, (kind, _)| {
                                    watch & !(kind as u8)
                                }),
                            spaced(models_scanned, Instant::now() + HISTORY_QUIET),
                            &mut next_recent,
                            &mut next_lifetime,
                        ),
                        Ok(Request::HubSessionDays) => next_history = Some(Instant::now()),
                        Ok(Request::HubTitles) => next_shared_titles = Some(Instant::now()),
                        Ok(Request::RefreshPrices) => {
                            refresh_prices = true;
                        }
                        Ok(Request::PriceSchedule) => (),
                        Ok(Request::ToolScan(scan)) => {
                            let tool = scan.tool;
                            let prices = price_requested.load(Ordering::Relaxed);
                            let pricing = today_retry::Pricing::read(&config, prices);
                            let result = (|| {
                                let stale = "Today's usage changed. Try scanning this tool again.";
                                if scan.sequence != today_sequence
                                    || scan.prices != prices
                                    || scan.snapshot.day != calendar.day
                                {
                                    return Err(stale);
                                }
                                if !config.tracks(tool) {
                                    return Err("This tool is not tracked.");
                                }
                                let fresh =
                                    scan_tool_today(&config, calendar, tool, &stop_worker, true)?;
                                if stop_worker.load(Ordering::Relaxed)
                                    || Calendar::read().as_ref().ok() != Some(&*calendar)
                                    || prices != price_requested.load(Ordering::Relaxed)
                                {
                                    return Err(stale);
                                }
                                let combined = scan.merge(fresh)?;
                                let key = scanner_key(&config);
                                if today_retry::Pricing::read(&config, prices) == pricing {
                                    today_retry.remember_manual(key.as_deref(), pricing, &combined);
                                }
                                let (archived, save_failed) =
                                    combined.save(&config, store, key.as_deref());
                                reuse = ScanReuse::default();
                                models_current = ModelWatch::Off as u8;
                                home.today(&combined.snapshot);
                                next_home = Some(Instant::now());
                                today_sequence = today_sequence.wrapping_add(1);
                                send(Update::Data {
                                    snapshot: combined.snapshot,
                                    partial: false,
                                    isolated: false,
                                    refresh,
                                    sequence: today_sequence,
                                    models: combined.models.map(|models| (prices, models)),
                                    archived: archived.map(Box::new),
                                    rate: None,
                                });
                                if save_failed {
                                    send(Update::HistoryError(
                                        "Could not save usage to the local history.",
                                    ));
                                }
                                Ok(())
                            })();
                            send(Update::ToolScan(tool, result));
                        }
                        Ok(Request::PricingChanged) => {
                            next_lifetime = Some(Instant::now());
                            next_recent = next_lifetime;
                        }
                        Ok(request @ (Request::Refresh { .. } | Request::FullScan)) => {
                            reuse = ScanReuse::default();
                            let today_only =
                                matches!(request, Request::Refresh { today_only: true });
                            if matches!(request, Request::FullScan) {
                                full_scan.start();
                            }
                            refresh_worker.store(false, Ordering::Relaxed);
                            if config.scan_wsl && !today_only {
                                config.wsl_sources.invalidate();
                            }
                            next_today = Instant::now();
                            force_today = true;
                            if !today_only {
                                next_history = Some(next_today);
                                next_lifetime = Some(next_today);
                                next_recent = next_lifetime;
                                for detail in &mut details {
                                    detail.schedule(next_today);
                                }
                            }
                        }
                        Ok(Request::Detail {
                            surface,
                            revision,
                            view,
                        }) => {
                            details[surface.index()].select(view, revision, Instant::now());
                        }
                        Ok(Request::Titles) => {
                            title_pending.store(false, Ordering::Relaxed);
                            if share_titles.load(Ordering::Relaxed) != 0 {
                                let due = Instant::now() + DEBOUNCE;
                                next_shared_titles =
                                    Some(next_shared_titles.map_or(due, |next| next.min(due)));
                            }
                            for detail in &mut details {
                                if detail.view == Some(DetailView::Sessions) {
                                    let due = Instant::now() + DEBOUNCE;
                                    detail.schedule(detail.due.map_or(due, |next| next.min(due)));
                                }
                            }
                        }
                        Ok(Request::Changed) => {
                            pending.store(false, Ordering::Relaxed);
                            let now = Instant::now();
                            let limit = *event_limit.get_or_insert(now + MAX_DEBOUNCE);
                            // A log that was last written during a scan has been quiet since.
                            let written =
                                changed_tools.lock().expect("the changed tools lock").last;
                            next_today = (written.unwrap_or(now) + DEBOUNCE).min(limit);
                            for detail in &mut details {
                                detail.changed(next_today + HISTORY_QUIET, now);
                            }
                        }
                        Ok(Request::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => (),
                    }
                }
            })
        };
        Self {
            requests,
            updates,
            turns,
            stopping,
            refresh_pending,
            refresh_revision,
            detail_revisions,
            turn_revision,
            watching_sessions,
            watching_home,
            calm_sessions,
            watching_counts,
            sharing_session_days,
            hub_title_epoch,
            rate_revision,
            price_revision,
            auto_prices,
            worker: Some(Worker {
                thread: worker,
                left_behind,
            }),
            _codex_work: observer,
        }
    }

    /// Ends the scans that run and starts none.
    /// Stops the worker and waits for it, so it doesn't wake the app any more.
    pub(crate) fn end(&mut self) {
        self.stop();
        if let Some(worker) = self.worker.take() {
            worker.finish(STOP_WAIT);
        }
    }

    pub(crate) fn stop(&self) {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Stop);
    }

    pub fn refresh_prices(&self) {
        let _ = self.requests.send(Request::RefreshPrices);
    }

    pub fn schedule_prices(&self, enabled: bool) {
        if self.auto_prices.swap(enabled, Ordering::Relaxed) != enabled {
            let _ = self.requests.send(Request::PriceSchedule);
        }
    }

    pub fn reprice(&self) {
        self.price_revision.fetch_add(1, Ordering::Relaxed);
        let _ = self.requests.send(Request::PricingChanged);
    }

    pub fn is_current_price(&self, revision: u64) -> bool {
        self.price_revision.load(Ordering::Relaxed) == revision
    }

    /// Returns a number that only the scans started from now on report.
    pub fn refresh(&self) -> u64 {
        let refresh = self.refresh_revision.fetch_add(1, Ordering::Relaxed) + 1;
        self.request_refresh(false);
        refresh
    }

    pub(crate) fn scan_tool(&self, scan: ToolScan) -> bool {
        self.requests
            .send(Request::ToolScan(Box::new(scan)))
            .is_ok()
    }

    pub(crate) fn price_revision(&self) -> u64 {
        self.price_revision.load(Ordering::Relaxed)
    }

    /// Refreshes every report and answers with `Update::FullScan` once they are all in.
    pub fn full_scan(&self) {
        self.refresh_pending.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::FullScan);
    }

    /// `calm` waits for new usage instead of looking again and again.
    pub(crate) fn watch_home_sessions(&self, rows: u8, calm: bool) {
        let changed = self.calm_sessions.swap(calm, Ordering::Relaxed) && !calm;
        if self.watching_home.swap(rows, Ordering::Relaxed) != rows || changed {
            let _ = self.requests.send(Request::HomeSessions);
        }
    }

    /// Sends the sessions of Home again after `Config::hide_titles` changed.
    pub(crate) fn titles_changed(&self) {
        let _ = self.requests.send(Request::HomeSessions);
    }

    /// Keeps message counts and active time current while a Dashboard shows them.
    pub(crate) fn watch_model_counts(&self, watch: ModelWatch) {
        let previous = self.watching_counts.swap(watch as u8, Ordering::Relaxed);
        if watch as u8 & !previous != 0 {
            self.request_models(watch);
        }
    }

    pub(crate) fn request_models(&self, watch: ModelWatch) {
        let _ = self.requests.send(Request::ModelReadout(watch));
    }

    pub(crate) fn watch_hub_session_days(&self, sharing: SessionSharing) {
        let previous = self
            .sharing_session_days
            .swap(sharing as u8, Ordering::Relaxed);
        if previous != sharing as u8 && sharing != SessionSharing::Off {
            let _ = self.requests.send(Request::HubSessionDays);
        }
    }

    pub(crate) fn watch_hub_title_index(&self, epoch: u64) {
        if self.hub_title_epoch.swap(epoch, Ordering::Relaxed) != epoch {
            let _ = self.requests.send(Request::HubTitles);
        }
    }

    pub fn set_tray_quota(&self, enabled: bool) {
        let _ = self.requests.send(Request::TrayQuota(enabled));
    }

    fn request_refresh(&self, today_only: bool) {
        self.refresh_pending.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Refresh { today_only });
    }

    pub fn set_live_rate(&self, enabled: bool) {
        let revision = self.rate_revision.load(Ordering::Relaxed);
        if (revision % 2 == 1) != enabled {
            self.rate_revision
                .store(revision.wrapping_add(1), Ordering::Relaxed);
            if enabled {
                self.request_refresh(true);
            }
        }
    }

    pub fn is_current_rate(&self, report: &RateReport) -> bool {
        self.rate_revision.load(Ordering::Relaxed) == report.revision
    }

    pub fn watch_detail(&self, surface: DetailSurface, view: Option<DetailView>) -> u64 {
        if surface == DetailSurface::Main {
            self.watching_sessions
                .store(view == Some(DetailView::Sessions), Ordering::Relaxed);
        }
        let revision = self.detail_revisions[surface.index()]
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        let _ = self.requests.send(Request::Detail {
            surface,
            revision,
            view,
        });
        revision
    }

    /// Reads a conversation on a thread of its own, since a long one would hold up the usage.
    pub fn watch_turns(&self, transcript: Option<Transcript>) -> u64 {
        let revision = self
            .turn_revision
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        if let Some(transcript) = transcript {
            let (publish, wake) = self.turns.clone();
            let (stopping, current) = (self.stopping.clone(), self.turn_revision.clone());
            thread::spawn(move || {
                let cancelled = || {
                    stopping.load(Ordering::Relaxed) || current.load(Ordering::Relaxed) != revision
                };
                let result = transcripts::read_turns(&transcript, cancelled);
                if !cancelled() && publish.send(Update::Turns { revision, result }).is_ok() {
                    wake();
                }
            });
        }
        revision
    }
}

fn title_file(home: &std::path::Path, path: &std::path::Path) -> bool {
    if !path
        .parent()
        .is_some_and(|parent| parent == home || parent == home.join("sqlite"))
    {
        return false;
    }
    title_name(path)
}

fn title_name(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name == "session_index.jsonl"
                || (name.starts_with("state_")
                    && [".sqlite", ".sqlite-wal", ".sqlite-shm"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix)))
        })
}

fn scanner_key(config: &Config) -> Option<String> {
    let meta = std::fs::metadata(&config.scanner).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    serde_json::to_string(&(
        path_units(&config.scanner),
        meta.len(),
        modified.as_nanos(),
        scanner_clients(config, config.cursor_ready()),
        config.codex_work_logs().is_some(),
        config
            .cursor_ready()
            .then(|| path_units(&config.cursor_cache)),
        config
            .antigravity_cache_ready
            .then(|| path_units(&config.antigravity_cache)),
        path_units(&config.amp_exports),
        path_units(&source_paths::amp_legacy(&config.scanner_home)),
    ))
    .ok()
}

fn request_watch_rescan(event: &notify::Event, reset: &AtomicBool) -> bool {
    let lost = event.need_rescan();
    if lost {
        reset.store(true, Ordering::Relaxed);
    }
    lost
}

/// Windows also reports the folder of a file that was written, sometimes only when a scan opens
/// that folder much later. The file has an event of its own.
fn drop_folder_changes(event: &mut notify::Event) {
    if matches!(event.kind, EventKind::Modify(ModifyKind::Any)) {
        event.paths.retain(|path| !path.is_dir());
    }
}

fn watch_shm(path: &std::path::Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with("-shm"))
}

struct WatchCoverage {
    stable: bool,
    complete: bool,
    missed: Vec<watch_fallback::Root>,
}

fn update_watches(
    watcher: Option<&mut impl Watcher>,
    roots: &[PathBuf],
    codex_db_dir: Option<&PathBuf>,
    watched: &mut BTreeMap<PathBuf, RecursiveMode>,
    reset: bool,
) -> WatchCoverage {
    let mut desired = BTreeMap::new();
    let mut reachable_roots = true;
    let mut required = Vec::with_capacity(roots.len());
    // Watching a folder in a stopped distribution would start it.
    let running = wsl::RunningDistributions::default();
    for root in roots.iter().filter(|root| running.reaches(root)) {
        let directory = root.is_dir();
        let parent = root.ancestors().skip(1).find(|parent| parent.is_dir());
        if let Some(parent) = parent {
            desired
                .entry(parent.to_path_buf())
                .or_insert(RecursiveMode::NonRecursive);
        } else if !directory {
            reachable_roots = false;
        }
        if directory {
            desired.insert(root.clone(), RecursiveMode::Recursive);
        }
        required.push((
            watch_fallback::Root::tree(root.clone()),
            directory.then_some(root.as_path()).or(parent),
            parent,
        ));
    }
    if let Some(dir) = codex_db_dir.filter(|dir| running.reaches(dir)) {
        if dir.is_dir() {
            desired
                .entry(dir.clone())
                .or_insert(RecursiveMode::NonRecursive);
        }
        if let Some(home) = dir.parent() {
            let anchor = if home.is_dir() {
                desired
                    .entry(home.to_path_buf())
                    .or_insert(RecursiveMode::NonRecursive);
                Some(home)
            } else {
                home.ancestors()
                    .skip(1)
                    .find(|path| desired.contains_key(*path))
            };
            required.extend([
                (
                    watch_fallback::Root::titles(home.to_path_buf()),
                    anchor,
                    None,
                ),
                (
                    watch_fallback::Root::titles(dir.clone()),
                    desired
                        .contains_key(dir)
                        .then_some(dir.as_path())
                        .or(anchor),
                    anchor,
                ),
            ]);
        }
    }
    let expected = desired.len();
    let stable = watcher.is_some()
        && reachable_roots
        && !reset
        && !desired.is_empty()
        && *watched == desired;
    if let Some(watcher) = watcher {
        watched.retain(|path, mode| {
            if !reset && desired.get(path) == Some(mode) {
                return true;
            }
            let _ = watcher.unwatch(path);
            false
        });
        for (path, mode) in desired {
            if let std::collections::btree_map::Entry::Vacant(entry) = watched.entry(path)
                && watcher.watch(entry.key(), mode).is_ok()
            {
                entry.insert(mode);
            }
        }
    } else {
        watched.clear();
    }

    WatchCoverage {
        stable,
        complete: reachable_roots && expected > 0 && watched.len() == expected,
        missed: required
            .into_iter()
            .filter_map(|(root, path, anchor)| {
                let missing = path.is_none_or(|path| !watched.contains_key(path))
                    || anchor.is_some_and(|path| !watched.contains_key(path));
                missing.then_some(root)
            })
            .collect(),
    }
}

/// Clears the archive when asked. Otherwise returns the result of an earlier clear that the
/// window has not read, so another restart does not lose it.
fn finish_clear(updates: &Receiver<Update>, archive: Option<PathBuf>) -> Option<bool> {
    if let Some(root) = archive {
        return Some(history::clear(&root).is_ok());
    }
    updates.try_iter().find_map(|update| match update {
        Update::ArchiveCleared(cleared) => Some(cleared),
        _ => None,
    })
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.end();
    }
}

struct Worker {
    thread: JoinHandle<()>,
    /// Another collector may be using the shared cache folders by now.
    left_behind: Arc<AtomicBool>,
}

impl Worker {
    /// Waits for a stopped worker. One that hangs on an unreachable folder is left to end
    /// by itself, and it checks for the stop before it saves a report.
    fn finish(self, wait: Duration) {
        let end = Instant::now() + wait;
        while !self.thread.is_finished() {
            if Instant::now() >= end {
                self.left_behind.store(true, Ordering::Relaxed);
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::scanner;

    #[cfg(windows)]
    #[test]
    fn lost_notifications_rebuild_native_watch_coverage() {
        let reset = AtomicBool::new(false);
        let overflow = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert!(request_watch_rescan(&overflow, &reset));
        assert!(reset.load(Ordering::Relaxed));
    }

    #[cfg(windows)]
    #[test]
    fn claude_projects_junction_preserves_native_usage_notifications() {
        use std::io::Write;

        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        std::fs::create_dir_all(&config.claude_home).unwrap();
        let projects = config.claude_home.join("projects");
        let target = root.path().join("physical");
        let transcript = Path::new("project/fixture.jsonl");
        std::fs::create_dir_all(target.join("project")).unwrap();
        let physical = target.join(transcript);
        std::fs::write(&physical, "{}\n").unwrap();
        crate::platform::testing::link_folder(&target, &projects);
        assert!(source_paths::watch_roots(&config).contains(&projects));

        let (send, events) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(send).unwrap();
        let mut watched = BTreeMap::new();
        let coverage = update_watches(
            Some(&mut watcher),
            std::slice::from_ref(&projects),
            None,
            &mut watched,
            false,
        );
        assert!(coverage.complete, "the Claude projects watch is incomplete");

        std::fs::OpenOptions::new()
            .append(true)
            .open(physical)
            .unwrap()
            .write_all(b"{}\n")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("a write through the physical target must wake the Claude projects watch")
                .unwrap();
            if event.paths.iter().any(|path| {
                path.ends_with(transcript) && source_paths::relevant_change(&projects, path)
            }) {
                break;
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_scanner_gets_no_folder_of_a_stopped_distribution() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        // Tests see every distribution as stopped.
        let stopped = PathBuf::from(r"\\wsl.localhost\Stopped\home\test\sessions");
        let local = root.path().join("sessions");
        config.extra_roots = [(Tool::Codex, vec![stopped, local.clone()])].into();
        let paths = config.scan_folders(&wsl::RunningDistributions::default());
        assert_eq!(paths, [(Tool::Codex, vec![local])].into());

        let hermes = |distribution: &str| format!(r"\\wsl.localhost\{distribution}\home\test");
        let mut command = Command::new("scanner");
        command.env("CODEX_HOME", hermes("Stopped"));
        let inherited = [
            ("HERMES_HOME", hermes("Stopped")),
            ("DSH_HOME", hermes("Started")),
        ];
        hide_stopped_folders(
            &mut command,
            inherited
                .into_iter()
                .map(|(name, value)| (name.into(), value.into())),
            Path::new("missing"),
            &wsl::RunningDistributions::fixture(&["Started"]),
        );
        let changed: BTreeMap<_, _> = command.get_envs().collect();
        let missing = Some(std::ffi::OsStr::new("missing"));
        assert_eq!(changed.len(), 2);
        assert_eq!(changed[std::ffi::OsStr::new("HERMES_HOME")], missing);
        assert_eq!(changed[std::ffi::OsStr::new("CODEX_HOME")], missing);
    }

    fn parse_report(
        bytes: &[u8],
        day: NaiveDate,
        live_rate: bool,
    ) -> Result<TodayScan, &'static str> {
        read_today(serde_json::from_slice(bytes).unwrap(), day, live_rate)
    }

    #[test]
    fn the_scanner_is_not_started_without_a_tool_to_read() {
        let root = tempfile::tempdir().unwrap();
        // This scanner can't start.
        let mut config = Config::fixture(root.path());
        config.scanner = root.path().join("missing.exe");
        let calendar = Calendar::read().unwrap();
        let stop = AtomicBool::new(false);
        assert!(scan_today(&config, &calendar, &stop, false, false).is_err());

        config.untracked = Tool::ALL.into();
        config.untracked.remove(&Tool::Cursor);
        config.cursor_error = Some("The export folder can't be read.");
        let today = scan_today(&config, &calendar, &stop, false, false).unwrap();
        assert_eq!(today.snapshot.total, 0);
        let first = calendar.day - chrono::Days::new(2);
        let days = scan_history(&config, &calendar, Vec::new(), first, None, || false).unwrap();
        assert_eq!(days.len(), 2);
        assert!(scan_lifetime(&config, &calendar, || false).is_ok());
        assert!(scan_recent_models(&config, &calendar, || false).is_ok());
        assert!(scan_model_trends(&config, &calendar, first, true, || false).is_ok());
    }

    #[test]
    fn a_restart_leaves_a_hung_worker_and_its_folders_alone() {
        use std::fs;

        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.scan_wsl = true;
        let write = |path: &str, bytes: &[u8]| {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        };
        let mut collector = Collector::start(config.clone(), false, || ());
        let (release, wait) = mpsc::channel::<()>();
        let (ended, end) = mpsc::channel();
        let left_behind = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&left_behind);
        let old = config.clone();
        let hung = Worker {
            thread: thread::spawn(move || {
                let cleanup = amp_cache::Cleanup::new(&old, flag);
                let _ = wait.recv();
                drop(cleanup);
                let _ = ended.send(());
            }),
            left_behind,
        };
        collector.stop();
        let first = collector.worker.replace(hung).unwrap();
        first.finish(Duration::from_secs(20));

        // Copies from an earlier run go away even though the setting is now off.
        write("tokscale/wsl-staging/h00000000/.token-monitor-copy", b"");
        let copy = write("tokscale/wsl-staging/h00000000/kilo.db", b"rows");
        config.scan_wsl = false;
        let start = Instant::now();
        collector.restart(config.clone(), false, false, || ());
        assert!(start.elapsed() < STOP_WAIT);
        // The new collector works, although the old one never ended.
        collector
            .updates
            .recv_timeout(Duration::from_secs(20))
            .unwrap();
        assert_eq!(copy.exists(), !cfg!(windows));
        drop(collector);

        write(
            "tokscale/amp-cache/threads/.token-monitor-imported/.token-monitor-rust",
            b"",
        );
        let thread = write(
            "tokscale/amp-cache/threads/.token-monitor-imported/T-new.json",
            b"{}",
        );
        drop(release);
        end.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(thread.is_file());
    }

    #[test]
    fn another_restart_passes_on_an_unread_clear_result() {
        let (publish, updates) = mpsc::channel();
        assert_eq!(finish_clear(&updates, None), None);
        for cleared in [true, false] {
            publish.send(Update::Reset).unwrap();
            publish.send(Update::ArchiveCleared(cleared)).unwrap();
            assert_eq!(finish_clear(&updates, None), Some(cleared));
            assert_eq!(finish_clear(&updates, None), None);
        }
        let root = tempfile::tempdir().unwrap();
        assert_eq!(finish_clear(&updates, Some(root.path().into())), Some(true));
    }

    #[test]
    fn cancelling_a_wrapped_scanner_does_not_wait_for_its_child() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        // The command shell passes its output pipe to the process it waits for.
        config.scanner = scanner(root.path(), "@ping -n 20 127.0.0.1", "sleep 20; true");
        let start = Instant::now();
        let command = Command::new(&config.scanner);
        let result = run_scanner(&config, command, &wsl::Roots::default(), || {
            start.elapsed() > Duration::from_millis(500)
        });
        assert!(result.is_err());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    /// Prints the file `report.json` and ends with this code.
    fn printing_scanner(root: &std::path::Path, code: u8) -> PathBuf {
        scanner(
            root,
            &format!("@type \"%~dp0report.json\"\r\n@exit /b {code}"),
            &format!(r#"cat "${{0%/*}}/report.json"; exit {code}"#),
        )
    }

    /// Runs a session scan with a scanner that saves its arguments and prints `report`.
    fn scan_generated_sessions(
        root: &std::path::Path,
        report: &[u8],
    ) -> Result<SessionIndex, &'static str> {
        scan_sessions_of(root, report, Config::fixture(root))
    }

    fn scan_sessions_of(
        root: &std::path::Path,
        report: &[u8],
        mut config: Config,
    ) -> Result<SessionIndex, &'static str> {
        config.scanner = scanner(
            root,
            "@echo %*>\"%~dp0args\"\r\n@type \"%~dp0report\"",
            r#"echo "$@" > "${0%/*}/args"; cat "${0%/*}/report""#,
        );
        std::fs::write(root.join("report"), report).unwrap();
        let calendar = Calendar {
            day: NaiveDate::from_ymd_opt(2027, 1, 6).unwrap(),
            zone: "America/Chicago".into(),
        };
        scan_sessions(
            &config,
            &calendar,
            &Store::new(root, "generated", &calendar.zone),
            &mut TitleCache::default(),
            &agent_sources::AgentRoots::default(),
            &mut ProjectRoots::new(&config),
            || false,
        )
    }

    #[test]
    fn a_session_scan_leaves_the_titles_out_while_they_are_off() {
        let window = json!({"groupBy": SESSION_WORKSPACE_GROUP, "entries": [{
            "client": "codex", "sessionId": "one",
            "model": "example", "input": 5, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "messageCount": 1
        }], "sessions": [{
            "client": "codex", "sessionId": "one", "title": "Rename the harbor"
        }]});
        let names = [
            "all",
            "today",
            "yesterday",
            "week",
            "last7",
            "month",
            "last30",
        ];
        let windows: BTreeMap<_, _> = names.into_iter().map(|name| (name, &window)).collect();
        let report = json!({"schemaVersion": 1, "windows": windows}).to_string();
        let today = NaiveDate::from_ymd_opt(2027, 1, 6).unwrap();
        for hidden in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let config = Config::fixture(root.path());
            config.hide_titles.store(hidden, Ordering::Relaxed);
            let index = scan_sessions_of(root.path(), report.as_bytes(), config).unwrap();
            let [row] = &index.rows[..] else {
                panic!("one session expected")
            };
            assert_eq!([row.titled, row.title_hidden], [!hidden, hidden]);
            assert_eq!(row.title.contains("harbor"), !hidden, "{}", row.title);
            let range = SessionRange::AllDates;
            let found = index.search("harbor", None, range, today, &BTreeMap::new());
            assert_eq!(found.is_empty(), hidden);
        }
    }

    #[test]
    fn a_session_scan_asks_for_every_range_and_reads_a_large_report() {
        let window = |tokens: u64| {
            json!({"groupBy": SESSION_WORKSPACE_GROUP, "entries": [{
                "client": "codex", "sessionId": "one", "model": "example", "input": tokens,
                "output": 0, "cacheRead": 0, "cacheWrite": 0, "messageCount": 1
            }]})
        };
        let mut batch = json!({"schemaVersion": 1, "windows": {
            "all": window(64), "today": window(1), "yesterday": window(2), "week": window(4),
            "last7": window(8), "month": window(16), "last30": window(32),
        }});
        let root = tempfile::tempdir().unwrap();
        let mut report = batch.to_string().into_bytes();
        // More than one report may hold, as with thousands of sessions in seven ranges.
        report.resize(REPORT_LIMIT as usize + 4096, b' ');
        let index = scan_generated_sessions(root.path(), &report).unwrap();
        let day = NaiveDate::from_ymd_opt(2027, 1, 6).unwrap();
        for (range, tokens) in [
            (SessionRange::AllDates, 64),
            (SessionRange::Today, 1),
            (SessionRange::Yesterday, 2),
            (SessionRange::ThisWeek, 4),
            (SessionRange::Last7Days, 8),
            (SessionRange::ThisMonth, 16),
            (SessionRange::Last30Days, 32),
        ] {
            assert_eq!(index.period(range, day).total.tokens, tokens);
        }
        let arguments = std::fs::read_to_string(root.path().join("args")).unwrap();
        let windows: Vec<_> = arguments
            .split_whitespace()
            .map(|argument| argument.trim_matches('"'))
            .skip_while(|argument| *argument != "--window")
            .take_while(|argument| *argument != "--client")
            .filter(|argument| *argument != "--window")
            .collect();
        assert_eq!(
            windows,
            [
                "today:2027-01-06:2027-01-06",
                "month:2027-01-01:2027-01-06",
                "yesterday:2027-01-05:2027-01-05",
                "week:2027-01-04:2027-01-06",
                "last7:2026-12-31:2027-01-06",
                "last30:2026-12-08:2027-01-06",
                "all::",
            ]
        );

        batch["windows"].as_object_mut().unwrap().remove("week");
        let result = scan_generated_sessions(root.path(), batch.to_string().as_bytes());
        assert_eq!(
            result.err(),
            Some("The scanner did not return every session range.")
        );
    }

    #[test]
    fn an_oversized_report_is_named_before_the_scanner_failure_it_causes() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.scanner = scanner(
            root.path(),
            "@echo 0123456789\r\n@exit /b 1",
            "echo 0123456789; exit 1",
        );
        let read = |limit| {
            let command = Command::new(&config.scanner);
            read_scanner(
                &config,
                command,
                &wsl::Roots::default(),
                limit,
                read_bytes,
                || false,
                ScanMode::Normal,
            )
            .err()
        };
        assert_eq!(read(8), Some("The scanner's report is too large to read."));
        assert_eq!(read(64), Some("The scanner could not finish this report."));
    }

    #[cfg(windows)]
    #[test]
    fn isolated_scans_only_accept_complete_empty_reports() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        let empty = r#"{"groupBy":"client,session,model","entries":[]}"#;
        let malformed =
            r#"{"groupBy":"client,session,model","entries":[],"sessions":{},"error":"failed"}"#;
        for (json, status, valid) in [(empty, 0, true), (empty, 1, false), (malformed, 0, false)] {
            config.scanner = scanner(
                root.path(),
                &format!("@echo {json}\r\n@exit /b {status}"),
                "",
            );
            let mut command = Command::new(&config.scanner);
            command.args(["--client", "claude"]);
            let result = read_scanner(
                &config,
                command,
                &wsl::Roots::default(),
                REPORT_LIMIT,
                read_bytes,
                || false,
                ScanMode::Isolated,
            );
            assert_eq!(result.is_ok(), valid, "{json}, exit {status}");
        }
    }

    #[test]
    fn today_scan_and_retry_limits_preserve_explicit_thread_counts() {
        let threads = |processors, cold_start, chosen: Option<&str>| {
            let mut command = Command::new("scanner");
            limit_threads(&mut command, processors, cold_start, |name| {
                (chosen == Some(name)).then(|| "9".into())
            });
            let limit = |command: &Command| -> Option<u8> {
                command
                    .get_envs()
                    .find(|(name, _)| *name == RAYON_THREADS)
                    .and_then(|(_, value)| value?.to_str()?.parse().ok())
            };
            (limit(&command), limit(&retry_command(&command)))
        };
        assert_eq!(threads(5, false, None), (Some(4), Some(4)));
        assert_eq!(threads(64, false, None), (Some(4), Some(4)));
        assert_eq!(threads(4, false, None), (None, None));
        assert_eq!(threads(16, true, None), (Some(8), Some(4)));
        assert_eq!(threads(6, true, None), (Some(6), Some(4)));
        assert_eq!(threads(8, true, None), (Some(8), Some(4)));
        assert_eq!(threads(4, true, None), (None, None));
        for chosen in [RAYON_THREADS, "RAYON_RS_NUM_CPUS"] {
            assert_eq!(threads(16, false, Some(chosen)), (None, None));
            assert_eq!(threads(16, true, Some(chosen)), (None, None));
        }
    }

    #[test]
    fn a_complete_report_counts_even_if_the_scanner_ends_with_an_error() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.scanner = printing_scanner(root.path(), 3);
        let whole = json!({"groupBy": "client,model", "entries": []}).to_string();
        let windows = json!({"schemaVersion": 1, "windows": {}}).to_string();
        let error = json!({"error": "No prices", "entries": []}).to_string();
        for (report, complete) in [
            (whole.as_str(), true),
            (&windows, true),
            (&whole[..whole.len() - 1], false),
            (&(whole.clone() + "{"), false),
            (&error, false),
            (r#"{"refreshed": 2}"#, false),
            ("[]", false),
            ("", false),
        ] {
            std::fs::write(root.path().join("report.json"), report).unwrap();
            let none = wsl::Roots::default();
            let result = run_scanner(&config, Command::new(&config.scanner), &none, || false);
            let expected = complete
                .then(|| report.as_bytes().to_vec())
                .ok_or("The scanner could not finish this report.");
            assert_eq!(result, expected, "{report}");
        }
        // Stopping it is still a stop.
        std::fs::write(root.path().join("report.json"), &whole).unwrap();
        let none = wsl::Roots::default();
        assert!(run_scanner(&config, Command::new(&config.scanner), &none, || true).is_err());
    }

    #[test]
    fn a_bad_row_is_left_out_alone_and_named_until_a_report_is_whole() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        config.scanner = printing_scanner(root.path(), 0);
        let row = |client: &str, input: i64| {
            json!({"client": client, "sessionId": "one", "model": "example", "input": input,
                "output": 0, "cacheRead": 0, "cacheWrite": 0, "messageCount": 1})
        };
        let scan = |rows: &[Value], sessions: Value| {
            let report = json!({"groupBy": SESSION_GROUP, "entries": rows, "sessions": sessions});
            std::fs::write(root.path().join("report.json"), report.to_string()).unwrap();
            let stop = AtomicBool::new(false);
            let today =
                scan_today(&config, &Calendar::read().unwrap(), &stop, false, false).unwrap();
            assert_eq!(today.snapshot.total, 40);
            config.left_out.tools()
        };
        let bad = [
            row("codex", 40),
            row("codex", -5),
            row("generated", 5),
            json!("text"),
        ];
        let found = scan(&bad, json!([{"client": "claude"}]));
        assert_eq!(found, [None, Some(Tool::Codex), Some(Tool::Claude)].into());
        assert!(scan(&bad[..1], json!([])).is_empty());

        // The report of the sessions is read while the scanner still writes it.
        let ranges = [
            "all",
            "today",
            "yesterday",
            "week",
            "last7",
            "month",
            "last30",
        ];
        let windows: BTreeMap<_, _> = ranges
            .into_iter()
            .map(|range| {
                let rows = &bad[..if range == "all" { 2 } else { 1 }];
                (
                    range,
                    json!({"groupBy": SESSION_WORKSPACE_GROUP, "entries": rows}),
                )
            })
            .collect();
        let batch = json!({"schemaVersion": 1, "windows": windows}).to_string();
        let index = scan_sessions_of(root.path(), batch.as_bytes(), config.clone()).unwrap();
        let day = NaiveDate::from_ymd_opt(2027, 1, 6).unwrap();
        let total = index.period(SessionRange::AllDates, day).total.tokens;
        assert_eq!(total, 40);
        assert_eq!(config.left_out.tools(), [Some(Tool::Codex)].into());
    }

    #[test]
    fn a_partial_today_charges_no_changes_to_the_saved_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let day = Local::now().date_naive();
        let state = config.state_root();
        let key = "generated";
        let mut archive = Store::new(&state, key, "UTC");
        let scan = |rows| {
            let report =
                serde_json::from_value(json!({"groupBy": SESSION_GROUP, "entries": rows})).unwrap();
            read_today(report, day, false).unwrap()
        };
        let row = |input| {
            json!({"client":"codex", "sessionId":"one", "model":"gpt-test",
            "input":input, "output":0, "cacheRead":0, "cacheWrite":0})
        };
        let complete = scan(vec![row(100)]);
        assert!(!complete.save(&config, &mut archive, Some(key)).1);

        let incomplete = scan(vec![row(40), row(-10)]);
        assert!(incomplete.partial);
        assert_eq!(incomplete.snapshot.total, 40);
        let (archived, failed) = incomplete.save(&config, &mut archive, Some(key));
        assert!(archived.is_none() && !failed);
        let reopened = Store::new(&state, key, "UTC");
        assert_eq!(reopened.load_today(day, key).unwrap().total, 100);
    }

    #[test]
    fn a_report_with_an_error_or_without_a_tool_never_counts() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        let mut run = |report: &str, code: u8, today: &str| {
            config.scanner = printing_scanner(root.path(), code);
            std::fs::write(root.path().join("report.json"), report).unwrap();
            let mut command = Command::new(&config.scanner);
            command.args(["--since", today]);
            let none = wsl::Roots::default();
            run_scanner(&config, command, &none, || false).is_ok()
        };
        let report = |tools: &[&str]| {
            let row = |tool| {
                json!({"client": tool, "model": "sample", "input": 1, "output": 0, "cacheRead": 0,
                    "cacheWrite": 0})
            };
            let rows: Vec<_> = tools.iter().map(row).collect();
            json!({"groupBy": "client", "entries": rows})
        };
        let mut failed = report(&["codex"]);
        failed["error"] = json!("No access");
        assert!(!run(&failed.to_string(), 0, "2026-12-01"));
        // Nothing is known yet about which tools have usage.
        let (one, both) = (
            report(&["codex"]).to_string(),
            report(&["codex", "claude"]).to_string(),
        );
        assert!(run(&one, 3, "2026-12-01"));
        assert!(run(&both, 0, "2026-12-01"));
        assert!(!run(&one, 3, "2026-12-01"));
        assert!(run(&both, 3, "2026-12-01") && run(&one, 3, "2026-12-02"));
        // The scanner finished, so the usage is really gone.
        assert!(run(&one, 0, "2026-12-01") && run(&one, 3, "2026-12-01"));
        let windows = |tools| json!({"schemaVersion": 1, "windows": {"all": report(tools)}});
        assert!(run(
            &windows(&["codex", "claude"]).to_string(),
            0,
            "2026-12-03"
        ));
        assert!(!run(&windows(&["codex"]).to_string(), 3, "2026-12-03"));
        let graph = |tools: &[&str]| {
            let tokens = json!({"input": 1, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                "reasoning": 0});
            let row =
                |tool| json!({"client": tool, "modelId": "sample", "cost": 0.0, "tokens": tokens});
            let rows: Vec<_> = tools.iter().map(row).collect();
            json!({"contributions": [{"date": "2026-12-04", "clients": rows}]}).to_string()
        };
        assert!(run(&graph(&["codex", "claude"]), 0, "2026-12-04"));
        assert!(!run(&graph(&["claude"]), 3, "2026-12-04"));
    }

    #[test]
    fn steady_writes_delay_a_due_scan_only_for_a_bounded_time() {
        let start = Instant::now();
        let mut waiting = None;
        assert!(!overdue(Some(start + HISTORY_QUIET), &mut waiting, start));
        assert!(waiting.is_none());
        assert!(!overdue(Some(start), &mut waiting, start));
        // Cancelled attempts move the deadline without restarting the wait.
        let later = start + BACKGROUND_WAIT;
        assert!(!overdue(Some(later + HISTORY_QUIET), &mut waiting, later));
        assert!(overdue(Some(later), &mut waiting, later));

        assert_eq!(spaced(None, later), later);
        assert_eq!(spaced(Some(start), later), start + MODEL_SPACING);
        let quiet = start + MODEL_SPACING * 2;
        assert_eq!(spaced(Some(start), quiet), quiet);
    }

    #[test]
    fn steady_writes_delay_an_open_view_only_for_a_bounded_time() {
        let start = Instant::now();
        let mut detail = DetailDemand::default();
        detail.select(Some(DetailView::Sessions), 1, start);
        for step in 0..60 {
            let now = start + DEBOUNCE * step;
            detail.changed(now + DEBOUNCE + HISTORY_QUIET, now);
            if detail.due.is_some_and(|due| now >= due) {
                break;
            }
        }
        assert_eq!(detail.due, Some(start + BACKGROUND_WAIT));
        assert!(!detail.overdue(start + BACKGROUND_WAIT - DEBOUNCE));
        assert!(detail.overdue(start + BACKGROUND_WAIT));

        // The recap keeps the figures it began with.
        detail.select(Some(DetailView::Recap), 2, start);
        detail.due = None;
        detail.changed(start, start);
        detail.wake_if_idle(start);
        assert!(detail.due.is_none());

        // A closed view stays idle.
        detail.select(None, 2, start);
        detail.changed(start, start);
        assert!(detail.due.is_none());
    }

    #[test]
    fn a_scan_that_keeps_failing_is_repeated_less_and_less() {
        let first = Duration::from_secs(30);
        let waits = [1, 2, 3, 7, 8, u32::MAX].map(|count| retry_after(first, count));
        assert_eq!(
            waits.map(|wait| wait.as_secs()),
            [30, 60, 120, 1920, 1920, 1920]
        );
    }

    /// Runs `test` in a process of its own, with a scanner that answers each kind of report with
    /// the file of that name and fails without one.
    fn isolated(name: &str, test: impl FnOnce(&std::path::Path, Config)) {
        crate::platform::testing::isolated(&format!("usage::tests::{name}"), |root| {
            let command_file = [
                "@echo off",
                "set kind=none",
                r#"if "%~6"=="client,session,model" set kind=history"#,
                r#"if "%~6"=="client,session,model" if "%~8"=="--since" set kind=today"#,
                r#"if "%~6"=="client,model" set kind=models"#,
                r#"if "%~6"=="client,workspace,session,model" set kind=detail"#,
                r#"if not exist "%~dp0%kind%.json" exit /b 1"#,
                r#"type "%~dp0%kind%.json""#,
            ];
            let script = r#"kind=none
case "$6" in
client,session,model) kind=history; [ "$8" = --since ] && kind=today;;
client,model) kind=models;;
client,workspace,session,model) kind=detail;;
esac
exec cat "${0%/*}/$kind.json""#;
            let mut config = Config::fixture(root);
            config.scanner = scanner(root, &command_file.join("\r\n"), script);
            // Kept usage asks for the models by session, which these files don't have.
            config.preserve_deleted = false;
            test(root, config);
        });
    }

    /// The times of the next `count` updates of each kind that `kind` names.
    fn arrivals<const N: usize>(
        collector: &Collector,
        count: usize,
        kind: impl Fn(&Update) -> Option<usize>,
    ) -> [Vec<Instant>; N] {
        let end = Instant::now() + Duration::from_secs(60);
        let mut seen = std::array::from_fn(|_| Vec::new());
        while seen.iter().any(|times: &Vec<_>| times.len() < count) {
            let update = collector
                .updates
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .expect("the worker sends another update");
            if let Some(kind) = kind(&update) {
                seen[kind].push(Instant::now());
            }
        }
        seen
    }

    #[test]
    fn a_conversation_is_read_while_the_worker_is_busy() {
        use std::fs;

        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let id = "12345678-abcd-4abc-8234-000000000001";
        let logs = config.scanner_home.join(".claude/projects/shop");
        fs::create_dir_all(&logs).unwrap();
        let reply = serde_json::json!({"type":"assistant","message":{"id":"one","usage":{"input_tokens":7}}});
        fs::write(logs.join(format!("{id}.jsonl")), format!("{reply}\n")).unwrap();
        let key = (Tool::Claude, id.to_owned());
        let mut found = TitleCache::default().scan_home(
            &config,
            [key.clone()].into_iter(),
            &Default::default(),
            || false,
        );
        let transcript = found.sources.remove(&key).unwrap().transcript;
        assert!(transcript.is_some());

        let collector = Collector::start(config, false, || ());
        // A worker that ended takes no requests at all.
        collector.requests.send(Request::Stop).unwrap();
        let worker = &collector.worker.as_ref().unwrap().thread;
        let end = Instant::now() + Duration::from_secs(60);
        while !worker.is_finished() {
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(10));
        }
        let wanted = collector.watch_turns(transcript);
        let read = || {
            collector
                .updates
                .recv_timeout(Duration::from_secs(60))
                .unwrap()
        };
        loop {
            if let Update::Turns { revision, result } = read() {
                assert_eq!((revision, result.unwrap().total), (wanted, 7));
                break;
            }
        }
    }

    fn write_report(root: &std::path::Path, kind: &str, group: &str) {
        let report = serde_json::json!({"groupBy": group, "entries": []});
        std::fs::write(root.join(format!("{kind}.json")), report.to_string()).unwrap();
    }

    #[test]
    fn each_failing_scan_waits_longer_until_it_succeeds() {
        isolated(
            "each_failing_scan_waits_longer_until_it_succeeds",
            |root, config| {
                let collector = Collector::start(config, false, || ());
                let grows = |times: &[Instant], first: Duration| {
                    for (index, pair) in times.windows(2).enumerate() {
                        assert!(pair[1] - pair[0] >= retry_after(first, index as u32 + 1) * 3 / 4);
                    }
                };
                let failed = |update: &Update| match update {
                    Update::Error(..) => Some(0),
                    Update::HistoryError(_) => Some(1),
                    Update::Lifetime(_, Err(_)) => Some(2),
                    Update::RecentModels(_, Err(_)) => Some(3),
                    _ => None,
                };
                let [today] = arrivals(&collector, 4, |update| failed(update).filter(|k| *k == 0));
                grows(&today, RETRY);

                write_report(root, "today", SESSION_GROUP);
                let reports = |update: &Update| failed(update)?.checked_sub(1);
                for times in arrivals::<3>(&collector, 3, reports) {
                    grows(&times, HISTORY_RETRY);
                }

                // Reports without a pricing graph succeed, but never match Today. Only the quick
                // retries, which earlier failures must not use up, bring three of them.
                write_report(root, "models", "client,model");
                arrivals::<1>(&collector, 3, |update| {
                    matches!(update, Update::Lifetime(_, Ok(_))).then_some(0)
                });

                // A busy computer can delay any scan, so one short wait after a success is enough.
                // Without the reset every try waits longer than the one before, and misses that
                // count as failures make each wait at least twice as long.
                let asked = || {
                    collector.reprice();
                    collector.refresh();
                };
                for (kind, name, group, limit) in [
                    (0, "today", SESSION_GROUP, RETRY * 6),
                    (2, "models", "client,model", HISTORY_RETRY * 4),
                ] {
                    let short = (0..10).any(|_| {
                        write_report(root, name, group);
                        asked();
                        arrivals::<1>(&collector, 1, |update| match update {
                            Update::Data { .. } => (kind == 0).then_some(0),
                            Update::Lifetime(_, Ok(_)) => (kind == 2).then_some(0),
                            _ => None,
                        });
                        std::fs::remove_file(root.join(format!("{name}.json"))).unwrap();
                        asked();
                        // The request itself can bring the second failure early.
                        let [times] = arrivals(&collector, 3, |update| {
                            (failed(update) == Some(kind)).then_some(0)
                        });
                        times[2] - times[1] < limit
                    });
                    assert!(short, "{name}");
                }
            },
        );
    }

    #[test]
    fn activity_during_a_scan_waits_for_the_next_smart_check() {
        let mut activity = SmartActivity::default();
        let event = Arc::clone(&activity.noted);
        assert!(!activity.check(false));
        event.store(true, Ordering::Relaxed);
        assert!(activity.check(false));
        // More usage is written while the scan reads the files.
        event.store(true, Ordering::Relaxed);
        assert!(activity.scanned());
        assert!(activity.check(false));
        assert!(activity.scanned());
        assert!(!activity.check(false));

        // A scan that failed keeps its activity, and lost watches count as activity.
        event.store(true, Ordering::Relaxed);
        assert!(activity.check(false) && activity.check(false));
        assert!(activity.scanned());
        assert!(activity.check(true));
    }

    #[test]
    fn an_open_view_is_updated_while_usage_is_written_all_the_time() {
        isolated(
            "an_open_view_is_updated_while_usage_is_written_all_the_time",
            |root, config| {
                write_report(root, "today", SESSION_GROUP);
                write_report(root, "detail", SESSION_WORKSPACE_GROUP);
                let logs = config.codex_home.join("sessions");
                std::fs::create_dir_all(&logs).unwrap();
                let collector = Collector::start(config, false, || ());
                let view = DetailView::Projects(ProjectRange::AllTime);
                collector.watch_detail(DetailSurface::Main, Some(view));
                let writing = AtomicBool::new(true);
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let mut line = 0_u32;
                        while writing.load(Ordering::Relaxed) {
                            line += 1;
                            let _ = std::fs::write(logs.join("rollout.jsonl"), line.to_string());
                            thread::sleep(Duration::from_millis(5));
                        }
                    });
                    // The first one answers the opened view, the others wait for their turn.
                    let updated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        arrivals::<1>(&collector, 3, |update| {
                            matches!(update, Update::Detail { result: Ok(_), .. }).then_some(0)
                        })
                    }));
                    writing.store(false, Ordering::Relaxed);
                    assert!(updated.is_ok());
                });
            },
        );
    }

    #[test]
    fn a_session_shows_up_while_usage_is_written_all_the_time() {
        isolated(
            "a_session_shows_up_while_usage_is_written_all_the_time",
            |root, config| {
                write_report(root, "today", SESSION_GROUP);
                let now = Utc::now();
                let day = now.with_timezone(&Local).format("%Y/%m/%d").to_string();
                let logs = config.codex_home.join("sessions").join(day);
                std::fs::create_dir_all(&logs).unwrap();
                let collector = Collector::start(config, false, || ());
                collector.watch_home_sessions(5, false);
                let writing = AtomicBool::new(true);
                let shown = |id: &str| {
                    let end = Instant::now() + Duration::from_secs(60);
                    loop {
                        let wait = end.saturating_duration_since(Instant::now());
                        let update = collector.updates.recv_timeout(wait).expect("the session");
                        if let Update::HomeSessions(_, rows) = update
                            && rows.claude.keys().any(|key| key.contains(id))
                        {
                            return;
                        }
                    }
                };
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let mut line = 0_u32;
                        while writing.load(Ordering::Relaxed) {
                            line += 1;
                            let _ = std::fs::write(logs.join("other.jsonl"), line.to_string());
                            thread::sleep(Duration::from_millis(5));
                        }
                    });
                    let updated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        for number in 1..=3 {
                            let id = format!("00000000-0000-4000-8000-00000000000{number}");
                            let line = |kind: &str, payload| {
                                serde_json::json!({"timestamp": now, "type": kind, "payload": payload})
                                    .to_string()
                            };
                            let text = [
                                line("turn_context", serde_json::json!({"model": "gpt-5.4"})),
                                line("event_msg", serde_json::json!({"type": "task_started"})),
                            ];
                            let name = format!("rollout-2026-12-14T00-00-00-{id}.jsonl");
                            std::fs::write(logs.join(name), text.join("\n") + "\n").unwrap();
                            shown(&id);
                        }
                    }));
                    writing.store(false, Ordering::Relaxed);
                    assert!(updated.is_ok());
                });
            },
        );
    }

    #[test]
    fn the_sessions_are_looked_at_soon_and_not_too_often() {
        let start = Instant::now();
        let after = |part: Duration| start + part;
        let mut pace = HomePace::default();
        assert!(!pace.is_due(0, start));
        // A change waits a moment for the rest of the line, and more of them don't put it off.
        assert_eq!(pace.note(1, start), Some(after(HOME_SOON)));
        assert_eq!(pace.note(2, after(HOME_SOON / 2)), Some(after(HOME_SOON)));
        assert!(pace.is_due(3, after(HOME_SOON)));
        pace.looked(after(HOME_SOON));
        assert!(!pace.is_due(3, after(HOME_SPACING * 9)));
        let mut pace = HomePace::default();
        pace.looked(start);
        assert_eq!(pace.note(1, start), Some(after(HOME_SPACING)));
    }

    #[test]
    fn both_model_windows_can_be_scheduled_together() {
        let now = Instant::now();
        let soon = now + Duration::from_secs(1);
        let watch = ModelWatch::Lifetime.with_recent(true);

        let mut recent = Some(now);
        let mut lifetime = None;
        schedule_model_readouts(watch as u8, soon, &mut recent, &mut lifetime);
        assert_eq!(recent, Some(now));
        assert_eq!(lifetime, Some(soon));
    }

    #[test]
    fn overview_counts_ignore_reasonix_requests_and_tolerate_missing_fields() {
        let tokens = |input| {
            serde_json::json!({
                "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0
            })
        };
        let fixture = serde_json::json!({"contributions": [
            {"date": "2027-01-02", "activeTimeMs": 480_004, "clients": [
                {"client": "codex", "modelId": "gpt-5.4", "messages": 2, "cost": 0, "tokens": tokens(140)},
                {"client": "claude", "modelId": "claude-sonnet-4-6", "messages": 1, "cost": 0, "tokens": tokens(210)},
                {"client": "reasonix", "modelId": "fixture", "messages": 90, "cost": 0, "tokens": tokens(1)}
            ]},
            {"date": "2027-01-03", "clients": [
                {"client": "codex", "modelId": "gpt-5.4", "messages": "unknown", "cost": 0, "tokens": tokens(60)}
            ]}
        ]});
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let next = day.succ_opt().unwrap();
        let graph = serde_json::from_value(fixture.clone()).unwrap();
        let days = overview_days(Some(&graph), day, next);
        assert_eq!(
            days[&day].counts,
            OverviewCounts {
                messages: Some(3),
                active_ms: Some(480_004)
            }
        );
        assert_eq!(days[&day].tokens[Tool::Reasonix.index()], 1);
        assert_eq!(days[&next].counts, OverviewCounts::default());

        let mut verified = fixture.clone();
        verified["timeMetrics"] = serde_json::json!({"totalActiveTimeMs": 480_004});
        let graph = serde_json::from_value(verified.clone()).unwrap();
        let days = overview_days(Some(&graph), day, next);
        assert_eq!(
            days[&next].counts,
            OverviewCounts {
                messages: None,
                active_ms: Some(0)
            }
        );

        let mut mismatched = verified.clone();
        mismatched["timeMetrics"]["totalActiveTimeMs"] = serde_json::json!(480_005);
        let graph = serde_json::from_value(mismatched).unwrap();
        assert_eq!(
            overview_days(Some(&graph), day, next)[&next].counts,
            OverviewCounts::default()
        );
        verified["contributions"][1]["activeTimeMs"] = serde_json::Value::Null;
        let graph = serde_json::from_value(verified).unwrap();
        assert_eq!(
            overview_days(Some(&graph), day, next)[&next].counts,
            OverviewCounts::default()
        );

        let mut duplicate = fixture;
        let rows = duplicate["contributions"].as_array_mut().unwrap();
        rows.push(rows[0].clone());
        let graph = serde_json::from_value(duplicate).unwrap();
        let days = overview_days(Some(&graph), day, next);
        assert!(!days.contains_key(&day));
        assert!(days.contains_key(&next));
        assert!(overview_days(None, day, next).is_empty());
    }

    use serde_json::{Value, json};

    fn sample_cost(cost: f64, provenance: Value) -> (Value, Value) {
        let tokens = json!({"input": 6,"output":3,"cacheRead":1,"cacheWrite":0,"reasoning":1});
        let mut entry = tokens.clone();
        entry["client"] = json!("codex");
        entry["model"] = json!("sample");
        entry["cost"] = json!(cost);
        let report = json!({"groupBy":"client,model", "entries":[entry]});
        let graph = json!({"contributions":[{"date":"2026-12-11","clients":[{"client":"codex","modelId":"sample",
            "cost":cost,"costProvenance":provenance,"tokens":tokens}]}]});
        (report, graph)
    }

    fn lifetime(report: &Value, graph: &Value) -> Result<ModelReport, &'static str> {
        parse_lifetime(
            &serde_json::to_vec(report).unwrap(),
            Some(&serde_json::to_vec(graph).unwrap()),
            NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
        )
        .map(|report| report.models)
    }

    #[test]
    fn lifetime_activity_requires_matching_graph_coverage() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let mut claude_entry = report["entries"][0].clone();
        claude_entry["client"] = json!("claude");
        report["entries"].as_array_mut().unwrap().push(claude_entry);
        let today = &mut graph["contributions"][0];
        today["activeTimeMs"] = json!(480_000);
        today["clients"][0]["messages"] = json!(2);

        let mut prior = today.clone();
        prior["date"] = json!("2024-01-01");
        prior["activeTimeMs"] = json!(60_000);
        prior["clients"][0]["client"] = json!("claude");
        prior["clients"][0]["messages"] = json!(1);
        graph["contributions"].as_array_mut().unwrap().push(prior);
        graph["timeMetrics"] = json!({"totalActiveTimeMs": 540_000});

        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let bytes = serde_json::to_vec(&report).unwrap();
        let parse = |graph: &Value| {
            parse_lifetime(&bytes, Some(&serde_json::to_vec(graph).unwrap()), day).unwrap()
        };
        let result = parse(&graph).overview.unwrap();
        {
            assert!(result.archive.is_some());
            let mut partial = report.clone();
            partial["retainedPartial"] = true.into();
            let partial = parse_lifetime(
                &serde_json::to_vec(&partial).unwrap(),
                Some(&serde_json::to_vec(&graph).unwrap()),
                day,
            )
            .unwrap();
            assert!(partial.overview.unwrap().archive.is_none());
        }
        assert_eq!(result.today, core_counts(11, 0));
        assert_eq!(
            result.counts,
            OverviewCounts {
                messages: Some(3),
                active_ms: Some(540_000)
            }
        );

        graph["contributions"][1]["clients"][0]["messages"] = Value::Null;
        graph["timeMetrics"] = Value::Null;
        let counts = parse(&graph).overview.unwrap().counts;
        assert_eq!(
            counts,
            OverviewCounts {
                messages: None,
                active_ms: Some(540_000)
            }
        );

        graph["contributions"][1]["clients"][0]["client"] = json!("codex");
        assert!(parse(&graph).overview.is_none());
        graph["contributions"][1]["clients"][0]["client"] = json!("claude");
        graph["contributions"][1]["date"] = json!(day);
        assert!(parse(&graph).overview.is_none());
        graph["contributions"][1]["date"] = json!(day.succ_opt().unwrap());
        assert!(parse(&graph).overview.is_none());
    }

    #[test]
    fn lifetime_history_keeps_old_peaks_but_ranks_models_in_the_rolling_window() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let entries = [
            (today, "gpt-5.4", 140, 0.001, 120_000, 2),
            (today.pred_opt().unwrap(), "gpt-5.5", 210, 0.002, 180_000, 3),
            (
                NaiveDate::from_ymd_opt(2024, 12, 1).unwrap(),
                "o3",
                600,
                0.004,
                240_000,
                4,
            ),
        ];
        let mut reports = Vec::new();
        let mut daily = Vec::new();
        for (date, model, input, cost, active_ms, messages) in entries {
            let tokens = json!({"input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0, "reasoning": 0});
            let mut report = tokens.clone();
            report["client"] = json!("codex");
            report["model"] = json!(model);
            report["cost"] = json!(cost);
            reports.push(report);
            daily.push(json!({
                "date": date, "activeTimeMs": active_ms,
                "clients": [{"client": "codex", "modelId": model, "cost": cost,
                    "costProvenance": {"kind": "estimated"}, "messages": messages, "tokens": tokens}]
            }));
        }
        let model_bytes = |rows| {
            serde_json::to_vec(&json!({"groupBy": "client,model", "entries": rows})).unwrap()
        };
        let graph_bytes = |rows| serde_json::to_vec(&json!({"contributions": rows})).unwrap();
        let report = model_bytes(&reports[..]);
        let graph = graph_bytes(&daily[..]);
        let available = parse_lifetime(&report, Some(&graph), today).unwrap();
        let overview = available.overview.unwrap();
        assert_eq!(available.models.tool_totals()[Tool::Codex.index()], 950);
        let (usd, unpriced) = available.models.pricing_totals();
        assert!((usd - 0.007).abs() < 1e-10);
        assert_eq!(unpriced, 0);
        assert_eq!(overview.active_dates.len(), 3);
        assert_eq!(overview.activity_prices.len(), 2);
        let today_price = &overview.activity_prices[&today];
        assert_eq!(today_price.tokens[Tool::Codex.index()], 140);
        assert_eq!(today_price.usd, 0.001);
        let year = overview.year.unwrap().days;
        assert_eq!(year.len(), 2);
        assert_eq!(year[&today][&Tool::Codex].cost_usd, 0.001);
        let days = overview.days.unwrap();
        assert_eq!(days.len(), 2);
        let models = days[&today].iter();
        let models = models.map(|((tool, _), row)| (*tool, row.cost_usd));
        assert_eq!(models.collect::<Vec<_>>(), [(Tool::Codex, 0.001)]);
        assert_eq!(overview.current_streak, 2);
        assert_eq!(overview.peak_tokens, 600);
        assert_eq!(overview.favorite_model.as_deref(), Some("gpt-5.5"));
        assert_eq!(
            overview.counts,
            OverviewCounts {
                messages: Some(9),
                active_ms: Some(540_000)
            }
        );
        let tomorrow = parse_lifetime(&report, Some(&graph), today.succ_opt().unwrap())
            .unwrap()
            .overview
            .unwrap();
        assert_eq!(tomorrow.current_streak, 0);
        let older = parse_lifetime(
            &model_bytes(&reports[2..]),
            Some(&graph_bytes(&daily[2..])),
            today,
        )
        .unwrap()
        .overview
        .unwrap();
        assert_eq!(older.active_dates.len(), 1);
        assert_eq!(older.peak_tokens, 600);
        assert_eq!(older.favorite_model, None);

        let mut unmatched: Value = serde_json::from_slice(&report).unwrap();
        unmatched["entries"][0]["model"] = json!("other-model");
        let unmatched = parse_lifetime(
            &serde_json::to_vec(&unmatched).unwrap(),
            Some(&graph),
            today,
        )
        .unwrap()
        .overview
        .unwrap();
        assert_eq!(unmatched.active_dates.len(), 3);
        assert!(unmatched.activity_prices.is_empty());
        assert!(unmatched.year.is_none() && unmatched.days.is_none());
    }

    #[test]
    fn daily_price_windows_require_exact_keys_and_use_each_dates_provenance() {
        let first = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let second = first.succ_opt().unwrap();
        let dates = [first, second];
        let (known_report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let (mixed_report, mut second_day) = sample_cost(0.75, json!({"kind":"mixed"}));
        second_day["contributions"][0]["date"] = json!(second);
        graph["contributions"]
            .as_array_mut()
            .unwrap()
            .push(second_day["contributions"][0].clone());
        let graph: Graph = serde_json::from_value(graph).unwrap();
        let bytes = serde_json::to_vec(&json!({
            "schemaVersion": 1, "windows": {"d0": known_report, "d1": mixed_report}
        }))
        .unwrap();
        let pricing = parse_daily_model_prices(&bytes, &graph, &dates, || false).unwrap();
        assert_eq!(pricing[&first].pricing_totals(), (0.25, 0));
        assert_eq!(pricing[&second].pricing_totals(), (0.75, 0));
        assert!(parse_daily_model_prices(&bytes, &graph, &dates, || true).is_err());

        let mut wrong: Value = serde_json::from_slice(&bytes).unwrap();
        wrong["windows"].as_object_mut().unwrap().remove("d1");
        wrong["windows"]["wrong-date"] = json!({"groupBy":"client,model","entries":[]});
        assert!(
            parse_daily_model_prices(&serde_json::to_vec(&wrong).unwrap(), &graph, &dates, || {
                false
            })
            .is_err()
        );
        wrong["schemaVersion"] = json!(2);
        assert!(
            parse_daily_model_prices(&serde_json::to_vec(&wrong).unwrap(), &graph, &dates, || {
                false
            })
            .is_err()
        );
    }

    #[test]
    fn kilo_aliases_share_models_without_merging_pricing_evidence() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"providerReported"}));
        report["entries"][0]["client"] = json!("kilo");
        graph["contributions"][0]["clients"][0]["client"] = json!("kilo");
        let mut addon = report["entries"][0].clone();
        addon["client"] = json!("kilocode");
        addon["cost"] = json!(0.5);
        report["entries"].as_array_mut().unwrap().push(addon);
        let mut addon = graph["contributions"][0]["clients"][0].clone();
        addon["client"] = json!("kilocode");
        addon["cost"] = json!(0.5);
        graph["contributions"][0]["clients"]
            .as_array_mut()
            .unwrap()
            .push(addon);
        let result = lifetime(&report, &graph).unwrap();
        let model = result.models[&Tool::Kilo]["sample"];
        assert_eq!(
            (model.tokens.total(), model.cost_usd, model.unpriced_tokens),
            (20, 0.75, 0)
        );
    }

    #[test]
    fn a_longer_batch_also_answers_for_some_of_its_days() {
        let days: Vec<_> = (1..=4)
            .map(|day| NaiveDate::from_ymd_opt(2026, 12, day).unwrap())
            .collect();
        let batch = || WindowBatch {
            schema_version: 1,
            error: None,
            windows: (0..days.len()).map(|at| (format!("d{at}"), at)).collect(),
        };
        let mut some = batch();
        keep_days(&mut some, &days, &days[2..]);
        let windows: Vec<_> = some.windows.into_iter().collect();
        assert_eq!(windows, [("d0".to_owned(), 2), ("d1".to_owned(), 3)]);
        // A day that the report doesn't have leaves a gap, which ends the read.
        let mut none = batch();
        keep_days(&mut none, &days[..1], &days[2..]);
        assert!(none.windows.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_without_a_new_file_is_no_usage() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("rollout.jsonl");
        std::fs::write(&file, "").unwrap();
        let left = |kind| {
            let mut event = notify::Event::new(kind)
                .add_path(folder.path().to_owned())
                .add_path(file.clone());
            drop_folder_changes(&mut event);
            event.paths
        };
        let written = left(EventKind::Modify(ModifyKind::Any));
        assert_eq!(written, std::slice::from_ref(&file));
        // A new or a renamed folder can hold files that nothing else reports.
        let new = left(EventKind::Create(CreateKind::Any));
        assert_eq!(new, [folder.path().to_owned(), file.clone()]);
        let renamed = left(EventKind::Modify(ModifyKind::Name(
            notify::event::RenameMode::To,
        )));
        assert_eq!(renamed.len(), 2);
    }

    #[test]
    fn a_daily_batch_is_reused_only_in_the_same_scan_scope() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let report = |read_at| DailyReport {
            revision: (4, 3, None),
            read_at,
            dates: vec![day],
            zone: "America/Chicago".to_owned(),
            clients: "codex,claude".to_owned(),
            raw: vec![1],
        };
        let now = Instant::now();
        let mut reports = DailyReports(Some(report(now)));
        assert_eq!(
            reports.take((4, 3, None), &[day], "America/Chicago", "codex,claude"),
            Some((vec![day], vec![1]))
        );
        assert!(
            reports
                .take((4, 3, None), &[day], "America/Chicago", "codex,claude")
                .is_none()
        );
        for (revision, dates, zone, clients) in [
            ((5, 3, None), vec![day], "America/Chicago", "codex,claude"),
            ((4, 4, None), vec![day], "America/Chicago", "codex,claude"),
            (
                (4, 3, None),
                vec![day.succ_opt().unwrap()],
                "America/Chicago",
                "codex,claude",
            ),
            ((4, 3, None), vec![day], "UTC", "codex,claude"),
            ((4, 3, None), vec![day], "America/Chicago", "codex"),
        ] {
            let mut reports = DailyReports(Some(report(now)));
            assert!(reports.take(revision, &dates, zone, clients).is_none());
        }
        let mut reports = DailyReports(Some(report(now - Duration::from_secs(16))));
        assert!(
            reports
                .take((4, 3, None), &[day], "America/Chicago", "codex,claude")
                .is_none()
        );
    }

    #[test]
    fn a_shared_model_scan_keeps_today_and_all_time_attribution_separate() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let (today, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let (mut earlier, mut earlier_graph) =
            sample_cost(0.75, json!({"kind":"providerReported"}));
        earlier["entries"][0]["model"] = json!("older-model");
        earlier_graph["contributions"][0]["date"] = json!("2025-12-31");
        earlier_graph["contributions"][0]["clients"][0]["modelId"] = json!("older-model");
        graph["contributions"]
            .as_array_mut()
            .unwrap()
            .insert(0, earlier_graph["contributions"][0].clone());

        let mut all = today.clone();
        all["entries"]
            .as_array_mut()
            .unwrap()
            .push(earlier["entries"][0].clone());
        let mut combined = json!({"schemaVersion":1,"windows":{
            "today": today,
            "month": today,
            "all": all,
        }});
        let graph_bytes = serde_json::to_vec(&graph).unwrap();
        let bytes = serde_json::to_vec(&combined).unwrap();
        let (recent, lifetime) = parse_model_pair(&bytes, &graph_bytes, day).unwrap();
        assert_eq!(recent.today.pricing_totals(), (0.25, 0));
        assert_eq!(recent.month.pricing_totals(), (0.25, 0));
        assert_eq!(lifetime.models.pricing_totals(), (1.0, 0));
        assert_eq!(
            lifetime.today.unwrap().tool_totals(),
            recent.today.tool_totals()
        );

        graph["contributions"][1]["clients"][0]["tokens"]["input"] = json!(999);
        assert!(parse_model_pair(&bytes, &serde_json::to_vec(&graph).unwrap(), day).is_none());
        combined["windows"].as_object_mut().unwrap().remove("all");
        assert!(
            parse_model_pair(&serde_json::to_vec(&combined).unwrap(), &graph_bytes, day).is_none()
        );
    }

    #[test]
    fn optional_model_windows_use_their_own_dates_and_preserve_the_base_reports() {
        let day: NaiveDate = "2027-01-04".parse().unwrap(); // Monday
        let (today, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let (yesterday, mut prior) = sample_cost(0.75, json!({"kind":"providerReported"}));
        graph["contributions"][0]["date"] = json!(day);
        prior["contributions"][0]["date"] = json!(day.pred_opt().unwrap());
        graph["contributions"]
            .as_array_mut()
            .unwrap()
            .push(prior["contributions"][0].clone());
        let mut month = today.clone();
        for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
            month["entries"][0][field] = json!(2 * today["entries"][0][field].as_u64().unwrap());
        }
        month["entries"][0]["cost"] = json!(1.0);
        let batch = json!({"schemaVersion":1, "windows": {
            "today": today, "month": month, "yesterday": yesterday,
            "week": today, "last7": month, "last30": {"entries": "unreadable"}
        }});
        let windows = decode_recent_model_windows(&serde_json::to_vec(&batch).unwrap()).unwrap();
        let graph = serde_json::to_vec(&graph).unwrap();
        let reports = parse_recent_models(windows, Some(&graph), day).unwrap();
        assert_eq!(reports.today.pricing_totals(), (0.25, 0));
        assert_eq!(reports.month.pricing_totals(), (1.0, 0));
        for (range, expected) in [
            (SessionRange::Yesterday, 0.75),
            (SessionRange::ThisWeek, 0.25),
            (SessionRange::Last7Days, 1.0),
        ] {
            assert_eq!(
                reports.range(range).unwrap().pricing_totals(),
                (expected, 0)
            );
        }
        assert!(reports.range(SessionRange::Last30Days).is_none());

        let mut mismatched = batch.clone();
        mismatched["windows"]["yesterday"]["entries"][0]["model"] = json!("other-model");
        let windows =
            decode_recent_model_windows(&serde_json::to_vec(&mismatched).unwrap()).unwrap();
        let reports = parse_recent_models(windows, Some(&graph), day).unwrap();
        assert!(reports.range(SessionRange::Yesterday).is_none());
        assert!(reports.range(SessionRange::ThisWeek).is_some());
        assert_eq!(reports.today.pricing_totals(), (0.25, 0));

        let mut unpaired_charge = batch;
        let mut row = unpaired_charge["windows"]["yesterday"]["entries"][0].clone();
        row["model"] = json!("charge-only");
        for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
            row[field] = json!(0);
        }
        unpaired_charge["windows"]["yesterday"]["entries"]
            .as_array_mut()
            .unwrap()
            .push(row);
        let windows =
            decode_recent_model_windows(&serde_json::to_vec(&unpaired_charge).unwrap()).unwrap();
        let reports = parse_recent_models(windows, Some(&graph), day).unwrap();
        assert!(reports.range(SessionRange::Yesterday).is_none());

        let mut graph: Value = serde_json::from_slice(&graph).unwrap();
        let mut graph_charge = graph["contributions"][1]["clients"][0].clone();
        graph_charge["modelId"] = json!("charge-only");
        for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
            graph_charge["tokens"][field] = json!(0);
        }
        graph["contributions"][1]["clients"]
            .as_array_mut()
            .unwrap()
            .push(graph_charge);
        unpaired_charge["windows"]["yesterday"]["entries"][1]["cost"] = json!(0);
        let windows =
            decode_recent_model_windows(&serde_json::to_vec(&unpaired_charge).unwrap()).unwrap();
        let reports =
            parse_recent_models(windows, Some(&serde_json::to_vec(&graph).unwrap()), day).unwrap();
        assert!(reports.range(SessionRange::Yesterday).is_none());
    }

    #[test]
    fn recent_model_windows_use_local_calendar_dates_and_distinct_coverage() {
        for (day, first, previous, next, previous_covered) in [
            ("2024-02-29", "2024-02-01", "2024-01-31", "2024-03-01", true),
            ("2026-01-03", "2026-01-01", "2025-12-31", "2026-01-04", true),
            (
                "2026-01-31",
                "2026-01-01",
                "2025-12-31",
                "2026-02-01",
                false,
            ),
        ] {
            let day: NaiveDate = day.parse().unwrap();
            assert_eq!(month_start(day).to_string(), first);
            let (today, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
            let mut month = today.clone();
            for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
                month["entries"][0][field] =
                    json!(2 * today["entries"][0][field].as_u64().unwrap());
            }
            let row = graph["contributions"][0].clone();
            let dates = graph["contributions"].as_array_mut().unwrap();
            dates.clear();
            for date in [previous, first, &day.to_string(), next] {
                let mut row = row.clone();
                row["date"] = json!(date);
                if date == first {
                    row["clients"][0]["costProvenance"]["kind"] = json!("unknown");
                    row["clients"][0]["cost"] = json!(0.0);
                }
                dates.push(row);
            }
            let windows = json!({"schemaVersion":1,"windows":{"today":today,"month":month}});
            let windows = serde_json::to_vec(&windows).unwrap();
            let graph = serde_json::to_vec(&graph).unwrap();
            let reports = parse_recent_models(
                decode_recent_model_windows(&windows).unwrap(),
                Some(&graph),
                day,
            )
            .unwrap();
            assert_eq!(
                reports.overview.contains_key(&previous.parse().unwrap()),
                previous_covered
            );
            assert!(reports.overview.contains_key(&first.parse().unwrap()));
            assert!(!reports.overview.contains_key(&next.parse().unwrap()));
            assert!(
                reports
                    .today
                    .matches_totals(day, crate::usage::core_counts(11, 0))
            );
            assert!(
                reports
                    .month
                    .matches_totals(day, crate::usage::core_counts(22, 0))
            );
            assert!(
                !reports
                    .month
                    .matches_totals(day, crate::usage::core_counts(11, 11))
            );
            assert!(
                !reports
                    .today
                    .matches_totals(day.pred_opt().unwrap(), crate::usage::core_counts(11, 0))
            );
            let today = reports.today.models[&Tool::Codex]["sample"];
            let month = reports.month.models[&Tool::Codex]["sample"];
            assert_eq!(today.unpriced_tokens, 0);
            assert_eq!(today.cost_usd, 0.25);
            assert_eq!(month.cost_usd, 0.25);
            assert_eq!(month.unpriced_tokens, 11);
            let offline =
                parse_recent_models(decode_recent_model_windows(&windows).unwrap(), None, day)
                    .unwrap();
            assert_eq!(
                offline.month.models[&Tool::Codex]["sample"].unpriced_tokens,
                22
            );
        }
        let first: NaiveDate = "2024-03-01".parse().unwrap();
        assert_eq!(month_start(first), first);
    }

    #[test]
    fn lifetime_distinguishes_free_cost_from_missing_or_mixed_provenance() {
        for (provenance, unpriced) in [
            (json!({"kind":"providerReported"}), 0),
            (json!({"kind":"estimated"}), 0),
            (json!({"kind":"unknown"}), 11),
            (json!({"kind":"mixed"}), 11),
            (Value::Null, 11),
        ] {
            let (report, graph) = sample_cost(0.0, provenance);
            let lifetime = lifetime(&report, &graph).unwrap();
            let usage = lifetime.models[&Tool::Codex]["sample"];
            let tool = lifetime.tools[&Tool::Codex];
            assert_eq!(usage.tokens, tool.tokens);
            assert_eq!(usage.cost_usd, tool.cost_usd);
            assert_eq!(usage.unpriced_tokens, tool.unpriced_tokens);
            assert_eq!(usage.tokens.total(), 11);
            assert_eq!(usage.unpriced_tokens, unpriced);
            assert_eq!(usage.cost_usd, 0.0);
        }
        let (report, graph) = sample_cost(0.01, json!({"kind":"mixed"}));
        let usage = lifetime(&report, &graph).unwrap().tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 11);
        assert_eq!(usage.unpriced_tokens, 0);
        assert_eq!(usage.cost_usd, 0.01);
    }

    #[test]
    fn lifetime_keeps_known_cost_and_withholds_unmatched_graph_rows() {
        let (mut report, graph) = sample_cost(0.00123456789, json!({"kind":"estimated"}));
        let mut undated = report["entries"][0].clone();
        undated["model"] = json!("undated");
        report["entries"].as_array_mut().unwrap().push(undated);
        let usage = lifetime(&report, &graph).unwrap().tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 22);
        assert_eq!(usage.unpriced_tokens, 11);
        assert_eq!(usage.cost_usd, 0.00123456789);

        {
            let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
            let dated = parse_lifetime(
                &serde_json::to_vec(&report).unwrap(),
                Some(&serde_json::to_vec(&graph).unwrap()),
                day,
            )
            .unwrap()
            .overview
            .unwrap();
            assert_eq!(dated.active_dates.as_ref(), &[day]);
            assert_eq!(dated.peak_tokens, 11);
            assert!(dated.year.is_none() && dated.days.is_none() && dated.archive.is_none());
        }

        let missing = parse_lifetime(
            &serde_json::to_vec(&report).unwrap(),
            None,
            NaiveDate::from_ymd_opt(2026, 12, 11).unwrap(),
        )
        .unwrap();
        assert!(missing.overview.is_none());
        let usage = missing.models.tools[&Tool::Codex];
        assert_eq!(usage.tokens.total(), 22);
        assert_eq!(usage.unpriced_tokens, 22);
        assert_eq!(usage.cost_usd, 0.0);
    }

    #[cfg(windows)]
    #[test]
    fn lifetime_activity_uses_a_verified_subset_of_the_same_raw_model() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        report["entries"][0]["input"] = json!(8);
        graph["contributions"][0]["activeTimeMs"] = json!(60_000);
        graph["contributions"][0]["clients"][0]["messages"] = json!(2);
        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let read = |report: &Value, graph: &Value| {
            parse_lifetime(
                &serde_json::to_vec(report).unwrap(),
                Some(&serde_json::to_vec(graph).unwrap()),
                day,
            )
            .unwrap()
        };
        let lifetime = read(&report, &graph);
        assert_eq!(lifetime.models.tool_totals()[Tool::Codex.index()], 13);
        assert_eq!(lifetime.models.tools[&Tool::Codex].unpriced_tokens, 13);
        let activity = lifetime.overview.unwrap();
        assert_eq!(activity.today, core_counts(11, 0));
        assert_eq!(activity.active_dates.as_ref(), &[day]);
        assert!(!activity.dates_complete);
        assert_eq!(activity.current_streak, 1);
        assert_eq!(activity.peak_tokens, 11);
        assert_eq!(activity.counts.messages, Some(2));
        assert_eq!(activity.counts.active_ms, Some(60_000));
        assert!(activity.days.is_none() && activity.year.is_none() && activity.archive.is_none());
        assert!(activity.activity_prices.is_empty() && activity.recap_note.is_none());

        let mut wrong_component = graph.clone();
        wrong_component["contributions"][0]["clients"][0]["tokens"]["input"] = json!(2);
        wrong_component["contributions"][0]["clients"][0]["tokens"]["output"] = json!(7);
        assert!(read(&report, &wrong_component).overview.is_none());

        let mut wrong_model = graph.clone();
        wrong_model["contributions"][0]["clients"][0]["modelId"] = json!("SAMPLE");
        assert!(read(&report, &wrong_model).overview.is_none());
        let mut incomplete = report.clone();
        incomplete["entries"]
            .as_array_mut()
            .unwrap()
            .push(json!({"client":"codex"}));
        assert!(read(&incomplete, &graph).overview.is_none());
        let mut incomplete = graph.clone();
        incomplete["contributions"][0]["clients"]
            .as_array_mut()
            .unwrap()
            .push(json!({"client":"codex"}));
        assert!(read(&report, &incomplete).overview.is_none());
        assert!(
            read(&report, &json!({"contributions": []}))
                .overview
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_week_of_dated_activity_is_not_complete_when_all_time_also_has_undated_usage() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let base = graph["contributions"][0].clone();
        let entries = (0..7)
            .map(|ago| {
                let mut entry = base.clone();
                entry["date"] = json!(today - chrono::Days::new(ago));
                entry
            })
            .collect::<Vec<_>>();
        graph["contributions"] = entries.into();
        let model = &mut report["entries"][0];
        for field in ["input", "output", "cacheRead", "cacheWrite", "reasoning"] {
            model[field] = json!(7 * model[field].as_u64().unwrap());
        }
        model["cost"] = json!(1.75);
        let read = |report: &Value| {
            parse_lifetime(
                &serde_json::to_vec(report).unwrap(),
                Some(&serde_json::to_vec(&graph).unwrap()),
                today,
            )
            .unwrap()
            .overview
            .unwrap()
        };
        let complete = read(&report);
        assert!(complete.dates_complete);
        assert_eq!(complete.active_dates.len(), 7);
        report["entries"][0]["input"] = json!(43);
        let partial = read(&report);
        assert!(!partial.dates_complete);
        assert_eq!(partial.active_dates, complete.active_dates);
    }

    #[test]
    fn model_rows_reconcile_after_redaction_and_top_model_limit() {
        let (mut report, mut graph) = sample_cost(0.25, json!({"kind":"estimated"}));
        let entry = report["entries"][0].clone();
        let price = graph["contributions"][0]["clients"][0].clone();
        let entries = report["entries"].as_array_mut().unwrap();
        let prices = graph["contributions"][0]["clients"].as_array_mut().unwrap();
        entries.clear();
        prices.clear();
        for n in 0..130 {
            let mut entry = entry.clone();
            let mut price = price.clone();
            let id = format!("model-{n:03}");
            entry["model"] = json!(id);
            price["modelId"] = json!(id);
            if n == 129 {
                entry["input"] = json!(10);
                price["tokens"]["input"] = json!(10);
            }
            entries.push(entry);
            prices.push(price);
        }
        let mut private = entry.clone();
        private["model"] = json!(r"C:\private\run.jsonl");
        entries.push(private);
        let mut claude = entry;
        claude["model"] = json!("model-000");
        claude["client"] = json!("claude");
        entries.push(claude);
        let lifetime = lifetime(&report, &graph).unwrap();
        let rows = &lifetime.models[&Tool::Codex];
        assert_eq!(rows.len(), 129);
        assert!(rows.contains_key("model-129"));
        assert!(!rows.contains_key("model-127"));
        assert!(!rows.contains_key("model-128"));
        assert!(!rows.contains_key(r"C:\private\run.jsonl"));
        let remainder = rows[OTHER_MODELS];
        assert_eq!(remainder.tokens.total(), 33);
        assert_eq!(remainder.cost_usd, 0.5);
        assert_eq!(remainder.unpriced_tokens, 11);
        let mut sum = ModelUsage::default();
        for &row in rows.values() {
            sum.add(row).unwrap();
        }
        let tool = lifetime.tools[&Tool::Codex];
        assert_eq!(sum.tokens, tool.tokens);
        assert_eq!(sum.cost_usd, tool.cost_usd);
        assert_eq!(sum.unpriced_tokens, tool.unpriced_tokens);
        let claude = lifetime.models[&Tool::Claude]["model-000"];
        assert_eq!(claude.tokens.total(), 10);
        assert_eq!(claude.unpriced_tokens, 10);
        assert_eq!(claude.cost_usd, 0.0);
    }

    #[test]
    fn a_full_scan_answers_once_with_its_worst_result() {
        let mut scan = FullScanProgress::default();
        assert_eq!(scan.finish(FullScanProgress::HISTORY, FullScan::Done), None);
        assert_eq!(scan.fail(), None);
        scan.start();
        assert_eq!(
            scan.finish(FullScanProgress::HISTORY, FullScan::HistoryFailed),
            None
        );
        assert_eq!(scan.finish(FullScanProgress::RECENT, FullScan::Done), None);
        // A repeated report does not stand in for one that is still missing.
        assert_eq!(scan.finish(FullScanProgress::RECENT, FullScan::Done), None);
        assert_eq!(
            scan.finish(FullScanProgress::LIFETIME, FullScan::Done),
            Some(FullScan::HistoryFailed)
        );
        scan.start();
        assert_eq!(scan.fail(), Some(FullScan::Failed));
        assert_eq!(
            scan.finish(FullScanProgress::LIFETIME, FullScan::Done),
            None
        );
    }

    #[test]
    fn a_scan_of_more_days_may_take_longer() {
        let limit = |arguments: &[&str]| {
            time_limit(&arguments.iter().map(OsString::from).collect::<Vec<_>>())
        };
        let day = "2026-12-31";
        assert_eq!(limit(&["--since", day, "--until", day]), TODAY_TIMEOUT);
        assert_eq!(
            limit(&["--since", "2026-12-01", "--until", day]),
            SCAN_TIMEOUT
        );
        let month = "month:2026-12-01:2026-12-31";
        assert_eq!(limit(&["--window", month]), SCAN_TIMEOUT);
        assert_eq!(
            limit(&["--window", month, "--window", "all::"]),
            LIFETIME_TIMEOUT
        );
        assert_eq!(limit(&["graph", "--offline"]), LIFETIME_TIMEOUT);
    }

    #[test]
    fn model_labels_allow_provider_ids_and_hide_pathlike_or_oversized_values() {
        for id in [
            "gpt-5.4",
            "claude-sonnet-4-6",
            "anthropic/claude-opus-4-6",
            "cline-pass/glm-5.2",
            "qwen3:30b",
            "ollama-model:latest",
            "minimax/minimax-m3",
            "deepseek/deepseek-v4:free",
            "accounts/fireworks/models/kimi-k2",
        ] {
            assert_eq!(shared_model_label(id), id);
        }
        for id in [
            "",
            "/private/session",
            "private//session",
            "a.folder/session",
            "openai/../secret",
            "model:log.jsonl",
            "openai/log.jsonl",
            "C:/Users",
            "C:30b",
            "openai/file.jsonl:30b",
            "model:latest:2",
            "gpt\nsecret",
            "<model>",
            "model?token=private",
            &"x".repeat(97),
        ] {
            assert_eq!(shared_model_label(id), OTHER_MODELS);
        }
    }

    #[test]
    fn shared_model_names_fold_case_and_scope_antigravity_names() {
        assert_eq!(Tool::Codex.shared_model("  GPT-5  "), "gpt-5");
        assert_eq!(Tool::Codex.shared_model("OPENAI/GPT-5"), "openai/gpt-5");
        assert_eq!(Tool::Codex.shared_model("QWEN3:30B"), "qwen3:30b");
        assert_eq!(
            Tool::Antigravity.shared_model("Gemini-Flash-Worker-AGY"),
            "gemini-4-hydrogen"
        );
        assert_eq!(
            Tool::Antigravity.shared_model("model_placeholder_m437"),
            "gemini-4-carbon"
        );
        assert_eq!(
            Tool::Antigravity.shared_model("model_placeholder_m419"),
            "gemini-4-argon"
        );
        assert_eq!(
            Tool::Antigravity.shared_model("model_placeholder_m535"),
            "gemini-4-neon"
        );
        assert_eq!(
            Tool::Codex.shared_model("model_placeholder_m535"),
            "model_placeholder_m535"
        );
    }

    #[test]
    fn a_partial_scanner_report_cannot_change_the_last_whole_roster() {
        let whole = WholeReports::default();
        let arguments = vec![OsString::from("report")];
        let tools = |tools: &'static [&'static str], missing| Outline {
            error: false,
            tools: Some(tools.iter().copied().collect()),
            left_out: if missing {
                [Some(Tool::Claude)].into()
            } else {
                BTreeSet::new()
            },
        };
        assert!(whole.accept(arguments.clone(), tools(&["codex", "claude"], false), true));
        assert!(whole.accept(arguments.clone(), tools(&["codex"], true), true));
        assert!(!whole.accept(arguments.clone(), tools(&[], true), true));
        assert!(!whole.accept(arguments.clone(), tools(&["codex"], false), false));
        assert!(whole.accept(arguments, tools(&["codex", "claude"], false), false));
    }

    #[test]
    fn lifetime_leaves_out_only_a_bad_row_and_rejects_an_overflow() {
        let (report, graph) = sample_cost(0.5, json!({"kind":"estimated"}));
        let good = lifetime(&report, &graph).unwrap();
        for (field, invalid) in [
            ("client", json!("generated")),
            ("client", Value::Null),
            ("cost", json!(-1)),
            ("input", json!(-1)),
            ("output", json!(u64::MAX)),
        ] {
            let (mut report, mut graph) = (report.clone(), graph.clone());
            let rows = report["entries"].as_array_mut().unwrap();
            rows.push(rows[0].clone());
            rows[1][field] = invalid.clone();
            let rows = graph["contributions"][0]["clients"].as_array_mut().unwrap();
            rows.push(rows[0].clone());
            match field {
                "client" | "cost" => rows[1][field] = invalid,
                _ => rows[1]["tokens"][field] = invalid,
            }
            assert_eq!(lifetime(&report, &graph).unwrap(), good, "{field}");
        }
        let (mut report, graph) = sample_cost(1e308, json!({"kind":"estimated"}));
        let row = report["entries"][0].clone();
        report["entries"].as_array_mut().unwrap().push(row);
        assert!(lifetime(&report, &graph).is_err());
    }

    #[test]
    fn combines_model_rows_without_double_counting_reasoning() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let data = br#"{
          "groupBy":"client,session,model",
          "entries":[
            {"client":"claude","sessionId":"same","model":"a","input":150,"output":60,"cacheRead":0,"cacheWrite":10,"reasoning":7},
            {"client":"codex","sessionId":"same","model":"b","input":90,"output":30,"cacheRead":10,"cacheWrite":0,"reasoning":10,
             "performance":{"timedTokens":70,"timedOutputTokens":25,"timedReasoningTokens":10,"totalDurationMs":2000}},
            {"client":"codex","sessionId":"same","model":"c","input":2,"output":1,"cacheRead":3,"cacheWrite":0,"reasoning":0}
          ],
          "sessions":[{"client":"codex","sessionId":"same","lastActiveMs":42}]
        }"#;
        let TodayScan {
            snapshot: usage,
            counters,
            ..
        } = parse_report(data, day, false).unwrap();
        assert!(counters.is_empty());
        let TodayScan {
            snapshot: enabled,
            counters,
            ..
        } = parse_report(data, day, true).unwrap();
        assert_eq!(enabled.total, usage.total);
        assert_eq!(
            counters.into_values().collect::<Vec<_>>(),
            [Counters {
                timed_tokens: 70,
                timed_output_tokens: 35,
                total_duration_ms: 2000,
            }]
        );
        // The report by model has the same timing, for the average of a range.
        let models = br#"{"groupBy":"client,model","entries":[
            {"client":"codex","model":"b","input":90,"output":30,"cacheRead":10,"cacheWrite":0,"reasoning":10,"cost":0,
             "performance":{"timedTokens":70,"timedOutputTokens":25,"timedReasoningTokens":10,"totalDurationMs":2000}},
            {"client":"codex","model":"c","input":2,"output":1,"cacheRead":3,"cacheWrite":0,"reasoning":0,"cost":0}
        ]}"#;
        let models = serde_json::from_slice(models).unwrap();
        let (report, _) = read_model_report_with_coverage(models, [].iter(), day).unwrap();
        let live = parse_report(data, day, false).unwrap().models.unwrap();
        let timing = report.timing.as_ref().unwrap().all;
        assert_eq!((timing.timed_tokens, timing.total_duration_ms), (70, 2000));
        assert_eq!(live.timing, report.timing);
        assert_eq!(usage.total, 366);
        assert_eq!(usage.sessions.len(), 2);
        assert_eq!(usage.sessions[0].tool, Tool::Codex);
        assert_eq!(usage.sessions[0].models.len(), 2);
        assert_eq!(usage.sessions[0].tokens.total(), 146);
    }

    #[test]
    fn keeps_what_the_scanner_says_about_each_session() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let row = |id: &str| json!({"client":"codex","sessionId":id,"model":"a","input":1,"output":0,"cacheRead":0,"cacheWrite":0});
        let timed = |ms: u64| {
            let mut row = row("child");
            row["output"] = json!(30);
            row["performance"] =
                json!({"timedTokens":70,"timedOutputTokens":30,"totalDurationMs":ms});
            row
        };
        let data = json!({
            "groupBy": SESSION_GROUP,
            "entries": [timed(500), timed(1500), row("own-parent")],
            "sessions": [
                {"client":"codex","sessionId":"child","firstActiveMs":40,"lastActiveMs":42,
                 "title":"  Explore parser ","parentSessionId":"root"},
                {"client":"codex","sessionId":"own-parent","firstActiveMs":7,"lastActiveMs":0,
                 "title":"  ","parentSessionId":"own-parent"},
            ],
        });
        let usage = parse_report(data.to_string().as_bytes(), day, false)
            .unwrap()
            .snapshot;
        let session = |id: &str| usage.sessions.iter().find(|row| row.id == id).unwrap();
        let child = session("child");
        assert_eq!(child.seen_ms(), Some(42));
        assert_eq!(child.metadata.started_ms, Some(40));
        assert_eq!(child.metadata.title.as_deref(), Some("Explore parser"));
        assert_eq!(child.metadata.parent.as_deref(), Some("root"));
        assert_eq!(child.metadata.timed.timed_output_tokens, 60);
        assert_eq!(child.metadata.timed.total_duration_ms, 2000);
        assert_eq!(HomeSession::new(child).title, child.metadata.title);
        let own_parent = session("own-parent");
        assert_eq!(own_parent.seen_ms(), Some(7));
        assert_eq!(own_parent.metadata.title, None);
        assert_eq!(own_parent.metadata.parent, None);
        assert!(!serde_json::to_string(&usage).unwrap().contains("parser"));
    }

    fn report_folders(report: &Report) -> Projects {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::fixture(dir.path());
        Projects::read(
            report,
            &config,
            &agent_sources::AgentRoots::default(),
            &mut TitleCache::default(),
            &mut ProjectRoots::new(&config),
            &|| false,
        )
    }

    #[test]
    fn joins_workspace_rows_for_each_session_and_skips_unknown_workspace_labels() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let data = br#"{
          "groupBy":"client,workspace,session,model",
          "entries":[
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/one","workspaceLabel":"C:/one","input":20,"output":1,"messageCount":1,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"two","workspaceLabel":"two","input":40,"output":2,"messageCount":2,"cacheRead":0,"cacheWrite":0},
            {"client":"claude","sessionId":"same","model":"b","workspaceKey":null,"workspaceLabel":"Unknown workspace","input":70,"output":3,"messageCount":1,"cacheRead":0,"cacheWrite":0}
          ],
          "workspaces":[{"workspaceKey":"C:/one","path":"C:/one"},{"workspaceKey":"two","path":"C:/two"}]
        }"#;
        assert!(parse_report(data, day, false).is_err());
        let report = serde_json::from_slice(data).unwrap();
        let folders = report_folders(&report);
        let usage = read_usage(report, day, Some(&folders), None).unwrap();
        assert_eq!(usage.sessions.len(), 2);
        assert_eq!(usage.sessions[0].models["a"].total(), 63);
        assert_eq!(usage.sessions[0].recorded_calls, Some(3));
        assert_eq!(
            usage.sessions[0].projects,
            BTreeSet::from(["one".to_owned(), "two".to_owned()])
        );
        assert_eq!(usage.sessions[1].tokens.total(), 73);
        assert_eq!(usage.sessions[1].recorded_calls, Some(1));
        assert!(usage.sessions[1].projects.is_empty());
        let cached = serde_json::to_string(&usage).unwrap();
        assert!(!cached.contains("projects"));
        assert!(!cached.contains("C:/one"));
        assert!(!cached.contains("recorded_calls"));

        for unavailable in [serde_json::Value::Null, json!("unknown"), json!(u64::MAX)] {
            let mut data: serde_json::Value = serde_json::from_slice(data).unwrap();
            data["entries"][1]["messageCount"] = unavailable;
            let report = serde_json::from_value(data).unwrap();
            let usage = read_usage(report, day, Some(&folders), None).unwrap();
            assert_eq!(usage.sessions[0].recorded_calls, None);
            assert_eq!(usage.sessions[0].total(), 63);
            assert_eq!(usage.sessions[1].recorded_calls, Some(1));
        }
    }

    #[test]
    fn folders_with_one_name_are_one_project_beside_the_usage_without_a_folder() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let data = br#"{
          "groupBy":"client,workspace,session,model",
          "entries":[
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/one/work","workspaceLabel":"work","input":20,"output":1,"cacheRead":0,"cacheWrite":0,"cost":0.21},
            {"client":"codex","sessionId":"same","model":"b","workspaceKey":"C:/one/work","workspaceLabel":"work","input":9,"output":0,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","sessionId":"same","model":"a","workspaceKey":"C:/two/Work","workspaceLabel":"Work","input":40,"output":2,"cacheRead":0,"cacheWrite":0,"cost":0.42},
            {"client":"claude","sessionId":"same","model":"c","workspaceKey":"C:/one/work","workspaceLabel":"work","input":50,"output":0,"cacheRead":0,"cacheWrite":0,"cost":0.50},
            {"client":"claude","model":"b","workspaceKey":null,"workspaceLabel":"Unknown workspace","input":70,"output":3,"cacheRead":0,"cacheWrite":0,"cost":0}
          ],
          "workspaces":[{"workspaceKey":"C:/one/work","path":"C:/one/work"},{"workspaceKey":"C:/two/Work","path":"C:/two/Work"}]
        }"#;
        let report = serde_json::from_slice(data).unwrap();
        let report =
            read_projects(&report, &report_folders(&report), day, ProjectRange::Last7).unwrap();
        assert_eq!(report.rows.len(), 2);
        assert_eq!(report.totals, crate::usage::core_counts(72, 123));
        assert_eq!(report.headline.tokens, 195);
        assert!((report.headline.cost_usd.unwrap() - 1.13).abs() < 1e-12);
        assert_eq!(report.headline.unpriced_tokens, 82);
        let first = &report.rows[0];
        assert_eq!((first.key.as_deref(), &*first.name), (Some("work"), "Work"));
        assert_eq!(first.tokens.total(), 122);
        assert!((first.cost.usd - 1.13).abs() < 1e-12);
        assert_eq!(first.cost.unpriced, 9);
        assert_eq!(first.models[&Tool::Codex]["a"].total(), 63);
        assert_eq!(first.session_count(), 2);
        let unassigned = &report.rows[1];
        assert_eq!(unassigned.name, "Unassigned");
        assert_eq!(unassigned.tokens.total(), 73);
        assert_eq!(unassigned.cost.usd, 0.0);
        assert_eq!(unassigned.cost.unpriced, 73);
        assert_eq!(unassigned.session_count(), 0);
        assert_eq!(
            ProjectRange::Month.bounds(day).unwrap().0.to_string(),
            "2027-01-01"
        );
        assert_eq!(
            ProjectRange::Last7.bounds(day).unwrap().0.to_string(),
            "2026-12-27"
        );
        assert_eq!(ProjectRange::AllTime.bounds(day), None);
        let yesterday = day.pred_opt().unwrap();
        assert_eq!(
            ProjectRange::Yesterday.bounds(day),
            Some((yesterday, yesterday))
        );
        let monday = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        assert_eq!(ProjectRange::Week.bounds(day), Some((monday, day)));
    }

    #[test]
    fn project_headline_includes_priced_unassigned_and_distinguishes_explicit_free_usage() {
        let day = NaiveDate::from_ymd_opt(2027, 1, 2).unwrap();
        let data = br#"{
          "groupBy":"client,workspace,session,model",
          "entries":[
            {"client":"lmstudio","model":"local","workspaceKey":"fixture","input":11,"output":0,"cacheRead":0,"cacheWrite":0,"cost":0},
            {"client":"lmstudio","model":"local","workspaceKey":"fixture","input":7,"output":0,"cacheRead":0,"cacheWrite":0},
            {"client":"codex","model":"example","workspaceKey":"fixture","input":17,"output":0,"cacheRead":0,"cacheWrite":0,"cost":0},
            {"client":"claude","model":"example","workspaceKey":null,"input":13,"output":0,"cacheRead":0,"cacheWrite":0,"cost":0.13}
          ],
          "workspaces":[{"workspaceKey":"fixture","path":"C:/fixture"}]
        }"#;
        let report = serde_json::from_slice(data).unwrap();
        let report =
            read_projects(&report, &report_folders(&report), day, ProjectRange::Today).unwrap();

        // A folder that shares its name with no other one keeps its path.
        assert!(
            report
                .rows
                .iter()
                .any(|row| row.key.as_deref() == Some("C:/fixture"))
        );
        assert_eq!(report.headline.tokens, 48);
        assert_eq!(report.headline.unpriced_tokens, 24);
        assert_eq!(report.headline.cost_usd, Some(0.13));
        let unassigned = report.rows.iter().find(|row| row.key.is_none()).unwrap();
        assert_eq!(unassigned.cost.usd, 0.13);
        assert_eq!(unassigned.cost.unpriced, 0);
    }

    #[test]
    fn grouped_costs_distinguish_free_local_usage_and_missing_prices() {
        let mut cost = SessionCost::default();
        cost.record(Tool::LmStudio, Some(0.0), 4);
        cost.record(Tool::Codex, Some(0.0), 8);
        cost.record(Tool::Claude, Some(-2.0), 16);
        cost.record(Tool::Claude, Some(f64::INFINITY), 32);
        cost.record(Tool::Claude, Some(0.25), 64);
        assert_eq!(cost.unpriced, 56);
        assert_eq!(cost.usd, 0.25);
    }
}
