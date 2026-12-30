//! Keeps the usage of sessions whose logs are gone and of tools that aren't tracked any more.
//!
//! Every few minutes the usage of each session is saved by day, project and model. A report then
//! gets what is saved of the sessions that no log has now. A session that has a log always counts
//! from its log, so nothing counts twice, and a correction in a log replaces what was saved.

use super::{
    Config, Report, SESSION_WORKSPACE_GROUP, SessionTime, Tokens, Tool, Workspace, graph_command,
    read_bytes, read_json, read_live, report_command,
};
use crate::history;
use crate::profile_json;
use crate::scanner_report::{
    Graph, Outline, Performance, Rows, ScannerClient, ScannerRow, WindowBatch,
};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

pub(crate) const FILE: &str = "kept-sessions.json";
const VERSION: u8 = 1;
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
/// How often the usage of the sessions is saved while there is activity.
pub(super) const INTERVAL: Duration = super::wait_millis(300_000);
/// A missing session is looked for again only after this time.
const LOOK_AGAIN: Duration = super::wait_millis(30_000);
/// Some sessions have days that don't add up. All of their days are read only this often.
const READ_ALL_AGAIN: Duration = super::wait_millis(1_800_000);
/// A process can only be given a command of 32,767 characters on Windows.
const MAX_WINDOWS: usize = 365;
/// How often the logs of a tool that was switched off are tried once more in a run.
const LAST_READS: u8 = 5;
const EVERYTHING: &str = "all";
pub(super) const SAVE_ERROR: &str = "Could not save the usage of the sessions.";
/// A look stopped between two blocks of days, so that newer usage doesn't wait.
pub(super) const PAUSED: &str = "The look at the logs goes on later.";
/// How long a look can hold up the report that asked for it.
const REPORT_WAIT: Duration = super::wait_millis(10_000);
const UNREADABLE: &str = "Could not read the saved usage of deleted logs, so totals may be low.";
const NEWER: &str =
    "Another app version saved the usage of deleted logs, so it isn’t counted here.";

type Key = (Tool, String);
type Stopped = Result<(), &'static str>;

/// Where the scanner's price for some usage came from.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
enum Price {
    #[default]
    Unknown,
    Reported,
    Estimated,
    /// Only a part has a price.
    Mixed,
}

impl Price {
    fn read(kind: Option<&str>) -> Self {
        match kind {
            Some("providerReported") => Self::Reported,
            Some("estimated") => Self::Estimated,
            Some("mixed") => Self::Mixed,
            _ => Self::Unknown,
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Reported => "providerReported",
            Self::Estimated => "estimated",
            Self::Mixed => "mixed",
        }
    }
}

/// What a session used of one model in one project on one day.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    /// Missing when the log has no time for it. Only all time counts that.
    day: Option<NaiveDate>,
    workspace: Option<Arc<str>>,
    model: Arc<str>,
    tokens: Tokens,
    cost: f64,
    price: Price,
    messages: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Kept {
    first_ms: Option<i64>,
    last_ms: Option<i64>,
    parent: Option<String>,
    /// The folder it came from, for a tool whose folder can hold another account.
    source: Option<Arc<str>>,
    /// Whether only WSL has its log. Unknown when that couldn't be read.
    wsl: Option<bool>,
    /// No log has it any more.
    gone: bool,
    rows: Vec<Row>,
}

/// The file. Names that many rows share are written once.
#[derive(Default, Deserialize, Serialize)]
struct Saved {
    version: u8,
    /// Different after every write, so that another running app is noticed.
    revision: uuid::Uuid,
    zone: String,
    tracked: BTreeSet<Tool>,
    through: Option<NaiveDate>,
    names: Vec<String>,
    /// The project folders that the scanner found for its keys.
    folders: BTreeMap<String, String>,
    #[serde(default)]
    sources: Sources,
    sessions: Vec<SavedSession>,
}

#[derive(Deserialize, Serialize)]
struct SavedSession {
    tool: Tool,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wsl: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
    rows: Vec<SavedRow>,
}

/// Day, project, model, the five kinds of tokens, cost, price and messages.
type SavedRow = (
    Option<NaiveDate>,
    Option<usize>,
    usize,
    [u64; 5],
    f64,
    Price,
    u64,
);

/// Where the last look read the sessions from.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
struct Sources {
    /// The folders from Settings.
    chosen: BTreeMap<Tool, BTreeSet<String>>,
    /// The ones that could be read, with those that every tool has.
    read: BTreeMap<Tool, BTreeSet<String>>,
    wsl: bool,
    distributions: BTreeSet<String>,
}

impl Sources {
    fn of(config: &Config, tools: &BTreeSet<Tool>) -> Self {
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let home = text(&config.scanner_home);
        let mut chosen: BTreeMap<Tool, BTreeSet<String>> = (tools.iter())
            .map(|&tool| (tool, BTreeSet::from([home.clone()])))
            .collect();
        for (tool, path) in config.source_roots() {
            if let Some(chosen) = chosen.get_mut(&tool) {
                chosen.insert(text(&path));
            }
        }
        let mut read = super::source_paths::reachable(config);
        read.retain(|tool, _| tools.contains(tool));
        // The recorded work of ChatGPT follows its own choice, and none of it is saved here.
        if let Some(read) = read.get_mut(&Tool::Codex) {
            read.remove(&text(&super::codex_work::logs(config)));
        }
        Self {
            chosen,
            read,
            wsl: config.scan_wsl,
            distributions: config.wsl_sources.mounted(),
        }
    }

    /// Whether `now` leaves out the folder of this session. Its log is still there.
    fn taken_out(&self, now: &Self, tool: Tool, kept: &Kept) -> bool {
        let less = !within(self.chosen.get(&tool), now.chosen.get(&tool));
        less || (self.wsl && !now.wsl && kept.wsl == Some(true))
    }

    /// Whether a folder can't be read now, as when its drive isn't connected, or a distribution
    /// was stopped. That takes the logs with it.
    fn away(&self, now: &Self, tool: Tool) -> bool {
        let stopped = now.wsl && !self.distributions.is_subset(&now.distributions);
        stopped || !within(self.read.get(&tool), now.read.get(&tool))
    }

    /// Whether `now` has a folder or a distribution that was away.
    fn is_back(&self, now: &Self) -> bool {
        let mut read = now.read.iter();
        !now.distributions.is_subset(&self.distributions)
            || read.any(|(tool, now)| !within(Some(now), self.read.get(tool)))
    }

    /// Takes over what was read of these tools.
    fn update(&mut self, mut now: Self) {
        for (held, now) in [
            (&mut self.chosen, &mut now.chosen),
            (&mut self.read, &mut now.read),
        ] {
            held.append(now);
        }
        (self.wsl, self.distributions) = (now.wsl, now.distributions);
    }
}

fn within(some: Option<&BTreeSet<String>>, all: Option<&BTreeSet<String>>) -> bool {
    some.is_none_or(|some| some.is_empty() || all.is_some_and(|all| some.is_subset(all)))
}

/// When the file was written, and its size.
type Stamp = (SystemTime, u64);

#[derive(Clone, Default)]
struct State {
    /// Whether this run of the collector uses the file.
    open: bool,
    /// Why it can't be used, although it should be.
    failed: Option<&'static str>,
    /// The file as this run last read or wrote it.
    stamp: Option<Stamp>,
    /// Nil until this run has read or written a file.
    revision: uuid::Uuid,
    zone: String,
    tracked: BTreeSet<Tool>,
    through: Option<NaiveDate>,
    folders: BTreeMap<Arc<str>, String>,
    sources: Sources,
    sessions: BTreeMap<Tool, BTreeMap<String, Kept>>,
    /// Tools that were switched off since the last look. They are read once more.
    leaving: BTreeSet<Tool>,
    /// How often that failed in this run.
    not_read: u8,
    /// Sessions that the reports since the last look don't have.
    unseen: BTreeSet<Key>,
    looked_at: Option<Instant>,
    /// When a look left it open where a session is.
    in_vain_at: Option<Instant>,
    read_all_at: Option<Instant>,
    /// Sessions whose days don't add up yet.
    rough: BTreeSet<Key>,
}

/// The usage that this computer has no log of, shared by every scan of a collector.
#[derive(Default)]
pub(crate) struct Archive {
    /// Never locked while the scanner runs, so that a report doesn't wait for a look.
    state: Mutex<State>,
    /// Locked by the one look at the logs that can run at a time.
    looking: Mutex<()>,
    /// Different for every run of the collector and after clearing. A look that began before
    /// changes nothing.
    run: AtomicU64,
    progress: Mutex<Option<Progress>>,
    /// The folders that could be read, for the graphs until the next look. A dead network folder
    /// can take long to answer.
    folders: Mutex<Option<(Instant, Sources)>>,
    /// The most days that one scan has to read, for the tests.
    #[cfg(test)]
    slow_from: Mutex<Option<usize>>,
    /// Scans with this tool take too long.
    #[cfg(test)]
    hangs: Mutex<Option<Tool>>,
    #[cfg(test)]
    logs: Mutex<Option<Vec<Log>>>,
    #[cfg(test)]
    scans: std::sync::atomic::AtomicUsize,
}

/// The part of the scanner's arguments that decides which usage is in its report.
struct Request {
    zone: String,
    graph: bool,
    by_model: bool,
    /// The name of each window and its days. A report without windows has one without a name.
    windows: Vec<(Option<String>, Option<NaiveDate>, Option<NaiveDate>)>,
}

impl Request {
    fn read(arguments: &[OsString]) -> Option<Self> {
        let values = |name: &'static str| {
            let named = arguments.windows(2).filter(move |pair| pair[0] == name);
            named.filter_map(|pair| pair[1].to_str())
        };
        let day = |text: &str| text.parse::<NaiveDate>().ok();
        let zone = values("--bucket-timezone").next()?.to_owned();
        let graph = arguments.first().is_some_and(|command| command == "graph");
        let group = values("--group-by").next();
        if !graph && group.is_none() {
            return None;
        }
        let mut windows: Vec<_> = values("--window")
            .map(|window| {
                let mut parts = window.split(':');
                let name = parts.next().map(ToOwned::to_owned);
                (name, parts.next().and_then(day), parts.next().and_then(day))
            })
            .collect();
        if windows.is_empty() {
            let bound = |name| values(name).next().and_then(day);
            windows.push((None, bound("--since"), bound("--until")));
        }
        Some(Self {
            zone,
            graph,
            by_model: group == Some("client,model"),
            windows,
        })
    }

    fn has(&self, day: Option<NaiveDate>) -> bool {
        let mut windows = self.windows.iter();
        windows.any(|(_, first, last)| includes(*first, *last, day))
    }
}

fn includes(first: Option<NaiveDate>, last: Option<NaiveDate>, day: Option<NaiveDate>) -> bool {
    let Some(day) = day else {
        return first.is_none() && last.is_none();
    };
    first.is_none_or(|first| first <= day) && last.is_none_or(|last| day <= last)
}

/// The sessions that a report has.
type Seen<'a> = HashMap<Tool, HashSet<&'a str>>;

/// Saved usage for one window of a report.
#[derive(Default)]
pub(super) struct Addition {
    window: Option<String>,
    sessions: Vec<(Key, Kept)>,
    folders: BTreeMap<Arc<str>, String>,
}

/// The project, model and, for a graph, the day that rows are added up by.
type Part = (Option<NaiveDate>, Option<Arc<str>>, Arc<str>);

/// The rows of a session, added up by what a report tells apart.
fn sums(rows: &[Row], part: impl Fn(&Row) -> Part) -> BTreeMap<Part, Used> {
    let mut sums = BTreeMap::<_, Used>::new();
    for row in rows {
        sums.entry(part(row)).or_default().add(&Used::of(row));
    }
    sums
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Used {
    tokens: Tokens,
    cost: f64,
    messages: u64,
}

impl Used {
    fn of(row: &Row) -> Self {
        Self {
            tokens: row.tokens,
            cost: row.cost,
            messages: row.messages,
        }
    }

    fn add(&mut self, other: &Self) {
        // Every report bounds its totals again.
        let _ = self.tokens.add(other.tokens);
        self.cost += other.cost;
        self.messages = self.messages.saturating_add(other.messages);
    }
}

/// A report that saved usage can be added to.
pub(super) trait Completed: Sized {
    fn partial(&self) -> bool {
        false
    }

    fn seen(&self) -> Option<Seen<'_>>;
    fn add(&mut self, additions: Vec<Addition>);
}

impl Report {
    pub(super) fn partial(&self) -> bool {
        !self.entries.left_out().is_empty() || !self.sessions.left_out().is_empty()
    }

    fn add_kept(&mut self, addition: Addition) {
        let by_project = self.group_by == SESSION_WORKSPACE_GROUP;
        let mut added = BTreeSet::new();
        for ((tool, id), kept) in addition.sessions {
            let project = |row: &Row| row.workspace.clone().filter(|_| by_project);
            for ((_, workspace, model), used) in
                sums(&kept.rows, |row| (None, project(row), row.model.clone()))
            {
                added.extend(workspace.clone());
                self.entries.push_retained(ScannerRow::retained(
                    tool,
                    (!id.is_empty()).then(|| id.clone()),
                    model.to_string(),
                    workspace.map(|key| key.to_string()),
                    used.tokens,
                    used.cost,
                    used.messages,
                ));
            }
            if !id.is_empty() {
                self.sessions.push_retained(SessionTime {
                    client: ScannerClient {
                        id: tool.id(),
                        tool,
                    },
                    session_id: id,
                    first_active_ms: kept.first_ms,
                    last_active_ms: kept.last_ms,
                    title: None,
                    parent_session_id: kept.parent,
                    kept: true,
                });
            }
        }
        let known: HashSet<_> = (self.workspaces.iter())
            .map(|workspace| workspace.workspace_key.clone())
            .collect();
        let new = added.into_iter().filter(|key| !known.contains(&**key));
        let new = new.map(|key| Workspace {
            path: addition.folders.get(&key).cloned(),
            workspace_key: key.to_string(),
        });
        self.workspaces.extend(new);
    }

    fn note<'a>(&'a self, seen: &mut Seen<'a>) {
        for entry in &self.entries {
            if let Some(id) = entry.session_id.as_deref().filter(|id| !id.is_empty()) {
                seen.entry(entry.client.tool).or_default().insert(id);
            }
        }
    }
}

impl Completed for serde_json::Result<Report> {
    fn partial(&self) -> bool {
        self.as_ref().is_ok_and(Report::partial)
    }

    fn seen(&self) -> Option<Seen<'_>> {
        let mut seen = Seen::new();
        self.as_ref().ok()?.note(&mut seen);
        Some(seen)
    }

    fn add(&mut self, additions: Vec<Addition>) {
        if let Ok(report) = self {
            additions
                .into_iter()
                .for_each(|addition| report.add_kept(addition));
        }
    }
}

impl Completed for serde_json::Result<WindowBatch<Report>> {
    fn partial(&self) -> bool {
        self.as_ref()
            .is_ok_and(|batch| batch.windows.values().any(Report::partial))
    }

    fn seen(&self) -> Option<Seen<'_>> {
        let mut seen = Seen::new();
        for report in self.as_ref().ok()?.windows.values() {
            report.note(&mut seen);
        }
        Some(seen)
    }

    fn add(&mut self, additions: Vec<Addition>) {
        let Ok(batch) = self else { return };
        for addition in additions {
            let name = addition.window.as_deref().unwrap_or_default();
            if let Some(report) = batch.windows.get_mut(name) {
                report.add_kept(addition);
            }
        }
    }
}

/// Only a graph is completed as bytes. It names no sessions.
impl Completed for io::Result<Vec<u8>> {
    fn seen(&self) -> Option<Seen<'_>> {
        None
    }

    fn add(&mut self, additions: Vec<Addition>) {
        let Ok(bytes) = self else { return };
        let mut days = BTreeMap::<NaiveDate, Vec<Value>>::new();
        for ((tool, _), kept) in additions.into_iter().flat_map(|addition| addition.sessions) {
            for row in kept.rows {
                let Some(day) = row.day else {
                    continue;
                };
                let Tokens {
                    input,
                    output,
                    cache_read,
                    cache_write,
                    reasoning,
                } = row.tokens;
                days.entry(day).or_default().push(json!({
                    "client": tool.id(),
                    "modelId": &*row.model,
                    "tokens": {
                        "input": input, "output": output, "cacheRead": cache_read,
                        "cacheWrite": cache_write, "reasoning": reasoning,
                    },
                    "cost": row.cost,
                    "costProvenance": {"kind": row.price.kind()},
                    "messages": row.messages,
                }));
            }
        }
        if days.is_empty() {
            return;
        }
        let Ok(mut graph) = serde_json::from_slice::<Value>(bytes) else {
            return;
        };
        let contributions = graph.get_mut("contributions");
        let Some(contributions) = contributions.and_then(Value::as_array_mut) else {
            return;
        };
        for (day, mut rows) in days {
            let date = day.to_string();
            match (contributions.iter_mut()).find(|row| row["date"] == *date) {
                Some(row) => {
                    if let Some(clients) = row["clients"].as_array_mut() {
                        clients.append(&mut rows);
                    }
                }
                None => contributions.push(json!({"date": date, "clients": rows})),
            }
        }
        contributions.sort_by(|a, b| a["date"].as_str().cmp(&b["date"].as_str()));
        if let Ok(graph) = serde_json::to_vec(&graph) {
            *bytes = graph;
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelRow<'a> {
    client: &'a str,
    model: &'a str,
    input: i64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    reasoning: u64,
    cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    performance: Option<Performance>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelRows<'a> {
    group_by: &'static str,
    entries: Vec<ModelRow<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    retained_partial: bool,
}

#[derive(Deserialize)]
struct SessionRows {
    entries: Rows<ScannerRow>,
    #[serde(default)]
    sessions: Rows<SessionTime>,
    error: Option<serde::de::IgnoredAny>,
}

/// Either one report or one for each window.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionReports {
    entries: Option<Rows<ScannerRow>>,
    #[serde(default)]
    sessions: Rows<SessionTime>,
    #[serde(default)]
    windows: BTreeMap<String, SessionRows>,
    schema_version: Option<u8>,
    error: Option<serde::de::IgnoredAny>,
}

impl SessionReports {
    fn seen(&self) -> Seen<'_> {
        let mut seen = Seen::new();
        let windows = self.windows.values().flat_map(|report| &report.entries);
        for row in self.entries.iter().flatten().chain(windows) {
            if let Some(id) = row.session_id.as_deref().filter(|id| !id.is_empty()) {
                seen.entry(row.client.tool).or_default().insert(id);
            }
        }
        seen
    }

    fn partial(&self) -> bool {
        !self.sessions.left_out().is_empty()
            || self
                .entries
                .as_ref()
                .is_some_and(|rows| !rows.left_out().is_empty())
            || self.windows.values().any(|report| {
                !report.entries.left_out().is_empty() || !report.sessions.left_out().is_empty()
            })
    }
}

impl super::Output for serde_json::Result<SessionReports> {
    fn outline(&self) -> Outline {
        let Ok(report) = self else {
            return Outline::default();
        };
        let mut outline = Outline {
            error: report.error.is_some(),
            left_out: report.sessions.left_out().clone(),
            ..Outline::default()
        };
        if let Some(rows) = &report.entries {
            outline.add(rows, |row| row.client);
        }
        if !report.sessions.is_empty() {
            outline.add(&report.sessions, |row| row.client);
        }
        for window in report.windows.values() {
            outline.error |= window.error.is_some();
            outline.add(&window.sessions, |row| row.client);
            outline.add(&window.entries, |row| row.client);
        }
        outline
    }
}

/// Adds up the rows of the sessions, so the report is the same as one by model.
fn by_model<'a>(rows: &'a [ScannerRow], addition: Option<&'a Addition>) -> ModelRows<'a> {
    let mut entries = Vec::<ModelRow<'a>>::new();
    let mut places = HashMap::<(&str, &str), usize>::new();
    let mut add = |row: ModelRow<'a>| {
        let place = *places.entry((row.client, row.model)).or_insert_with(|| {
            entries.push(ModelRow {
                client: row.client,
                model: row.model,
                input: 0,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                reasoning: 0,
                cost: None,
                performance: None,
            });
            entries.len() - 1
        });
        let sum = &mut entries[place];
        sum.input = sum.input.saturating_add(row.input);
        for (sum, value) in [
            (&mut sum.output, row.output),
            (&mut sum.cache_read, row.cache_read),
            (&mut sum.cache_write, row.cache_write),
            (&mut sum.reasoning, row.reasoning),
        ] {
            *sum = sum.saturating_add(value);
        }
        if let Some(cost) = row.cost {
            *sum.cost.get_or_insert_default() += cost;
        }
        if let Some(timed) = row.performance {
            let sum = sum.performance.get_or_insert_default();
            for (sum, value) in [
                (&mut sum.timed_tokens, timed.timed_tokens),
                (&mut sum.timed_output_tokens, timed.timed_output_tokens),
                (
                    &mut sum.timed_reasoning_tokens,
                    timed.timed_reasoning_tokens,
                ),
                (&mut sum.total_duration_ms, timed.total_duration_ms),
            ] {
                if let Some(value) = value {
                    *sum = Some(sum.unwrap_or(0).saturating_add(value));
                }
            }
        }
    };
    for row in rows {
        let tokens = row.reported_tokens();
        add(ModelRow {
            client: row.client.id,
            model: &row.model,
            input: tokens.input,
            output: tokens.output,
            cache_read: tokens.cache_read,
            cache_write: tokens.cache_write,
            reasoning: tokens.reasoning,
            cost: row.cost,
            performance: row.performance,
        });
    }
    let kept = addition.into_iter().flat_map(|addition| &addition.sessions);
    for (tool, row) in
        kept.flat_map(|((tool, _), kept)| kept.rows.iter().map(move |row| (tool, row)))
    {
        add(ModelRow {
            client: tool.id(),
            model: &row.model,
            input: i64::try_from(row.tokens.input).unwrap_or(i64::MAX),
            output: row.tokens.output,
            cache_read: row.tokens.cache_read,
            cache_write: row.tokens.cache_write,
            reasoning: row.tokens.reasoning,
            cost: Some(row.cost),
            performance: None,
        });
    }
    ModelRows {
        group_by: "client,model",
        entries,
        retained_partial: false,
    }
}

/// What a scan found of the sessions.
#[derive(Default)]
struct Found {
    /// Each session's usage by model since its start, and when it was used.
    totals: BTreeMap<Key, (Kept, BTreeMap<Arc<str>, Used>)>,
    days: BTreeSet<NaiveDate>,
    rows: BTreeMap<Key, Vec<Row>>,
    prices: HashMap<(NaiveDate, Tool, Arc<str>), Price>,
    folders: BTreeMap<Arc<str>, String>,
    names: HashSet<Arc<str>>,
}

impl Found {
    fn name(&mut self, name: &str) -> Arc<str> {
        if let Some(name) = self.names.get(name) {
            return name.clone();
        }
        let name = Arc::<str>::from(name);
        self.names.insert(name.clone());
        name
    }

    /// The session of a row. Those that can't be told apart share one without an ID.
    fn key(entry: &ScannerRow) -> Option<Key> {
        let id = (entry.session_id.as_deref()).filter(|_| entry.client.tool != Tool::Reasonix);
        // These follow their own choice and their recordings.
        let task = id.is_some_and(|id| super::codex_work::thread(id).is_some());
        (!task).then(|| (entry.client.tool, id.unwrap_or_default().to_owned()))
    }

    fn read_windows(&mut self, all: Option<&Report>, days: Vec<(NaiveDate, &Report)>) -> Stopped {
        let mut part = Found {
            names: std::mem::take(&mut self.names),
            ..Default::default()
        };
        let read = || {
            if let Some(report) = all {
                super::complete_history(report)?;
                part.read_totals(report)?;
            }
            for (day, report) in days {
                super::complete_history(report)?;
                part.read_days(day, report)?;
            }
            Ok(())
        };
        let result = read();
        self.names = std::mem::take(&mut part.names);
        result.map(|()| self.add(part))
    }

    fn read_days(&mut self, day: NaiveDate, report: &Report) -> Stopped {
        self.days.insert(day);
        for workspace in &report.workspaces {
            if let Some(path) = &workspace.path {
                let key = self.name(&workspace.workspace_key);
                self.folders.insert(key, path.clone());
            }
        }
        for entry in &report.entries {
            let Some(key) = Self::key(entry) else {
                continue;
            };
            let tokens = entry.tokens()?;
            let row = Row {
                day: Some(day),
                workspace: entry.workspace_key.as_deref().map(|key| self.name(key)),
                model: self.name(&entry.model),
                tokens,
                cost: entry.cost.filter(|cost| *cost > 0.0).unwrap_or(0.0),
                price: Price::Unknown,
                messages: entry.message_count.unwrap_or(0),
            };
            if tokens.total() > 0 || row.cost > 0.0 {
                self.rows.entry(key).or_default().push(row);
            }
        }
        Ok(())
    }

    fn read_totals(&mut self, report: &Report) -> Stopped {
        let times: HashMap<_, _> = (&report.sessions)
            .into_iter()
            .map(|time| ((time.client.tool, time.session_id.as_str()), time))
            .collect();
        for entry in &report.entries {
            let Some(key) = Self::key(entry) else {
                continue;
            };
            let used = Used {
                tokens: entry.tokens()?,
                cost: entry.cost.filter(|cost| *cost > 0.0).unwrap_or(0.0),
                messages: entry.message_count.unwrap_or(0),
            };
            let model = self.name(&entry.model);
            let (_, models) = self.totals.entry(key).or_insert_with_key(|key| {
                let time = times.get(&(key.0, key.1.as_str()));
                let kept = Kept {
                    first_ms: time.and_then(|time| time.first_active_ms),
                    last_ms: time.and_then(|time| time.last_active_ms),
                    parent: time.and_then(|time| time.parent_session_id.clone()),
                    ..Default::default()
                };
                (kept, BTreeMap::new())
            });
            models.entry(model).or_default().add(&used);
        }
        Ok(())
    }

    /// Adds the days of another scan.
    fn add(&mut self, other: Self) {
        self.totals.extend(other.totals);
        self.days.extend(other.days);
        for (key, mut rows) in other.rows {
            self.rows.entry(key).or_default().append(&mut rows);
        }
        self.folders.extend(other.folders);
    }

    fn read_prices(&mut self, graph: &Graph) {
        for (day, row) in (graph.contributions.iter())
            .flat_map(|day| day.clients.iter().map(|client| (day.date, client)))
        {
            let kind = row.cost_provenance.as_ref().map(|from| from.kind.as_str());
            let price = Price::read(kind);
            let key = (day, row.client.tool, self.name(&row.model_id));
            self.prices
                .entry(key)
                .and_modify(|known| {
                    if *known != price {
                        *known = Price::Mixed;
                    }
                })
                .or_insert(price);
        }
    }
}

/// The days that a look has read, for the next one if it couldn't read all of them.
struct Progress {
    zone: String,
    tools: BTreeSet<Tool>,
    since: Instant,
    /// How many days the scanner could read in one go.
    block: usize,
    found: Found,
}

/// How the archive runs the scanner. Every read leaves out what the archive adds.
struct Scan<'a, C> {
    config: &'a Config,
    zone: &'a str,
    cancelled: &'a C,
    /// Whether something else waits for the look, which then stops between two blocks of days.
    waiting: &'a dyn Fn() -> bool,
    prepared: Option<&'a PreparedWindows>,
}

/// Raw finest-group windows already read for the paired model reports. Fold those models and
/// update retained usage independently, using only the original live rows for the archive.
pub(super) struct PreparedWindows {
    day: NaiveDate,
    clients: String,
    batch: WindowBatch<Report>,
    live_graph: Option<Graph>,
    prices: super::tokscale_inputs::PriceStamp,
}

impl PreparedWindows {
    fn graph(&self, config: &Config) -> Option<&Graph> {
        self.matches(config)
            .then_some(self.live_graph.as_ref())
            .flatten()
    }

    fn matches(&self, config: &Config) -> bool {
        super::scanner_clients(config, config.cursor_ready()) == self.clients
            && config.tokscale_inputs.reuse_stamp(&config.cache) == Some(self.prices)
    }

    fn read(
        &self,
        config: &Config,
        days: &[NaiveDate],
        totals: bool,
        found: &mut Found,
    ) -> Option<Stopped> {
        if !totals || !self.matches(config) {
            return None;
        }
        let all = self.batch.windows.get("all")?;
        let rows: Vec<_> = days
            .iter()
            .map(|&day| {
                let name = if day == self.day {
                    "today"
                } else if day.succ_opt() == Some(self.day) {
                    "yesterday"
                } else {
                    return None;
                };
                Some((day, self.batch.windows.get(name)?))
            })
            .collect::<Option<_>>()?;
        Some(found.read_windows(Some(all), rows))
    }
}

impl<C: Fn() -> bool> Scan<'_, C> {
    /// Reads these days, and all time by session with `totals`. Nothing is added when it fails.
    fn windows(&self, days: &[NaiveDate], totals: bool, found: &mut Found) -> Stopped {
        if (self.cancelled)() {
            return Err(super::STOPPED);
        }
        #[cfg(test)]
        if (*self.config.kept.hangs.lock().unwrap()).is_some_and(|tool| self.config.tracks(tool)) {
            return Err(super::SCAN_TIMED_OUT);
        }
        #[cfg(test)]
        if (*self.config.kept.slow_from.lock().unwrap()).is_some_and(|most| days.len() > most) {
            return Err(super::STOPPED);
        }
        if let Some(result) = self
            .prepared
            .and_then(|read| read.read(self.config, days, totals, found))
        {
            return result;
        }
        let everything = totals.then(|| format!("{EVERYTHING}::"));
        let windows = super::day_windows(days).chain(
            everything
                .into_iter()
                .flat_map(|window| ["--window".to_owned(), window]),
        );
        let command = report_command(self.config, self.zone, SESSION_WORKSPACE_GROUP, windows);
        let limit = super::SESSION_REPORT_LIMIT;
        let batch: WindowBatch<Report> =
            read_live(self.config, command, limit, read_json, self.cancelled)?
                .map_err(|_| "The scanner returned unreadable session usage.")?;
        let missing = "The scanner did not return all session usage.";
        let all = totals
            .then(|| batch.windows.get(EVERYTHING).ok_or(missing))
            .transpose()?;
        let rows = days
            .iter()
            .enumerate()
            .map(|(i, &day)| Ok((day, batch.windows.get(&format!("d{i}")).ok_or(missing)?)))
            .collect::<Result<Vec<_>, &'static str>>()?;
        found.read_windows(all, rows)
    }

    /// The sessions with usage on these days, or in all time.
    fn sessions(
        &self,
        first: Option<NaiveDate>,
        last: Option<NaiveDate>,
    ) -> Result<SessionReports, &'static str> {
        let bound =
            |name: &str, day: Option<NaiveDate>| day.map(|day| [name.to_owned(), day.to_string()]);
        let bounds = [bound("--since", first), bound("--until", last)];
        let bounds = bounds.into_iter().flatten().flatten();
        let command = report_command(self.config, self.zone, super::SESSION_GROUP, bounds);
        let limit = super::SESSION_REPORT_LIMIT;
        let report: SessionReports =
            read_live(self.config, command, limit, read_json, self.cancelled)?
                .map_err(|_| super::UNREADABLE_OUTPUT)?;
        if report.partial() {
            return Err("The scanner did not return complete session usage.");
        }
        Ok(report)
    }

    fn graph(&self, from: Option<(NaiveDate, NaiveDate)>) -> Result<Graph, &'static str> {
        let mut command = graph_command(self.config, self.zone);
        if let Some((first, last)) = from {
            let days = [first.to_string(), last.to_string()];
            command.args(["--since", &days[0], "--until", &days[1]]);
        }
        let limit = super::REPORT_LIMIT;
        let graph: Graph = read_live(self.config, command, limit, read_bytes, self.cancelled)?
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("The scanner returned an unreadable usage graph.")?;
        if graph.partial() {
            return Err("The scanner did not return a complete usage graph.");
        }
        Ok(graph)
    }

    /// The same for only these tools.
    fn only(&self, tools: &BTreeSet<Tool>) -> Config {
        let mut config = self.config.clone();
        config.untracked = (Tool::ALL.into_iter())
            .filter(|tool| !tools.contains(tool))
            .collect();
        config
    }
}

/// The tools a scan with these settings reads.
fn scanned(config: &Config) -> BTreeSet<Tool> {
    let cursor = config.cursor_ready();
    (Tool::ALL.into_iter())
        .filter(|&tool| cursor || tool != Tool::Cursor)
        .filter(|&tool| config.antigravity_cache_ready || tool != Tool::Antigravity)
        .filter(|&tool| config.tracks(tool))
        .collect()
}

/// The folder of a tool that can change to one with other sessions.
/// The sessions that count with these settings.
struct Current(HashMap<Tool, Option<Arc<str>>>);

impl Current {
    fn read(config: &Config) -> Self {
        let sources = config.history_sources();
        Self(
            [
                (Tool::Cursor, sources.cursor),
                (Tool::Antigravity, sources.antigravity),
                (Tool::Amp, sources.amp),
            ]
            .map(|(tool, source)| (tool, source.map(Arc::from)))
            .into(),
        )
    }

    fn has(&self, tool: Tool, kept: &Kept) -> bool {
        match self.0.get(&tool) {
            Some(source) => source.is_some() && *source == kept.source,
            None => true,
        }
    }
}

impl Archive {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Reads the file, or stops using it when deleted usage isn't kept.
    pub(super) fn open(&self, config: &Config) {
        let mut state = self.start_over();
        if config.preserve_deleted {
            state.open(config);
        }
    }

    /// Forgets everything until it is opened again. For the time before the file is deleted.
    pub(super) fn close(&self) {
        drop(self.start_over());
    }

    fn start_over(&self) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        self.run.fetch_add(1, Ordering::Relaxed);
        *state = State::default();
        *self.lock_folders() = None;
        state
    }

    fn lock_folders(&self) -> MutexGuard<'_, Option<(Instant, Sources)>> {
        let folders = self.folders.lock();
        folders.unwrap_or_else(|error| error.into_inner())
    }

    /// Whether the saved usage counts. A file that couldn't be read is tried again.
    fn is_ready(&self, config: &Config) -> bool {
        let mut state = self.lock();
        if state.failed == Some(UNREADABLE) {
            state.open(config);
        }
        state.open
    }

    /// Why the saved usage doesn't count, although it should.
    pub(super) fn notice(&self) -> Option<&'static str> {
        self.lock().failed
    }

    /// Notices that another running app cleared the usage or saved it again after that.
    fn heed_others(&self, root: &Path) {
        let (revision, stamp) = {
            let state = self.lock();
            if !state.open || state.revision.is_nil() {
                return;
            }
            (state.revision, state.stamp)
        };
        let Ok(now) = written(root) else { return };
        if now == stamp {
            return;
        }
        let saved = now.map(|_| load(&root.join(FILE))).transpose();
        let mut state = self.lock();
        // A look can have saved it in the meantime.
        if state.revision != revision || state.stamp != stamp {
            return;
        }
        match saved {
            Ok(Some(saved)) => {
                if saved.revision != revision {
                    state.take(saved);
                }
                state.stamp = now;
            }
            Ok(None) => {
                *state = State {
                    open: true,
                    ..Default::default()
                }
            }
            Err(_) => (),
        }
    }

    /// Saves the usage of the sessions as the logs have it now. It stops with `PAUSED` between
    /// two blocks of days while something is `waiting`, and the next one goes on from there.
    pub(super) fn update(
        &self,
        config: &Config,
        zone: &str,
        cancelled: impl Fn() -> bool,
        waiting: impl Fn() -> bool,
        prepared: Option<&PreparedWindows>,
    ) -> Stopped {
        let scan = Scan {
            config,
            zone,
            cancelled: &cancelled,
            waiting: &waiting,
            prepared,
        };
        if !self.is_ready(config) {
            let failed = self.notice().filter(|failed| *failed == UNREADABLE);
            return failed.map_or(Ok(()), Err);
        }
        let looking = self.looking.lock();
        let _looking = looking.unwrap_or_else(|error| error.into_inner());
        self.look(&scan, Local::now().date_naive())
    }

    /// Looks at the logs with a copy of the state, which the reports use until it is done. Only
    /// for the holder of `looking`.
    fn look(&self, scan: &Scan<'_, impl Fn() -> bool>, today: NaiveDate) -> Stopped {
        let (mut next, run) = {
            let state = self.lock();
            (state.clone(), self.run.load(Ordering::Relaxed))
        };
        if !next.open {
            return Ok(());
        }
        let current = || self.run.load(Ordering::Relaxed) == run;
        let result = next.look(scan, today, &self.progress, &current);
        let mut state = self.lock();
        if !current() {
            return Err(super::STOPPED);
        }
        *state = next;
        *self.lock_folders() = None;
        result
    }

    /// Completes a report that the scanner returned for these arguments.
    fn complete<T: Completed>(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        request: &Request,
        report: &mut T,
    ) -> Stopped {
        if report.partial() {
            return Ok(());
        }
        let additions = self.additions(scan, request, report.seen(), None)?;
        if !additions.is_empty() {
            report.add(additions);
        }
        Ok(())
    }

    fn additions(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        request: &Request,
        seen: Option<Seen<'_>>,
        target: Option<Tool>,
    ) -> Result<Vec<Addition>, &'static str> {
        self.heed_others(&scan.config.state_root());
        let mut tools = scanned(scan.config);
        if let Some(target) = target {
            tools.retain(|tool| *tool == target);
        }
        let current = Current::read(scan.config);
        // A session that is missing can also have moved to another day, so look once.
        let missing = |state: &State| {
            (seen.as_ref()).is_some_and(|seen| {
                state
                    .missing(request, seen, &tools, &current)
                    .next()
                    .is_some()
            })
        };
        let (must, may) = {
            let mut state = self.lock();
            if !state.open {
                return Ok(Vec::new());
            }
            if let Some(seen) = &seen {
                self.note(&mut state, seen);
            }
            // A graph names no sessions, so the first one of a run needs a look too.
            let new = request.graph && state.looked_at.is_none() && !state.sessions.is_empty();
            let in_vain = (state.in_vain_at).is_some_and(|at| at.elapsed() < LOOK_AGAIN);
            let must = new || (!state.leaving.is_empty() && state.not_read < LAST_READS);
            (must && !in_vain, !in_vain && missing(&state))
        };
        if must || may {
            // Without the answer of a look that is under way, what is missing counts from here.
            let looking = match self.looking.try_lock() {
                Err(std::sync::TryLockError::WouldBlock) if must => {
                    let looking = self.looking.lock();
                    Some(looking.unwrap_or_else(|error| error.into_inner()))
                }
                Err(std::sync::TryLockError::WouldBlock) => None,
                Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
                Ok(looking) => Some(looking),
            };
            if looking.is_some() {
                let looked = self.look(scan, Local::now().date_naive());
                let mut state = self.lock();
                let failed = looked.is_err() || missing(&state);
                state.in_vain_at = failed.then(Instant::now);
                drop(state);
                if (scan.cancelled)() {
                    return looked.and(Err(super::STOPPED));
                }
            }
        }
        if request.graph {
            self.check_return(scan, request, &tools)?;
        }
        let mut state = self.lock();
        if let Some(seen) = &seen {
            self.note(&mut state, seen);
            // What has just been looked for and isn't there counts from here too, also for a graph.
            let missing = state.missing(request, seen, &tools, &current);
            let missing: Vec<_> = missing.map(|(tool, id)| (tool, id.to_owned())).collect();
            state.unseen.extend(missing);
        }
        let is_seen = |tool: Tool, id: &str| {
            (seen.as_ref()).is_some_and(|seen| seen.get(&tool).is_some_and(|ids| ids.contains(id)))
        };
        let mut additions = Vec::new();
        for (window, first, last) in &request.windows {
            let mut addition = Addition {
                window: window.clone(),
                ..Default::default()
            };
            for (&tool, sessions) in &state.sessions {
                if target.is_some_and(|target| target != tool) {
                    continue;
                }
                let tracked = scan.config.tracks(tool);
                for (id, kept) in sessions {
                    let counts = if tracked {
                        !id.is_empty()
                            && tools.contains(&tool)
                            && !is_seen(tool, id)
                            && (kept.gone
                                || (!state.unseen.is_empty()
                                    && state.unseen.contains(&(tool, id.clone()))))
                    } else {
                        true
                    };
                    if !counts || !current.has(tool, kept) {
                        continue;
                    }
                    let rows: Vec<_> = (kept.rows.iter())
                        .filter(|row| includes(*first, *last, row.day))
                        .cloned()
                        .collect();
                    if rows.is_empty() {
                        continue;
                    }
                    for key in rows.iter().filter_map(|row| row.workspace.clone()) {
                        if let Some(path) = state.folders.get(&key) {
                            addition.folders.insert(key, path.clone());
                        }
                    }
                    let kept = Kept {
                        rows,
                        ..kept.clone_without_rows()
                    };
                    addition.sessions.push(((tool, id.clone()), kept));
                }
            }
            if !addition.sessions.is_empty() {
                additions.push(addition);
            }
        }
        Ok(additions)
    }

    fn note(&self, state: &mut State, seen: &Seen<'_>) {
        if state.note(seen) {
            // A folder can be back.
            *self.lock_folders() = None;
        }
    }

    /// Asks for the sessions of a graph when a folder or a distribution is back. The graph has
    /// their usage again, but doesn't name them.
    fn check_return(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        request: &Request,
        tools: &BTreeSet<Tool>,
    ) -> Stopped {
        let counts = |state: &State| {
            let sessions = state
                .sessions
                .iter()
                .filter(|(tool, _)| tools.contains(tool));
            let mut gone = (sessions.flat_map(|(_, sessions)| sessions.values()))
                .filter(|kept| kept.gone)
                .flat_map(|kept| &kept.rows);
            gone.any(|row| request.has(row.day))
        };
        if !counts(&self.lock()) {
            return Ok(());
        }
        let known = self.lock_folders().clone();
        let known = known.filter(|(at, _)| at.elapsed() < INTERVAL);
        // Not locked meanwhile, since this can take long.
        let (at, now) = known.unwrap_or_else(|| (Instant::now(), Sources::of(scan.config, tools)));
        *self.lock_folders() = Some((at, now.clone()));
        if !self.lock().sources.is_back(&now) {
            return Ok(());
        }
        for (_, first, last) in &request.windows {
            let report = scan.sessions(*first, *last)?;
            let mut state = self.lock();
            self.note(&mut state, &report.seen());
        }
        Ok(())
    }
}

impl Kept {
    fn clone_without_rows(&self) -> Self {
        Self {
            first_ms: self.first_ms,
            last_ms: self.last_ms,
            parent: self.parent.clone(),
            source: self.source.clone(),
            wsl: self.wsl,
            gone: self.gone,
            rows: Vec::new(),
        }
    }

    fn models(&self) -> BTreeMap<Arc<str>, Used> {
        let mut models = BTreeMap::<_, Used>::new();
        for row in &self.rows {
            models
                .entry(row.model.clone())
                .or_default()
                .add(&Used::of(row));
        }
        models
    }

    /// Whether the days have the same tokens as the whole session.
    fn adds_up(&self, totals: &BTreeMap<Arc<str>, Used>) -> bool {
        let models = self.models();
        let used = |models: &BTreeMap<Arc<str>, Used>| -> BTreeMap<Arc<str>, Tokens> {
            (models.iter())
                .filter(|(_, used)| used.tokens.total() > 0)
                .map(|(model, used)| (model.clone(), used.tokens))
                .collect()
        };
        used(&models) == used(totals)
    }

    /// Makes the rows add up to the whole session. What no day has is usage without a time.
    fn settle(&mut self, totals: &BTreeMap<Arc<str>, Used>) {
        self.rows
            .retain(|row| row.day.is_some() && totals.contains_key(&row.model));
        let project =
            (self.rows.iter().max_by_key(|row| row.day)).and_then(|row| row.workspace.clone());
        let known = self.models();
        for (model, total) in totals {
            let sum = known.get(model).copied().unwrap_or_default();
            if let Some(rest) = less(total.tokens, sum.tokens) {
                if rest.total() > 0 {
                    self.rows.push(Row {
                        day: None,
                        workspace: project.clone(),
                        model: model.clone(),
                        tokens: rest,
                        cost: (total.cost - sum.cost).max(0.0),
                        price: Price::Unknown,
                        messages: total.messages.saturating_sub(sum.messages),
                    });
                }
            } else {
                // The days have more than the session, so only its total is sure.
                let newest = (self.rows.iter().filter(|row| row.model == *model))
                    .max_by_key(|row| row.day)
                    .cloned();
                self.rows.retain(|row| row.model != *model);
                if let Some(newest) = newest {
                    self.rows.push(Row {
                        tokens: total.tokens,
                        cost: total.cost,
                        messages: total.messages,
                        ..newest
                    });
                }
            }
        }
    }

    /// Takes over the cost of the whole session. New prices change it on every day.
    fn price(&mut self, totals: &BTreeMap<Arc<str>, Used>) {
        for (model, total) in totals {
            let rows = || self.rows.iter().filter(|row| row.model == *model);
            let cost: f64 = rows().map(|row| row.cost).sum();
            if (cost - total.cost).abs() <= 1e-9 * cost.abs().max(total.cost.abs()) {
                continue;
            }
            let tokens: f64 = rows().map(|row| row.tokens.total() as f64).sum();
            for row in self.rows.iter_mut().filter(|row| row.model == *model) {
                row.cost = if cost > 0.0 {
                    row.cost * (total.cost / cost)
                } else if tokens > 0.0 {
                    total.cost * (row.tokens.total() as f64 / tokens)
                } else {
                    0.0
                };
                if row.cost == 0.0 {
                    row.price = Price::Unknown;
                }
            }
        }
    }
}

fn less(from: Tokens, part: Tokens) -> Option<Tokens> {
    Some(Tokens {
        input: from.input.checked_sub(part.input)?,
        output: from.output.checked_sub(part.output)?,
        cache_read: from.cache_read.checked_sub(part.cache_read)?,
        cache_write: from.cache_write.checked_sub(part.cache_write)?,
        reasoning: from.reasoning.checked_sub(part.reasoning)?,
    })
}

/// A project's part of a day and a model.
type Place = (Option<NaiveDate>, Arc<str>, Option<Arc<str>>);

/// What a session that has a log now has more than at the last look.
struct Gained {
    id: String,
    parent: Option<String>,
    first_ms: Option<i64>,
    /// When it began as far as the last look knew, or nothing for a new session.
    before_ms: Option<Option<i64>>,
    more: BTreeMap<Place, Tokens>,
}

impl Gained {
    fn read(id: &str, before: Option<&Kept>, now: &Kept) -> Option<Self> {
        let mut more = BTreeMap::<Place, Tokens>::new();
        let place = |row: &Row| (row.day, row.model.clone(), row.workspace.clone());
        for row in &now.rows {
            let _ = more.entry(place(row)).or_default().add(row.tokens);
        }
        for row in before.into_iter().flat_map(|kept| &kept.rows) {
            if let Some(more) = more.get_mut(&place(row)) {
                let _ = take(more, row.tokens);
            }
        }
        more.retain(|_, tokens| tokens.total() > 0);
        (!more.is_empty()).then(|| Self {
            id: id.to_owned(),
            parent: now.parent.clone(),
            first_ms: now.first_ms,
            before_ms: before.map(|before| before.first_ms),
            more,
        })
    }

    /// Whether it can have got the messages of a deleted session. A copy keeps their times, so it
    /// begins with them now and didn't before.
    fn can_have(&self, deleted: &Kept) -> bool {
        match (deleted.first_ms, self.first_ms, self.before_ms) {
            (Some(first), Some(now), Some(Some(before))) => now <= first && now < before,
            (Some(first), Some(now), None) => now <= first,
            // Without times, only a session that the last look didn't have is a sign of a copy.
            (_, _, before) => before.is_none(),
        }
    }

    /// What is left of a deleted session and of the gains without the usage that both have. When
    /// one of them is a fork of the other, it can have only the first part. Any other session has
    /// to have all of it. `begun` are the sessions that already had a log and still have one.
    fn without(
        &self,
        id: &str,
        deleted: &Kept,
        begun: &[(String, i64)],
    ) -> Option<(Vec<Row>, BTreeMap<Place, Tokens>)> {
        let related =
            self.parent.as_deref() == Some(id) || deleted.parent.as_ref() == Some(&self.id);
        // A fork begins with the same message as its origin, also when it doesn't name it.
        let same_start = self.first_ms.is_some() && self.first_ms == deleted.first_ms;
        if !same_start && !self.can_have(deleted) {
            return None;
        }
        // Two forks have only the messages of their origin in common, and those count there.
        let siblings = deleted.parent.is_some() && deleted.parent == self.parent;
        let counts_elsewhere = (begun.iter())
            .any(|(other, first)| *other != self.id && Some(*first) == deleted.first_ms);
        if !related && ((siblings && same_start) || counts_elsewhere) {
            return None;
        }
        let nameless = self.parent.is_none() && deleted.parent.is_none();
        let partly = same_start && (related || nameless);
        let mut more = self.more.clone();
        let mut rows = deleted.rows.clone();
        rows.sort_by_key(|row| (row.day.is_none(), row.day));
        let mut last = None;
        for row in &mut rows {
            if last.is_some_and(|day| day != row.day) {
                break;
            }
            for ((day, model, project), more) in &mut more {
                if *day == row.day && *model == row.model && (related || *project == row.workspace)
                {
                    row.leave_out(take(more, row.tokens));
                }
            }
            if row.tokens.total() > 0 {
                if !partly {
                    return None;
                }
                last = Some(row.day);
            }
        }
        if rows.iter().all(|row| row.tokens.total() == 0) {
            rows.clear();
        }
        rows.retain(|row| row.tokens.total() > 0 || row.cost > 0.0);
        (rows != deleted.rows).then_some((rows, more))
    }
}

/// Takes up to `wanted` out of some usage and returns how much there was.
fn take(from: &mut Tokens, wanted: Tokens) -> Tokens {
    let part = |from: &mut u64, wanted: u64| {
        let part = wanted.min(*from);
        *from -= part;
        part
    };
    Tokens {
        input: part(&mut from.input, wanted.input),
        output: part(&mut from.output, wanted.output),
        cache_read: part(&mut from.cache_read, wanted.cache_read),
        cache_write: part(&mut from.cache_write, wanted.cache_write),
        reasoning: part(&mut from.reasoning, wanted.reasoning),
    }
}

impl State {
    fn open(&mut self, config: &Config) {
        let root = config.state_root();
        let path = root.join(FILE);
        let stamp = written(&root).ok().flatten();
        self.failed = None;
        let saved = match load(&path) {
            Ok(saved) => saved,
            Err(error) => match error.kind() {
                io::ErrorKind::NotFound => Saved::default(),
                io::ErrorKind::InvalidData if profile_json::set_aside(&path).is_ok() => {
                    Saved::default()
                }
                // It stays as it is.
                io::ErrorKind::Unsupported => {
                    self.failed = Some(NEWER);
                    return;
                }
                _ => {
                    self.failed = Some(UNREADABLE);
                    return;
                }
            },
        };
        self.stamp = stamp.filter(|_| !saved.revision.is_nil());
        self.take(saved);
        self.open = true;
        self.leaving = (self.tracked.iter().copied())
            .filter(|&tool| !config.tracks(tool))
            .collect();
    }

    fn take(&mut self, saved: Saved) {
        self.revision = saved.revision;
        self.zone = saved.zone;
        self.tracked = saved.tracked;
        self.through = saved.through;
        let names: Vec<Arc<str>> = saved.names.into_iter().map(Arc::from).collect();
        self.folders = (names.iter())
            .filter_map(|name| Some((name.clone(), saved.folders.get(&**name)?.clone())))
            .collect();
        self.sources = saved.sources;
        self.sessions.clear();
        let name = |at: usize| names.get(at).cloned();
        for session in saved.sessions {
            let rows = session.rows.into_iter();
            let kept = Kept {
                first_ms: session.first,
                last_ms: session.last,
                parent: session.parent,
                source: session.source.and_then(name),
                wsl: session.wsl,
                gone: session.gone,
                rows: rows
                    .filter_map(|(day, workspace, model, tokens, cost, price, messages)| {
                        let [input, output, cache_read, cache_write, reasoning] = tokens;
                        Some(Row {
                            day,
                            workspace: workspace.and_then(name),
                            model: name(model)?,
                            tokens: Tokens {
                                input,
                                output,
                                cache_read,
                                cache_write,
                                reasoning,
                            },
                            cost: if cost.is_finite() { cost.max(0.0) } else { 0.0 },
                            price,
                            messages,
                        })
                    })
                    .collect(),
            };
            let sessions = self.sessions.entry(session.tool).or_default();
            sessions.insert(session.id, kept);
        }
    }

    /// Takes over which sessions a report has. They count from their logs. Returns whether a
    /// log is back.
    fn note(&mut self, seen: &Seen<'_>) -> bool {
        let seen_now =
            |(tool, id): &Key| (seen.get(tool)).is_some_and(|ids| ids.contains(id.as_str()));
        self.unseen.retain(|key| !seen_now(key));
        let mut back = false;
        for (tool, ids) in seen {
            for (id, kept) in self.sessions.get_mut(tool).into_iter().flatten() {
                if kept.gone && ids.contains(id.as_str()) {
                    kept.gone = false;
                    back = true;
                }
            }
        }
        back
    }

    /// The sessions that had a log at the last look, but aren't in this report.
    fn missing<'a>(
        &'a self,
        request: &'a Request,
        seen: &'a Seen<'_>,
        tools: &'a BTreeSet<Tool>,
        current: &'a Current,
    ) -> impl Iterator<Item = (Tool, &'a str)> {
        let sessions = self
            .sessions
            .iter()
            .filter(|(tool, _)| tools.contains(tool));
        let sessions =
            sessions.flat_map(|(&tool, all)| all.iter().map(move |(id, kept)| (tool, id, kept)));
        let missing = sessions.filter(move |(tool, id, kept)| {
            !kept.gone
                && !id.is_empty()
                && !(seen.get(tool)).is_some_and(|ids| ids.contains(id.as_str()))
                && current.has(*tool, kept)
                && kept.rows.iter().any(|row| request.has(row.day))
        });
        missing.map(|(tool, id, _)| (tool, id.as_str()))
    }

    /// Reads the logs and replaces what is saved of every session that they have.
    fn look(
        &mut self,
        scan: &Scan<'_, impl Fn() -> bool>,
        today: NaiveDate,
        progress: &Mutex<Option<Progress>>,
        current: &dyn Fn() -> bool,
    ) -> Stopped {
        if !self.leaving.is_empty() && self.not_read < LAST_READS {
            let config = scan.only(&self.leaving);
            let last = Scan {
                config: &config,
                ..*scan
            };
            let read = scanned(&config);
            // The other tools still have to be read since then.
            let (zone, through) = (self.zone.clone(), self.through);
            match self.look_at(&last, &read, today, progress, false) {
                Ok(()) => {
                    (self.zone, self.through) = (zone, through);
                    self.leaving.clear();
                }
                Err(error) if (scan.cancelled)() || error == PAUSED => return Err(error),
                // It is tried again, also by the next run. Until then, what was saved counts.
                Err(_) => self.not_read += 1,
            }
        }
        let tools = scanned(scan.config);
        match self.look_at(scan, &tools, today, progress, false) {
            Err(error @ super::SCAN_TIMED_OUT) if tools.len() > 1 => {
                self.look_at_each(scan, &tools, today)?;
                // What the others used is safe, and the whole look is tried again.
                let _ = self.save(&scan.config.state_root(), current);
                return Err(error);
            }
            result => result?,
        }
        self.tracked = &tools | &self.leaving;
        self.looked_at = Some(Instant::now());
        self.save(&scan.config.state_root(), current)
            .map_err(|_| SAVE_ERROR)
    }

    /// Saves what each tool used when one that hangs stops the whole look. Which logs are gone
    /// takes all tools, because a session can move to another one.
    fn look_at_each(
        &mut self,
        scan: &Scan<'_, impl Fn() -> bool>,
        tools: &BTreeSet<Tool>,
        today: NaiveDate,
    ) -> Stopped {
        let (zone, through) = (self.zone.clone(), self.through);
        let mut hung = 0;
        for &tool in tools {
            let one = BTreeSet::from([tool]);
            let config = scan.only(&one);
            let scan = Scan {
                config: &config,
                waiting: &|| false,
                ..*scan
            };
            let result = self.look_at(&scan, &one, today, &Mutex::default(), true);
            // Every tool still has to be read since then.
            (self.zone, self.through) = (zone.clone(), through);
            if let Err(error) = result {
                hung += usize::from(error == super::SCAN_TIMED_OUT);
                // On a computer that is too slow for all of them, it doesn't go on for minutes.
                if (scan.cancelled)() || hung == 3 {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// Looks at some tools. Nothing changes when it fails.
    fn look_at(
        &mut self,
        scan: &Scan<'_, impl Fn() -> bool>,
        tools: &BTreeSet<Tool>,
        today: NaiveDate,
        progress: &Mutex<Option<Progress>>,
        alone: bool,
    ) -> Stopped {
        if tools.is_empty() {
            return Ok(());
        }
        let whole = self.zone != scan.zone;
        let since = (self.through)
            .filter(|through| !whole && *through <= today && (today - *through).num_days() < 62);
        let recent: Vec<_> = since.map_or_else(
            || vec![today],
            |first| first.iter_days().take_while(|day| *day <= today).collect(),
        );
        let mut found = Found::default();
        for (_, kept) in self.sessions.values().flatten() {
            let names = kept.rows.iter().map(|row| row.model.clone());
            found.names.extend(names);
        }
        scan.windows(&recent, true, &mut found)?;

        let known = |(tool, id): &Key| self.sessions.get(tool).and_then(|all| all.get(id));
        let mut live = BTreeMap::<Key, Kept>::new();
        let mut wide = BTreeSet::new();
        for (key, (kept, totals)) in &found.totals {
            let mut kept = kept.clone();
            kept.rows = found.rows.get(key).cloned().unwrap_or_default();
            if !kept.adds_up(totals) {
                let old = known(key).into_iter().flat_map(|old| &old.rows);
                let read = |day: NaiveDate| found.days.contains(&day);
                let old = old.filter(|row| !whole && !row.day.is_some_and(read));
                kept.rows.extend(old.cloned());
            }
            if !kept.adds_up(totals) || self.rough.contains(key) {
                wide.insert(key.clone());
            }
            live.insert(key.clone(), kept);
        }
        let current = Current::read(scan.config);
        let missing: Vec<Key> = (self.sessions.iter())
            .filter(|(tool, _)| !alone && tools.contains(tool))
            .flat_map(|(&tool, sessions)| {
                let current = &current;
                let known = sessions.iter();
                let known = known.filter(move |(_, kept)| !kept.gone && current.has(tool, kept));
                known.map(move |(id, _)| (tool, id.clone()))
            })
            .filter(|key| !live.contains_key(key))
            .collect();
        let mut rough = BTreeSet::new();
        let mut read_all_at = self.read_all_at;
        if !wide.is_empty() {
            let again = read_all_at.is_none_or(|at| at.elapsed() >= READ_ALL_AGAIN);
            let new = wide.iter().any(|key| known(key).is_none());
            if again || whole || !missing.is_empty() || new {
                read_all(scan, &wide, &mut live, &mut found, progress)?;
                read_all_at = Some(Instant::now());
            } else {
                rough = wide;
            }
        }
        for (key, kept) in &mut live {
            let totals = &found.totals[key].1;
            if !kept.adds_up(totals) {
                kept.settle(totals);
            }
            kept.price(totals);
            kept.source = current.0.get(&key.0).cloned().flatten();
        }
        self.price(scan, &mut live, &mut found, &recent)?;
        let in_wsl = self.in_wsl(scan, &live);
        for (key, kept) in &mut live {
            kept.wsl = (in_wsl.get(key).copied()).or(known(key).and_then(|old| old.wsl));
        }
        if (scan.cancelled)() {
            return Err(super::STOPPED);
        }

        let mut gained = Vec::new();
        if !missing.is_empty() {
            for (key, kept) in &live {
                let more = Gained::read(&key.1, known(key), kept);
                gained.extend(more.map(|more| (key.0, more)));
            }
        }
        let claimed = Claimed::read(scan.config);
        let elsewhere = |id: &str| live.keys().any(|(_, other)| other == id);
        let mut begun = BTreeMap::<Tool, Vec<_>>::new();
        for (key, kept) in live.iter().filter(|(key, _)| known(key).is_some()) {
            let start = kept.first_ms.map(|first| (key.1.clone(), first));
            begun.entry(key.0).or_default().extend(start);
        }
        let sources = Sources::of(scan.config, tools);
        let antigravity_forks = if self.sources.away(&sources, Tool::Antigravity) {
            Vec::new()
        } else if tools.contains(&Tool::Antigravity) {
            self.antigravity_fork_rows(scan, &missing, &live)
        } else {
            Vec::new()
        };
        if (scan.cancelled)() {
            return Err(super::STOPPED);
        }
        // From here on nothing can fail any more.
        for (tool, id) in missing {
            let superseded = id.len() >= 16 && elsewhere(&id);
            let Some(sessions) = self.sessions.get_mut(&tool) else {
                continue;
            };
            let Some(kept) = sessions.get_mut(&id) else {
                continue;
            };
            if id.is_empty()
                || superseded
                || claimed.has(tool, &id, &live)
                || self.sources.taken_out(&sources, tool, kept)
            {
                sessions.remove(&id);
                continue;
            }
            kept.gone = true;
            // Its log can still be there, so no other session took over its messages.
            if tool == Tool::Antigravity || self.sources.away(&sources, tool) {
                continue;
            }
            // One other log can have a copy of these messages, which counts there from now on.
            let copies = gained.iter_mut().filter(|(other, _)| *other == tool);
            let copies = copies.filter_map(|(_, gained)| {
                let begun = begun.get(&tool).map_or(&[][..], Vec::as_slice);
                let (rows, more) = gained.without(&id, kept, begun)?;
                let left: u128 = rows.iter().map(|row| u128::from(row.tokens.total())).sum();
                Some((left, rows, more, gained))
            });
            if let Some((_, rows, more, gained)) = copies.min_by_key(|(left, ..)| *left) {
                (kept.rows, gained.more) = (rows, more);
                if kept.rows.is_empty() {
                    sessions.remove(&id);
                }
            }
        }
        if let Some(sessions) = self.sessions.get_mut(&Tool::Antigravity) {
            for (id, rows) in antigravity_forks {
                if let Some(kept) = sessions.get_mut(&id).filter(|kept| kept.gone) {
                    kept.rows = rows;
                    if kept.rows.is_empty() {
                        sessions.remove(&id);
                    }
                }
            }
        }
        for ((tool, id), kept) in live {
            self.sessions.entry(tool).or_default().insert(id, kept);
        }
        self.sessions.retain(|_, sessions| !sessions.is_empty());
        self.folders.append(&mut found.folders);
        self.sources.update(sources);
        (self.rough, self.read_all_at) = (rough, read_all_at);
        self.unseen.clear();
        self.zone = scan.zone.to_owned();
        self.through = Some(today);
        Ok(())
    }

    fn antigravity_fork_rows(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        missing: &[Key],
        live: &BTreeMap<Key, Kept>,
    ) -> Vec<(String, Vec<Row>)> {
        let tool = Tool::Antigravity;
        let Some(saved) = self.sessions.get(&tool) else {
            return Vec::new();
        };
        let live: BTreeMap<_, _> = live
            .iter()
            .filter(|((client, _), _)| *client == tool)
            .map(|((_, id), session)| (id.as_str(), session))
            .collect();
        let missing: BTreeSet<_> = missing
            .iter()
            .filter(|(client, _)| *client == tool)
            .map(|(_, id)| id.as_str())
            .collect();
        if live.is_empty() {
            return Vec::new();
        }
        let archived: Vec<_> = saved
            .iter()
            .filter(|(id, old)| {
                !live.contains_key(id.as_str()) && (old.gone || missing.contains(id.as_str()))
            })
            .collect();
        if archived.is_empty() {
            return Vec::new();
        }
        let archived_ids: Vec<_> = archived.iter().map(|(id, _)| id.as_str()).collect();
        let live_ids: Vec<_> = live.keys().copied().collect();
        let matches = crate::transcripts::archive_fork_candidates(
            scan.config,
            &archived_ids,
            &live_ids,
            scan.cancelled,
        );
        archived
            .into_iter()
            .filter_map(|(id, old)| {
                let remaining = matches
                    .get(id.as_str())?
                    .iter()
                    .filter_map(|id| old.without_covered_days(live.get(id)?))
                    .min_by_key(|rows| {
                        rows.iter()
                            .map(|row| u128::from(row.tokens.total()))
                            .sum::<u128>()
                    })?;
                Some((id.clone(), remaining))
            })
            .collect()
    }

    /// Which of these sessions only WSL has a log of. Only those that nothing is known about yet
    /// have to be looked for.
    fn in_wsl(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        live: &BTreeMap<Key, Kept>,
    ) -> BTreeMap<Key, bool> {
        let known = |(tool, id): &Key| self.sessions.get(tool)?.get(id)?.wsl;
        let new: Vec<_> = (live.iter())
            .filter(|(key, _)| !key.1.is_empty() && known(key).is_none())
            .collect();
        let used = cfg!(test) || !scan.config.wsl_sources.mounted().is_empty();
        if !scan.config.scan_wsl || !used || new.is_empty() {
            return new
                .into_iter()
                .map(|(key, _)| (key.clone(), false))
                .collect();
        }
        let mut config = scan.config.clone();
        config.scan_wsl = false;
        let windows = Scan {
            config: &config,
            ..*scan
        };
        let first = new
            .iter()
            .flat_map(|(_, kept)| kept.rows.iter().map(|row| row.day));
        // Nothing comes before a missing day.
        let Ok(report) = windows.sessions(first.min().flatten(), None) else {
            return BTreeMap::new();
        };
        let seen = report.seen();
        let here = |(tool, id): &Key| (seen.get(tool)).is_some_and(|ids| ids.contains(&**id));
        (new.into_iter().map(|(key, _)| (key.clone(), !here(key)))).collect()
    }

    /// Notes where the prices of new usage came from.
    fn price(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        live: &mut BTreeMap<Key, Kept>,
        found: &mut Found,
        recent: &[NaiveDate],
    ) -> Stopped {
        let known = |key: &Key, row: &Row| {
            let old = self.sessions.get(&key.0)?.get(&key.1)?;
            let same = |old: &&Row| {
                old.day == row.day && old.model == row.model && old.workspace == row.workspace
            };
            old.rows.iter().find(same)
        };
        let dated = |found: &Found, key: &Key, row: &Row| {
            let price = (row.day, key.0, row.model.clone());
            let (Some(day), tool, model) = price else {
                return None;
            };
            found.prices.get(&(day, tool, model)).copied()
        };
        let mut open = false;
        for (key, kept) in live.iter_mut() {
            for row in &mut kept.rows {
                let old = known(key, row)
                    .filter(|old| old.tokens == row.tokens && (old.cost > 0.0) == (row.cost > 0.0));
                match dated(found, key, row).or(old.map(|old| old.price)) {
                    Some(price) => row.price = price,
                    None => open |= row.day.is_some_and(|day| recent.contains(&day)),
                }
            }
        }
        if open {
            let range = recent.first().copied().zip(recent.last().copied());
            let graph = scan.graph(range)?;
            found.read_prices(&graph);
        }
        for (key, kept) in live {
            for row in &mut kept.rows {
                if let Some(price) = dated(found, key, row) {
                    row.price = price;
                }
                // The scanner had no prices this time, which says nothing about the known cost.
                if row.cost == 0.0
                    && row.price == Price::Unknown
                    && let Some(old) = known(key, row)
                    && old.cost > 0.0
                    && less(row.tokens, old.tokens).is_some()
                {
                    (row.cost, row.price) = (old.cost, old.price);
                }
            }
        }
        Ok(())
    }

    fn save(&mut self, root: &Path, current: &dyn Fn() -> bool) -> io::Result<()> {
        self.save_within(root, FILE_LIMIT, current)
    }

    /// Writes the file, unless a clear made this look out of date.
    fn save_within(
        &mut self,
        root: &Path,
        limit: u64,
        current: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let reached = root.is_dir();
        std::fs::create_dir_all(root)?;
        let _lock = history::lock(root)?;
        if !current() {
            return Ok(());
        }
        let result = self.write(root, limit, reached);
        self.stamp = written(root).ok().flatten();
        result
    }

    /// `reached` tells whether the folder was there before.
    fn write(&mut self, root: &Path, limit: u64, reached: bool) -> io::Result<()> {
        let path = root.join(FILE);
        match load(&path) {
            // Another running app saved more. What it has is as new as this.
            Ok(saved) if saved.revision != self.revision => {
                self.take(saved);
                return Ok(());
            }
            Ok(saved) if self.is(&saved) => return Ok(()),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Another running app cleared it, so only what the logs have is left.
                if reached && !self.revision.is_nil() {
                    let tracked = &self.tracked;
                    self.sessions.retain(|tool, _| tracked.contains(tool));
                    for sessions in self.sessions.values_mut() {
                        sessions.retain(|_, kept| !kept.gone);
                    }
                    self.sessions.retain(|_, sessions| !sessions.is_empty());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                profile_json::set_aside(&path)?;
            }
            Err(error) => return Err(error),
        }
        let mut most = usize::MAX;
        loop {
            let mut saved = self.saved(uuid::Uuid::new_v4());
            if saved.sessions.len() > most {
                saved
                    .sessions
                    .sort_by_key(|session| std::cmp::Reverse(session.last));
                saved.sessions.truncate(most);
            }
            let bytes = serde_json::to_vec(&saved)?;
            if bytes.len() as u64 <= limit {
                profile_json::write_bytes(&path, bytes, FILE_LIMIT)?;
                self.revision = saved.revision;
                return Ok(());
            }
            // The oldest sessions that still have a log can be read from it after a restart.
            if !self.shrink() {
                most = saved.sessions.len() / 4 * 3;
            }
        }
    }

    fn is(&self, saved: &Saved) -> bool {
        let own = self.saved(self.revision);
        serde_json::to_vec(&own).ok() == serde_json::to_vec(saved).ok()
    }

    fn saved(&self, revision: uuid::Uuid) -> Saved {
        let mut names = Vec::new();
        let mut places = HashMap::<Arc<str>, usize>::new();
        let mut name = |name: &Arc<str>| {
            *places.entry(name.clone()).or_insert_with(|| {
                names.push(name.to_string());
                names.len() - 1
            })
        };
        let mut used = BTreeSet::new();
        let mut sessions = Vec::new();
        for (&tool, all) in &self.sessions {
            for (id, kept) in all {
                used.extend(kept.rows.iter().filter_map(|row| row.workspace.clone()));
                sessions.push(SavedSession {
                    tool,
                    id: id.clone(),
                    first: kept.first_ms,
                    last: kept.last_ms,
                    parent: kept.parent.clone(),
                    source: kept.source.as_ref().map(&mut name),
                    wsl: kept.wsl,
                    gone: kept.gone,
                    rows: (kept.rows.iter())
                        .map(|row| {
                            let tokens = row.tokens;
                            (
                                row.day,
                                row.workspace.as_ref().map(&mut name),
                                name(&row.model),
                                [
                                    tokens.input,
                                    tokens.output,
                                    tokens.cache_read,
                                    tokens.cache_write,
                                    tokens.reasoning,
                                ],
                                row.cost,
                                row.price,
                                row.messages,
                            )
                        })
                        .collect(),
                });
            }
        }
        let folders = (self.folders.iter())
            .filter(|(key, _)| used.contains(*key))
            .map(|(key, path)| (key.to_string(), path.clone()))
            .collect();
        Saved {
            version: VERSION,
            revision,
            zone: self.zone.clone(),
            tracked: self.tracked.clone(),
            through: self.through,
            names,
            folders,
            sources: self.sources.clone(),
            sessions,
        }
    }

    /// Makes room. The oldest usage without a log loses its days first, then it is left out.
    fn shrink(&mut self) -> bool {
        let mut gone: Vec<_> = (self.sessions.iter())
            .flat_map(|(&tool, sessions)| sessions.iter().map(move |(id, kept)| (tool, id, kept)))
            .filter(|(_, _, kept)| kept.gone)
            .map(|(tool, id, kept)| {
                let models: HashSet<_> = kept.rows.iter().map(|row| &row.model).collect();
                let more = kept.rows.len() - models.len();
                (kept.last_ms, more, (tool, id.clone()))
            })
            .collect();
        gone.sort_unstable();
        let many: Vec<_> = gone.iter().filter(|(_, more, _)| *more > 0).collect();
        let fold = many.iter().map(|(_, more, _)| more).sum::<usize>() > gone.len() / 4;
        let chosen: Vec<_> = if fold { many } else { gone.iter().collect() };
        let half = chosen.len().div_ceil(2);
        for (_, _, (tool, id)) in chosen.into_iter().take(half) {
            let Some(sessions) = self.sessions.get_mut(tool) else {
                continue;
            };
            if fold {
                if let Some(kept) = sessions.get_mut(id) {
                    kept.fold();
                }
            } else {
                sessions.remove(id);
            }
        }
        self.sessions.retain(|_, sessions| !sessions.is_empty());
        half > 0
    }
}

impl Kept {
    /// Whole day and model groups can move to a proven fork once its live report covers them.
    /// Keep groups outside that report, such as earlier days during a Today scan.
    fn without_covered_days(&self, fork: &Self) -> Option<Vec<Row>> {
        fn totals(rows: &[Row]) -> Option<BTreeMap<(Option<NaiveDate>, &str), Tokens>> {
            let mut totals = BTreeMap::<_, Tokens>::new();
            for row in rows {
                totals
                    .entry((row.day, row.model.as_ref()))
                    .or_default()
                    .add(row.tokens)
                    .ok()?;
            }
            Some(totals)
        }

        let live = totals(&fork.rows)?;
        let covered: BTreeSet<_> = totals(&self.rows)?
            .into_iter()
            .filter(|(group, expected)| {
                live.get(group)
                    .is_some_and(|actual| actual.checked_sub(*expected).is_some())
            })
            .map(|(group, _)| group)
            .collect();
        (!covered.is_empty()).then(|| {
            self.rows
                .iter()
                .filter(|row| !covered.contains(&(row.day, row.model.as_ref())))
                .cloned()
                .collect()
        })
    }

    /// Puts all usage of a model on the last day.
    fn fold(&mut self) {
        let mut models = BTreeMap::<Arc<str>, Row>::new();
        for row in std::mem::take(&mut self.rows) {
            match models.entry(row.model.clone()) {
                std::collections::btree_map::Entry::Vacant(new) => {
                    new.insert(row);
                }
                std::collections::btree_map::Entry::Occupied(mut sum) => {
                    let sum = sum.get_mut();
                    let _ = sum.tokens.add(row.tokens);
                    sum.cost += row.cost;
                    sum.messages = sum.messages.saturating_add(row.messages);
                    if sum.price != row.price {
                        sum.price = Price::Mixed;
                    }
                    if row.day > sum.day {
                        (sum.day, sum.workspace) = (row.day, row.workspace);
                    }
                }
            }
        }
        self.rows = models.into_values().collect();
    }
}

impl Row {
    fn leave_out(&mut self, tokens: Tokens) {
        let before = self.tokens.total();
        take(&mut self.tokens, tokens);
        if before > 0 {
            self.cost *= self.tokens.total() as f64 / before as f64;
        }
    }
}

/// Reads every day on which these sessions can have been used. Days that take too long together
/// are read in smaller blocks, and what is read stays for the next look.
fn read_all(
    scan: &Scan<'_, impl Fn() -> bool>,
    keys: &BTreeSet<Key>,
    live: &mut BTreeMap<Key, Kept>,
    found: &mut Found,
    progress: &Mutex<Option<Progress>>,
) -> Stopped {
    let tools: BTreeSet<_> = keys.iter().map(|(tool, _)| *tool).collect();
    let config = scan.only(&tools);
    let only = Scan {
        config: &config,
        ..*scan
    };
    let fresh_graph;
    // The graph that the reports just read covers every tool, so also some of them.
    let covered = tools.is_subset(&scanned(scan.config));
    let graph = match scan
        .prepared
        .filter(|_| covered)
        .and_then(|prepared| prepared.graph(scan.config))
    {
        Some(graph) => graph,
        None => {
            fresh_graph = only.graph(None)?;
            &fresh_graph
        }
    };
    found.read_prices(graph);
    let own = tools.clone();
    let mut held = progress.lock().unwrap_or_else(|error| error.into_inner());
    let mut read = (held.take())
        .filter(|held| held.zone == scan.zone && tools.is_subset(&held.tools))
        .filter(|held| held.since.elapsed() < READ_ALL_AGAIN)
        .unwrap_or_else(|| Progress {
            zone: scan.zone.to_owned(),
            tools,
            since: Instant::now(),
            block: MAX_WINDOWS,
            found: Found::default(),
        });
    let days: BTreeSet<_> = (graph.contributions.iter())
        .filter(|day| day.clients.iter().any(|row| own.contains(&row.client.tool)))
        .map(|day| day.date)
        .filter(|day| !found.days.contains(day) && !read.found.days.contains(day))
        .collect();
    let days: Vec<_> = days.into_iter().collect();
    let mut at = 0;
    while at < days.len() {
        let block = &days[at..days.len().min(at + read.block)];
        match only.windows(block, false, &mut read.found) {
            Ok(()) => {
                at += block.len();
                if at < days.len() && (scan.waiting)() {
                    *held = Some(read);
                    return Err(PAUSED);
                }
            }
            Err(_) if block.len() > 1 && !(scan.cancelled)() => {
                read.block = block.len().div_ceil(4)
            }
            Err(error) => {
                *held = Some(read);
                return Err(error);
            }
        }
    }
    let new = |day: &Option<NaiveDate>| day.is_none_or(|day| !found.days.contains(&day));
    for key in keys {
        if let Some(kept) = live.get_mut(key) {
            let earlier = read.found.rows.remove(key).unwrap_or_default();
            kept.rows = found.rows.get(key).cloned().unwrap_or_default();
            kept.rows
                .extend(earlier.into_iter().filter(|row| new(&row.day)));
        }
    }
    found.folders.append(&mut read.found.folders);
    Ok(())
}

/// Claude Code sessions that OpenCode ran. Both tools have them, and the scanner counts one.
struct Claimed {
    lists: Vec<String>,
    wsl: Vec<history::Claim>,
}

impl Claimed {
    fn read(config: &Config) -> Self {
        Self {
            lists: super::opencode_claims::claimed(config),
            wsl: config.wsl_sources.claims(),
        }
    }

    fn has(&self, tool: Tool, id: &str, live: &BTreeMap<Key, Kept>) -> bool {
        let listed = tool == Tool::Claude && self.lists.iter().any(|list| list.contains(id));
        listed
            || self.wsl.iter().any(|claim| {
                let claude = (Tool::Claude, claim.session.claude.clone());
                let opencode = (Tool::OpenCode, claim.session.opencode.clone());
                let (counted, other) = if claim.by_opencode {
                    (opencode, claude)
                } else {
                    (claude, opencode)
                };
                other.0 == tool && other.1 == id && live.contains_key(&counted)
            })
    }
}

/// When the file was written, or nothing when it isn't there. A folder that can't be reached is an
/// error.
fn written(root: &Path) -> io::Result<Option<Stamp>> {
    match root.join(FILE).metadata() {
        Ok(file) => Ok(Some((file.modified()?, file.len()))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => root.read_dir().map(|_| None),
        Err(error) => Err(error),
    }
}

/// `Unsupported` is the error for a file that this version can't use.
fn load(path: &Path) -> io::Result<Saved> {
    #[derive(Deserialize)]
    struct Version {
        version: u8,
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(FILE_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let version: Version = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if version.version != VERSION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

/// Folds the model windows once, leaving the raw batch available for the archive.
pub(super) fn read_paired_models(
    config: &Config,
    calendar: &super::Calendar,
    arguments: impl IntoIterator<Item = String>,
    prices: super::tokscale_inputs::PriceStamp,
    cancelled: &impl Fn() -> bool,
) -> Result<(Vec<u8>, PreparedWindows), &'static str> {
    let zone = &calendar.zone;
    let command = report_command(config, zone, SESSION_WORKSPACE_GROUP, arguments);
    let clients = super::scanner_clients(config, config.cursor_ready());
    let args: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    let request = Request::read(&args).ok_or(super::UNREADABLE_OUTPUT)?;
    let started = Instant::now();
    let waiting = || started.elapsed() >= REPORT_WAIT;
    let batch: WindowBatch<Report> = read_live(
        config,
        command,
        super::SESSION_REPORT_LIMIT,
        read_json,
        cancelled,
    )?
    .map_err(|_| super::UNREADABLE_OUTPUT)?;
    if batch.error.is_some()
        || batch.schema_version != 1
        || batch.windows.values().any(|report| {
            report.group_by != SESSION_WORKSPACE_GROUP || super::complete_history(report).is_err()
        })
    {
        return Err(super::UNREADABLE_OUTPUT);
    }
    if (cancelled)()
        || config.tokscale_inputs.reuse_stamp(&config.cache) != Some(prices)
        || super::scanner_clients(config, config.cursor_ready()) != clients
    {
        return Err(super::STOPPED);
    }

    let mut prepared = PreparedWindows {
        day: calendar.day,
        clients,
        batch,
        live_graph: None,
        prices,
    };
    let additions = if config.kept.is_ready(config) {
        let mut seen = Seen::new();
        for report in prepared.batch.windows.values() {
            report.note(&mut seen);
        }
        let scan = Scan {
            config,
            zone,
            cancelled,
            waiting: &waiting,
            prepared: Some(&prepared),
        };
        config.kept.additions(&scan, &request, Some(seen), None)?
    } else {
        Vec::new()
    };
    let windows: BTreeMap<_, _> = prepared
        .batch
        .windows
        .iter()
        .map(|(name, report)| {
            let addition = additions
                .iter()
                .find(|addition| addition.window.as_ref() == Some(name));
            (name, by_model(&report.entries, addition))
        })
        .collect();
    let folded = serde_json::to_vec(&json!({
        "schemaVersion": prepared.batch.schema_version,
        "windows": windows,
    }))
    .map_err(|_| super::UNREADABLE_OUTPUT)?;
    prepared
        .batch
        .windows
        .retain(|name, _| matches!(name.as_str(), "all" | "today" | "yesterday"));
    Ok((folded, prepared))
}

/// Reads one unbounded graph, keeping its live days available to retention before adding saved usage.
pub(super) fn read_paired_graph(
    config: &Config,
    zone: &str,
    prepared: &mut PreparedWindows,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let started = Instant::now();
    let command = graph_command(config, zone);
    let mut raw = read_live(
        config,
        super::retry_command(&command),
        super::REPORT_LIMIT,
        read_bytes,
        cancelled,
    )?;
    let graph = raw
        .as_ref()
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Graph>(bytes).ok())
        .filter(|graph| !graph.partial())
        .ok_or(super::UNREADABLE_OUTPUT)?;
    if cancelled() || !prepared.matches(config) {
        return Err(super::STOPPED);
    }
    prepared.live_graph = Some(graph);
    complete_raw(
        config,
        &command,
        started,
        &mut raw,
        cancelled,
        Some(prepared),
    )?;
    raw.map_err(|_| super::UNREADABLE_OUTPUT)
}

/// Adds retained usage independently to each consumer's original live report.
pub(super) fn complete_raw<T: Completed>(
    config: &Config,
    command: &std::process::Command,
    started: Instant,
    report: &mut T,
    cancelled: &impl Fn() -> bool,
    prepared: Option<&PreparedWindows>,
) -> Stopped {
    let arguments: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    if let Some(request) = Request::read(&arguments).filter(|_| config.kept.is_ready(config)) {
        let waiting = || started.elapsed() >= REPORT_WAIT;
        let scan = Scan {
            config,
            zone: &request.zone,
            cancelled,
            waiting: &waiting,
            prepared,
        };
        config.kept.complete(&scan, &request, report)?;
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn complete_today_tool(
    config: &Config,
    calendar: &super::Calendar,
    tool: Tool,
    report: &mut Report,
    cancelled: &impl Fn() -> bool,
) -> Stopped {
    if report.partial() || !config.kept.is_ready(config) {
        return Ok(());
    }
    let started = Instant::now();
    let waiting = || started.elapsed() >= REPORT_WAIT;
    let scan = Scan {
        config,
        zone: &calendar.zone,
        cancelled,
        waiting: &waiting,
        prepared: None,
    };
    let day = Some(calendar.day);
    let request = Request {
        zone: calendar.zone.clone(),
        windows: vec![(None, day, day)],
        graph: false,
        by_model: false,
    };
    let mut seen = Seen::new();
    report.note(&mut seen);
    let additions = config
        .kept
        .additions(&scan, &request, Some(seen), Some(tool))?;
    for addition in additions {
        report.add_kept(addition);
    }
    Ok(())
}

/// Runs the scanner and adds the saved usage that the logs don't have any more.
pub(super) fn read_complete<T: super::Output + Completed + Send + 'static>(
    config: &Config,
    command: std::process::Command,
    limit: u64,
    read: impl FnOnce(&mut dyn Read) -> T + Send + 'static,
    cancelled: &impl Fn() -> bool,
) -> Result<T, &'static str> {
    let arguments: Vec<_> = command.get_args().map(ToOwned::to_owned).collect();
    let request = Request::read(&arguments).filter(|_| config.kept.is_ready(config));
    let Some(request) = request else {
        return read_live(config, command, limit, read, cancelled);
    };
    let started = Instant::now();
    let waiting = || started.elapsed() >= REPORT_WAIT;
    let scan = Scan {
        config,
        zone: &request.zone,
        cancelled,
        waiting: &waiting,
        prepared: None,
    };
    if !request.by_model {
        let mut report = read_live(config, command, limit, read, cancelled)?;
        config.kept.complete(&scan, &request, &mut report)?;
        return Ok(report);
    }
    // Only sessions can tell which saved usage is missing in this report.
    let mut command = std::process::Command::new(&config.scanner);
    command.args(arguments.iter().map(|argument| {
        if argument == "client,model" {
            super::SESSION_GROUP.into()
        } else {
            argument.clone()
        }
    }));
    let limit = super::SESSION_REPORT_LIMIT;
    let reports: SessionReports = read_live(config, command, limit, read_json, cancelled)?
        .map_err(|_| super::UNREADABLE_OUTPUT)?;
    let partial = reports.partial();
    let additions = if partial {
        Vec::new()
    } else {
        config
            .kept
            .additions(&scan, &request, Some(reports.seen()), None)?
    };
    let addition = |name: Option<&str>| {
        let mut additions = additions.iter();
        additions.find(|addition| addition.window.as_deref() == name)
    };
    let fold = |rows, name| ModelRows {
        retained_partial: partial,
        ..by_model(rows, addition(name))
    };
    let folded = match &reports.entries {
        Some(rows) => serde_json::to_vec(&fold(rows, None)),
        None => {
            let windows: BTreeMap<_, _> = (reports.windows.iter())
                .map(|(name, report)| (name, fold(&report.entries, Some(name))))
                .collect();
            serde_json::to_vec(&json!({
                "schemaVersion": reports.schema_version, "windows": windows,
            }))
        }
    };
    let folded = folded.map_err(|_| super::UNREADABLE_OUTPUT)?;
    Ok(read(&mut folded.as_slice()))
}

/// Stands for what the scanner finds in the logs.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(super) struct Log {
    tool: Tool,
    id: &'static str,
    day: Option<NaiveDate>,
    project: &'static str,
    model: &'static str,
    tokens: u64,
    cost: f64,
    /// The minute of the day of the first message.
    at: Option<u32>,
    parent: Option<&'static str>,
    wsl: bool,
}

#[cfg(test)]
impl Archive {
    pub(super) fn generated(&self, config: &Config, arguments: &[OsString]) -> Option<Vec<u8>> {
        let logs = self.logs.lock().unwrap();
        let logs: Vec<_> = (logs.as_ref()?.iter())
            .filter(|log| config.tracks(log.tool) && (config.scan_wsl || !log.wsl))
            .collect();
        self.scans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let request = Request::read(arguments).unwrap();
        let group = arguments.windows(2).find(|pair| pair[0] == "--group-by");
        let group = group.map_or("", |pair| pair[1].to_str().unwrap());
        let tokens = |log: &Log| {
            json!({"input": log.tokens, "output": 0, "cacheRead": 0, "cacheWrite": 0,
                "reasoning": 0})
        };
        let report = |first: Option<NaiveDate>, last: Option<NaiveDate>| {
            let logs = logs.iter().filter(|log| match log.day {
                Some(_) => includes(first, last, log.day),
                None => first.is_none() && last.is_none(),
            });
            let mut rows = BTreeMap::<_, Value>::new();
            let mut sessions = BTreeMap::new();
            for log in logs {
                let mut row = tokens(log);
                row["client"] = log.tool.id().into();
                row["model"] = log.model.into();
                row["cost"] = log.cost.into();
                row["messageCount"] = 1.into();
                if group.contains("session") {
                    row["sessionId"] = log.id.into();
                }
                if group.contains("workspace") {
                    row["workspaceKey"] = log.project.into();
                }
                let key = ["client", "sessionId", "workspaceKey", "model"]
                    .map(|name| row[name].to_string());
                match rows.get_mut(&key) {
                    None => drop(rows.insert(key, row)),
                    Some(sum) => {
                        for name in ["input", "messageCount"] {
                            let both = [&sum[name], &row[name]].map(|n| n.as_u64().unwrap());
                            sum[name] = both.iter().sum::<u64>().into();
                        }
                        sum["cost"] = (sum["cost"].as_f64().unwrap() + log.cost).into();
                    }
                }
                let session = sessions.entry((log.tool, log.id)).or_insert_with(|| {
                    json!({"client": log.tool.id(), "sessionId": log.id,
                        "parentSessionId": log.parent, "firstActiveMs": null})
                });
                let first = (log.day.zip(log.at)).map(|(day, minute)| {
                    let time = day.and_hms_opt(minute / 60, minute % 60, 0).unwrap();
                    time.and_utc().timestamp_millis()
                });
                let known = session["firstActiveMs"].as_i64();
                session["firstActiveMs"] = first.into_iter().chain(known).min().into();
            }
            json!({
                "groupBy": group,
                "entries": rows.into_values().collect::<Vec<_>>(),
                "sessions": sessions.into_values().collect::<Vec<_>>(),
            })
        };
        let value = if request.graph {
            let mut days = BTreeMap::<_, Vec<Value>>::new();
            let (_, first, last) = request.windows[0];
            for log in &logs {
                let Some(day) = log.day.filter(|_| includes(first, last, log.day)) else {
                    continue;
                };
                let kind = if log.cost == 0.0 {
                    "unknown"
                } else {
                    "estimated"
                };
                days.entry(day).or_default().push(json!({
                    "client": log.tool.id(), "modelId": log.model, "tokens": tokens(log),
                    "cost": log.cost, "costProvenance": {"kind": kind}, "messages": 1,
                }));
            }
            let days: Vec<_> = (days.into_iter())
                .map(|(day, rows)| json!({"date": day, "clients": rows}))
                .collect();
            json!({"contributions": days})
        } else if let [(None, first, last)] = request.windows[..] {
            report(first, last)
        } else {
            let windows: BTreeMap<_, _> = (request.windows.iter())
                .map(|(name, first, last)| (name.clone().unwrap(), report(*first, *last)))
                .collect();
            json!({"schemaVersion": 1, "windows": windows})
        };
        Some(value.to_string().into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Calendar, ModelReport, project_entries, read_with_sources, scan_lifetime,
        scan_model_trends, scan_recent_models, scan_today,
    };
    use super::*;
    use crate::projects::ProjectRange;
    use chrono::{Days, TimeZone};
    use std::fs;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Fixture {
        _root: tempfile::TempDir,
        config: Config,
        calendar: Calendar,
    }

    #[test]
    fn paired_model_windows_can_feed_retention_without_reading_the_logs_again() {
        let fixture = Fixture::new();
        let config = &fixture.config;
        let calendar = &fixture.calendar;
        fixture.set(vec![
            fixture.log("earlier", 1, 40, 0.25),
            fixture.log("today", 0, 60, 0.75),
        ]);
        let arguments = super::super::recent_model_arguments(calendar.day, true)
            .chain(["--window".to_owned(), "all::".to_owned()]);
        let (folded, mut prepared) =
            read_paired_models(config, calendar, arguments, None, &|| false).unwrap();
        let models: serde_json::Value = serde_json::from_slice(&folded).unwrap();
        assert_eq!(models["windows"]["all"]["entries"][0]["input"], 100);
        assert_eq!(models["windows"]["today"]["entries"][0]["input"], 60);

        let days = [calendar.day.pred_opt().unwrap(), calendar.day];
        let mut received = Found::default();
        let count = config.kept.scans.load(Ordering::Relaxed);
        let scan = Scan {
            config,
            zone: &calendar.zone,
            cancelled: &|| false,
            waiting: &|| false,
            prepared: Some(&prepared),
        };
        scan.windows(&days, true, &mut received).unwrap();
        assert_eq!(config.kept.scans.load(Ordering::Relaxed), count);
        let mut fresh = Found::default();
        Scan {
            prepared: None,
            ..scan
        }
        .windows(&days, true, &mut fresh)
        .unwrap();
        assert_eq!(config.kept.scans.load(Ordering::Relaxed), count + 1);
        assert_eq!(received.days, fresh.days);
        assert_eq!(
            received.rows[&(Tool::Claude, "today".to_owned())][0]
                .tokens
                .input,
            60
        );
        let summarize = |found: Found| {
            found
                .totals
                .into_iter()
                .map(|(key, (_, models))| (key, models))
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(summarize(received), summarize(fresh));

        read_paired_graph(config, &calendar.zone, &mut prepared, &|| false).unwrap();
        assert!(prepared.graph(config).is_some());
        let mut newer = calendar.clone();
        newer.day = calendar.day.succ_opt().unwrap();
        let mut narrower = config.clone();
        narrower.untracked.insert(Tool::Claude);
        assert!(prepared.graph(&narrower).is_none());
        assert!(
            prepared
                .read(&narrower, &days, true, &mut Found::default())
                .is_none()
        );
        assert!(
            prepared
                .read(
                    config,
                    &[days[0].pred_opt().unwrap()],
                    true,
                    &mut Found::default()
                )
                .is_none()
        );

        let revision = (3, 7, None);
        let archived = super::super::PreparedArchive {
            windows: prepared,
            revision,
            read_at: Instant::now(),
            calendar: calendar.clone(),
        };
        assert!(archived.current(Some(revision), calendar));
        assert!(!archived.current(Some(revision), &newer));
        assert!(!archived.current(Some((4, 7, None)), calendar));
        assert!(!archived.current(Some((3, 8, None)), calendar));
        assert!(!archived.current(None, calendar));
    }

    /// Tokens, cost in cents and tokens without a price.
    type Sum = (u64, i64, u64);

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let config = Config::fixture(root.path());
            *config.kept.logs.lock().unwrap() = Some(Vec::new());
            config.kept.open(&config);
            let calendar = Calendar::read().unwrap();
            Self {
                _root: root,
                config,
                calendar,
            }
        }

        fn logs(&self) -> Vec<Log> {
            self.config
                .kept
                .logs
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default()
        }

        fn set(&self, logs: Vec<Log>) {
            *self.config.kept.logs.lock().unwrap() = Some(logs);
        }

        fn add(&self, log: Log) {
            let mut logs = self.logs();
            logs.push(log);
            self.set(logs);
        }

        fn without(&self, id: &str) {
            let mut logs = self.logs();
            logs.retain(|log| log.id != id);
            self.set(logs);
        }

        fn save(&self) {
            let kept = &self.config.kept;
            kept.update(&self.config, &self.calendar.zone, || false, || false, None)
                .unwrap();
        }

        /// As after another start of the app.
        fn restart(&mut self, change: impl FnOnce(&mut Config)) {
            let logs = self.logs();
            change(&mut self.config);
            self.config.kept = Arc::default();
            self.set(logs);
            self.config.kept.open(&self.config);
        }

        /// Another running app with the same profile and logs.
        fn second(&self) -> Self {
            let mut config = self.config.clone();
            config.kept = Arc::default();
            let second = Self {
                _root: tempfile::tempdir().unwrap(),
                config,
                calendar: Calendar::read().unwrap(),
            };
            second.set(self.logs());
            second.config.kept.open(&second.config);
            second
        }

        /// Today, this month and all time, which also have to agree with the other reports.
        fn sums(&self) -> [Sum; 3] {
            let (config, calendar) = (&self.config, &self.calendar);
            let sum = |report: &ModelReport| {
                let (cost, unpriced) = report.pricing_totals();
                let tokens = report.tool_totals().iter().sum::<u128>();
                (
                    tokens as u64,
                    (cost * 100.0).round() as i64,
                    unpriced as u64,
                )
            };
            let life = scan_lifetime(config, calendar, || false).unwrap();
            let kept = &self.config.kept;
            let dated = (kept.lock().sessions.values().flat_map(BTreeMap::values))
                .all(|kept| kept.rows.iter().all(|row| row.day.is_some()))
                && self.logs().iter().all(|log| log.day.is_some());
            // A graph has no day for usage without a time, so it can't confirm the whole.
            assert!(!dated || (life.today.is_some() && life.overview.is_some()));
            let recent = scan_recent_models(config, calendar, || false).unwrap();
            assert!(recent.graph_matched && recent.ranges.len() == 4);
            let today =
                scan_today(config, calendar, &AtomicBool::new(false), false, false).unwrap();
            assert_eq!(today.snapshot.total, sum(&recent.today).0);
            let range = ProjectRange::AllTime;
            let projects = project_entries(config, calendar, range, || false).unwrap();
            let rows = projects.entries.iter();
            let tokens: u64 = rows.map(|row| row.tokens().unwrap().total()).sum();
            assert_eq!(tokens, sum(&life.models).0);
            [sum(&recent.today), sum(&recent.month), sum(&life.models)]
        }

        fn all(&self) -> Sum {
            self.sums()[2]
        }

        fn day(&self, ago: u64) -> Option<NaiveDate> {
            Some(self.calendar.day - Days::new(ago))
        }

        fn log(&self, id: &'static str, ago: u64, tokens: u64, cost: f64) -> Log {
            Log {
                tool: Tool::Claude,
                id,
                day: self.day(ago),
                project: "shop",
                model: "claude-test",
                tokens,
                cost,
                at: None,
                parent: None,
                wsl: false,
            }
        }

        fn gone(&self) -> usize {
            let state = self.config.kept.lock();
            let sessions = state.sessions.values().flat_map(BTreeMap::values);
            sessions.filter(|kept| kept.gone).count()
        }
    }

    fn fixture() -> Fixture {
        let fixture = Fixture::new();
        fixture.set(vec![
            fixture.log("old", 40, 100, 1.0),
            fixture.log("old", 39, 20, 0.0),
            fixture.log("both", 1, 30, 0.25),
            fixture.log("both", 0, 40, 0.5),
            Log {
                tool: Tool::Codex,
                model: "gpt-test",
                ..fixture.log("today", 0, 7, 0.0)
            },
        ]);
        fixture
    }

    #[cfg(windows)]
    #[test]
    fn raw_terminal_reports_cannot_pass_off_a_canonical_alias_as_the_selected_id() {
        let report = br#"{"groupBy":"client,session,model","entries":[],"sessions":[
            {"client":"devin","sessionId":"generated","lastActiveMs":12}
        ]}"#;
        let outline = Outline::read(report);
        assert!(!super::super::agent_report_in_scope(
            &outline,
            "devin-cli,codex"
        ));
        assert!(super::super::agent_report_in_scope(&outline, "devin,codex"));
    }

    #[cfg(windows)]
    #[test]
    fn the_terminal_archive_reads_saved_usage_after_a_session_log_disappears() {
        use crate::usage::AgentArchive;

        let fixture = fixture();
        let archive = AgentArchive(fixture.config.clone());
        archive.refresh().unwrap();
        fixture.without("today");
        let day = fixture.calendar.day.to_string();
        let bytes = archive
            .read(
                [
                    "--offline",
                    "--json",
                    "--group-by",
                    "client,session,model",
                    "--bucket-timezone",
                    &fixture.calendar.zone,
                    "--since",
                    &day,
                    "--until",
                    &day,
                    "--client",
                    "codex,claude",
                ]
                .into_iter()
                .map(OsString::from)
                .collect(),
            )
            .unwrap();
        let report: Report = serde_json::from_slice(&bytes).unwrap();
        let snapshot = crate::usage::read_today(report, fixture.calendar.day, false)
            .unwrap()
            .snapshot;
        assert_eq!(snapshot.tools[&Tool::Codex].total(), 7);
        assert_eq!(snapshot.tools[&Tool::Claude].total(), 40);

        let today = format!("today:{day}:{day}");
        for group in ["client,session,model", "client,workspace,session,model"] {
            let windows = archive
                .read(
                    [
                        "--offline",
                        "--json",
                        "--group-by",
                        group,
                        "--bucket-timezone",
                        &fixture.calendar.zone,
                        "--window",
                        &today,
                        "--window",
                        "allTime::",
                    ]
                    .into_iter()
                    .map(OsString::from)
                    .collect(),
                )
                .unwrap();
            let windows: WindowBatch<Report> = serde_json::from_slice(&windows).unwrap();
            let today = &windows.windows["today"];
            assert!(
                today
                    .entries
                    .iter()
                    .any(|row| row.session_id.as_deref() == Some("today"))
            );
            assert!(
                today
                    .sessions
                    .iter()
                    .any(|session| session.session_id == "today")
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_tool_rescan_keeps_only_the_target_and_does_not_disable_other_retained_logs() {
        let fixture = fixture();
        fixture.add(fixture.log("removed", 0, 25, 0.0));
        let mut logs = fixture.logs();
        logs.iter_mut().find(|log| log.id == "today").unwrap().at = Some(60);
        fixture.set(logs);
        fixture.save();
        fixture.without("removed");
        fixture.without("today");
        fixture.add(Log {
            tool: Tool::Codex,
            model: "gpt-test",
            at: Some(120),
            ..fixture.log("live-codex", 0, 11, 0.0)
        });
        let scan = || {
            super::super::scan_tool_today(
                &fixture.config,
                &fixture.calendar,
                Tool::Claude,
                &AtomicBool::new(false),
                true,
            )
            .unwrap()
        };
        let today = scan();
        assert_eq!(today.snapshot.total, 65);
        assert_eq!(
            today.snapshot.tools.keys().copied().collect::<Vec<_>>(),
            [Tool::Claude]
        );
        assert!(!today.partial);
        let all = super::super::scan_today(
            &fixture.config,
            &fixture.calendar,
            &AtomicBool::new(false),
            false,
            false,
        )
        .unwrap();
        assert_eq!(all.snapshot.tools[&Tool::Codex].total(), 18);
        assert_eq!(all.snapshot.tools[&Tool::Claude].total(), 65);
    }

    #[test]
    fn the_usage_of_a_deleted_log_stays_and_never_counts_twice() {
        let mut fixture = fixture();
        let before = fixture.sums();
        assert_eq!((before[0], before[2]), ((47, 50, 7), (197, 175, 27)));
        fixture.save();
        assert_eq!(fixture.sums(), before);
        let logs = fixture.logs();
        for id in ["old", "both"] {
            fixture.without(id);
            // The first report after it is right too.
            assert_eq!(fixture.sums(), before);
        }
        assert_eq!(fixture.gone(), 2);
        fixture.restart(|_| ());
        assert_eq!(fixture.sums(), before);
        // An empty folder is no reason to forget the sessions.
        fixture.set(Vec::new());
        assert_eq!(fixture.sums(), before);

        fixture.set(logs.clone());
        assert_eq!(fixture.sums(), before);
        fixture.save();
        assert_eq!(fixture.gone(), 0);
        // It goes on after that, and a later correction makes it less.
        fixture.add(fixture.log("old", 0, 5, 0.05));
        fixture.save();
        assert_eq!(fixture.all(), (202, 180, 27));
        fixture.without("old");
        assert_eq!(fixture.all(), (202, 180, 27));
        let mut less = logs;
        (less[0].tokens, less[0].cost) = (60, 0.6);
        fixture.set(less);
        fixture.save();
        assert_eq!(fixture.all(), (157, 135, 27));
        fixture.without("old");
        assert_eq!(fixture.all(), (157, 135, 27));
    }

    #[test]
    fn a_deletion_while_the_app_was_closed_is_noticed_by_the_first_graph() {
        let mut fixture = fixture();
        fixture.save();
        fixture.without("old");
        fixture.restart(|_| ());
        let first = fixture.day(50).unwrap();
        let (config, calendar) = (&fixture.config, &fixture.calendar);
        let trends = scan_model_trends(config, calendar, first, true, || false).unwrap();
        let day = fixture.day(40).unwrap();
        assert_eq!(trends.days[&day][&Tool::Claude]["claude-test"], 100);
        assert_eq!(trends.pricing_error, None);
        assert_eq!(trends.pricing.unwrap()[&day].pricing_totals(), (1.0, 0));
    }

    #[test]
    fn a_tool_that_is_switched_off_keeps_what_it_used() {
        let mut fixture = fixture();
        fixture.save();
        // Used after the last look, right before it is switched off.
        fixture.add(fixture.log("late", 0, 3, 0.03));
        let before = fixture.sums();
        fixture.restart(|config| assert!(config.untracked.insert(Tool::Claude)));
        assert_eq!(fixture.sums(), before);
        // Only Today, This Month and All Time keep it.
        let (config, calendar) = (&fixture.config, &fixture.calendar);
        for (_, report) in scan_recent_models(config, calendar, || false)
            .unwrap()
            .ranges
        {
            assert!(!report.tools.contains_key(&Tool::Claude));
            assert!(!report.models.contains_key(&Tool::Claude));
        }
        for (range, claude) in [
            (ProjectRange::Today, true),
            (ProjectRange::Last7, false),
            (ProjectRange::AllTime, true),
        ] {
            let projects = project_entries(config, calendar, range, || false).unwrap();
            let mut rows = projects.entries.iter();
            assert_eq!(rows.any(|row| row.client.tool == Tool::Claude), claude);
            assert!(
                projects
                    .entries
                    .iter()
                    .any(|row| row.client.tool == Tool::Codex)
            );
        }
        fixture.add(fixture.log("late", 0, 1000, 10.0));
        fixture.save();
        assert_eq!(fixture.sums(), before);
        fixture.restart(|_| ());
        assert_eq!(fixture.sums(), before);
        let [.., (tokens, cost, unpriced)] = before;
        let after = (tokens + 1000, cost + 1000, unpriced);
        fixture.restart(|config| assert!(config.untracked.remove(&Tool::Claude)));
        assert_eq!(fixture.all(), after);
        fixture.save();
        assert_eq!(fixture.all(), after);
    }

    #[test]
    fn a_copy_of_a_deleted_session_counts_its_messages_once() {
        let copy = |parent: Option<&'static str>, project: &'static str, times: bool| {
            let fixture = fixture();
            let at = |log: Log, minute| Log {
                at: times.then_some(minute),
                ..log
            };
            let logs = fixture.logs();
            let logs = logs.into_iter().map(|log| at(log, 600)).collect();
            fixture.set(logs);
            fixture.save();
            let before = fixture.all().0;
            // It has all of the messages, one of them again and some of its own.
            fixture.without("both");
            for (ago, tokens) in [(1, 30), (0, 40), (0, 5)] {
                let log = fixture.log("new", ago, tokens, 0.0);
                let log = Log {
                    parent,
                    project,
                    ..at(log, 600)
                };
                fixture.add(log);
            }
            fixture.save();
            let more = fixture.all().0 - before;
            fixture.save();
            assert_eq!(fixture.all().0 - before, more);
            more
        };
        for times in [false, true] {
            assert_eq!(copy(None, "shop", times), 5);
            assert_eq!(copy(Some("both"), "blog", times), 5);
            // Nothing tells that this is one.
            assert_eq!(copy(None, "blog", times), 75);
        }
    }

    #[test]
    fn a_fork_can_have_the_first_messages_of_a_deleted_session() {
        for (parent, first) in [(None, 600), (Some("both"), 600), (None, 590)] {
            let fixture = fixture();
            let mut logs = fixture.logs();
            logs.iter_mut().for_each(|log| log.at = Some(600));
            fixture.set(logs);
            let fork = |ago, tokens, at| Log {
                parent,
                at: Some(at),
                ..fixture.log("fork", ago, tokens, 0.11)
            };
            // The messages that both have count in the first session while it has a log.
            fixture.add(fork(0, 11, 900));
            fixture.save();
            let before = fixture.all();
            fixture.without("both");
            fixture.add(fork(1, 30, first));
            fixture.add(fork(0, 15, first));
            fixture.save();
            // Without its origin or the same beginning, a part of the messages is no sign.
            let twice = if first == 600 { 0 } else { 45 };
            assert_eq!(fixture.all().0, before.0 + twice);
            fixture.save();
            assert_eq!(fixture.all().0, before.0 + twice);
        }
    }

    const AGY_PARENT: &str = "cd1e0000-0000-4000-8000-000000000001";
    const AGY_FORK: &str = "ad870000-0000-4000-8000-000000000002";

    fn antigravity_fixture() -> (Fixture, std::path::PathBuf) {
        let mut fixture = Fixture::new();
        fixture.restart(|config| config.antigravity_cache_ready = true);
        let conversations = fixture
            .config
            .scanner_home
            .join(".gemini/antigravity/conversations");
        fs::create_dir_all(&conversations).unwrap();
        (fixture, conversations)
    }

    fn antigravity_db(folder: &Path, id: &str, responses: &[u8]) -> std::path::PathBuf {
        let path = folder.join(format!("{id}.db"));
        let rows: Vec<_> = responses
            .iter()
            .enumerate()
            .map(|(index, response)| {
                format!(
                    "INSERT INTO gen_metadata VALUES ({index}, X'0a082206100a5a0272{response:02x}')"
                )
            })
            .collect();
        let statements: Vec<_> =
            std::iter::once("CREATE TABLE gen_metadata (idx INTEGER, data BLOB)")
                .chain(rows.iter().map(String::as_str))
                .collect();
        crate::transcripts::write_fixture(&path, &statements);
        path
    }

    fn antigravity_log(fixture: &Fixture, id: &'static str, ago: u64, count: u64) -> Log {
        Log {
            tool: Tool::Antigravity,
            model: "fixture-gemini",
            at: Some(600),
            ..fixture.log(id, ago, count, 0.0)
        }
    }

    #[test]
    fn antigravity_retains_a_removed_conversation_until_its_responses_are_covered() {
        let transition = |known_parent, shared_response, same_workspace| {
            let (mut fixture, conversations) = antigravity_fixture();
            if known_parent {
                antigravity_db(&conversations, AGY_PARENT, b"1");
            }
            fixture.set(vec![antigravity_log(&fixture, AGY_PARENT, 0, 100)]);
            fixture.save();
            assert_eq!(fixture.all().0, 100);

            let fork = antigravity_db(
                &conversations,
                AGY_FORK,
                if shared_response { b"13" } else { b"23" },
            );
            fixture.set(vec![Log {
                project: if same_workspace { "shop" } else { "blog" },
                ..antigravity_log(&fixture, AGY_FORK, 0, 150)
            }]);
            fixture.save();
            let during = fixture.sums().map(|sum| sum.0);
            if known_parent {
                fs::remove_file(conversations.join(format!("{AGY_PARENT}.db"))).unwrap();
            }
            fs::remove_file(fork).unwrap();
            fixture.set(Vec::new());
            fixture.restart(|_| {});
            fixture.save();
            (during, fixture.sums().map(|sum| sum.0))
        };
        let transitions = [
            transition(true, true, false),
            transition(true, false, true),
            transition(false, false, true),
        ];
        assert_eq!(
            transitions,
            [
                ([150; 3], [150; 3]),
                ([250; 3], [250; 3]),
                ([250; 3], [250; 3])
            ]
        );
    }

    #[test]
    fn antigravity_keeps_earlier_days_the_fork_report_did_not_read() {
        let (mut fixture, conversations) = antigravity_fixture();
        let parent = antigravity_db(&conversations, AGY_PARENT, b"12");
        fixture.set(vec![
            antigravity_log(&fixture, AGY_PARENT, 40, 70),
            antigravity_log(&fixture, AGY_PARENT, 0, 30),
        ]);
        fixture.save();

        let fork = antigravity_db(&conversations, AGY_FORK, b"123");
        fixture.set(vec![antigravity_log(&fixture, AGY_FORK, 0, 50)]);
        fixture.save();
        assert_eq!(fixture.sums().map(|sum| sum.0), [50, 50, 120]);
        fs::remove_file(parent).unwrap();
        fs::remove_file(fork).unwrap();
        fixture.set(Vec::new());
        fixture.restart(|_| {});
        fixture.save();
        assert_eq!(fixture.sums().map(|sum| sum.0), [50, 50, 120]);
    }

    #[test]
    fn antigravity_counts_a_chain_of_forks_once_after_the_files_are_removed() {
        const NEWER: &str = "1a000000-0000-4000-8000-000000000003";
        let (mut fixture, conversations) = antigravity_fixture();
        let parent = antigravity_db(&conversations, AGY_PARENT, b"12");
        fixture.set(vec![antigravity_log(&fixture, AGY_PARENT, 0, 100)]);
        fixture.save();
        let fork = antigravity_db(&conversations, AGY_FORK, b"123");
        fixture.set(vec![antigravity_log(&fixture, AGY_FORK, 0, 150)]);
        fixture.save();
        assert_eq!(fixture.all().0, 150);
        fs::remove_file(parent).unwrap();
        let newer = antigravity_db(&conversations, NEWER, b"1234");
        fixture.set(vec![antigravity_log(&fixture, NEWER, 0, 180)]);
        fixture.save();
        assert_eq!(fixture.all().0, 180);
        fs::remove_file(fork).unwrap();
        fs::remove_file(newer).unwrap();
        fixture.set(Vec::new());
        fixture.restart(|_| {});
        fixture.save();
        assert_eq!(fixture.sums().map(|sum| sum.0), [180; 3]);
    }

    #[test]
    fn antigravity_retries_when_the_parent_database_becomes_readable() {
        let (mut fixture, conversations) = antigravity_fixture();
        let parent = conversations.join(format!("{AGY_PARENT}.db"));
        fs::write(&parent, b"unreadable database").unwrap();
        fixture.set(vec![antigravity_log(&fixture, AGY_PARENT, 0, 100)]);
        fixture.save();
        antigravity_db(&conversations, AGY_FORK, b"123");
        fixture.set(vec![antigravity_log(&fixture, AGY_FORK, 0, 150)]);
        fixture.save();
        assert_eq!(fixture.all().0, 250);

        fs::remove_file(parent).unwrap();
        antigravity_db(&conversations, AGY_PARENT, b"12");
        fixture.restart(|_| {});
        fixture.save();
        assert_eq!(fixture.sums().map(|sum| sum.0), [150; 3]);
    }

    #[test]
    fn what_other_sessions_use_takes_nothing_from_a_deleted_one() {
        let fixture = Fixture::new();
        let log = |id, ago, tokens, at| Log {
            at: Some(at),
            ..fixture.log(id, ago, tokens, 0.0)
        };
        fixture.set(vec![log("deleted", 1, 1000, 600), log("busy", 1, 3, 500)]);
        fixture.save();
        // All of this happened while the app was closed.
        fixture.set(vec![
            log("busy", 1, 2000, 500),
            log("later", 1, 1500, 700),
            Log {
                parent: Some("deleted"),
                ..log("helper", 1, 1200, 601)
            },
        ]);
        let all = 1000 + 2000 + 1500 + 1200;
        assert_eq!(fixture.all().0, all);
        assert_eq!(fixture.gone(), 1);
        // Two sessions with half of its usage each aren't a copy, whenever they began.
        fixture.set(Vec::new());
        fixture.save();
        fixture.add(log("one", 3, 500, 2));
        fixture.save();
        fixture.set(vec![log("two", 3, 300, 1), log("three", 3, 300, 1)]);
        assert_eq!(fixture.all().0, all + 500 + 600);
    }

    #[test]
    fn a_resumed_session_counts_from_its_log_again() {
        let fixture = fixture();
        fixture.save();
        let before = fixture.all().0;
        fixture.without("both");
        fixture.save();
        // The tool goes on in a new file with the same ID, without what was there before.
        fixture.add(fixture.log("both", 0, 8, 0.0));
        fixture.save();
        assert_eq!(fixture.all().0, before - 70 + 8);
        assert_eq!(fixture.gone(), 0);
    }

    #[test]
    fn a_session_that_moves_to_another_day_or_tool_counts_once() {
        let fixture = fixture();
        fixture.save();
        let before = fixture.all();
        let mut logs = fixture.logs();
        for log in logs.iter_mut().filter(|log| log.id == "old") {
            log.day = fixture.day(0);
        }
        fixture.set(logs);
        let sums = fixture.sums();
        assert_eq!((sums[0].0, sums[2]), (47 + 120, before));
        fixture.save();
        assert_eq!(fixture.sums(), sums);
        // A new version can tell two tools apart.
        fixture.add(Log {
            tool: Tool::Pi,
            ..fixture.log("0123456789abcdef", 3, 9, 0.09)
        });
        fixture.save();
        let before = fixture.all();
        let mut logs = fixture.logs();
        logs.last_mut().unwrap().tool = Tool::Omp;
        fixture.set(logs);
        fixture.save();
        assert_eq!(fixture.all(), before);
    }

    #[test]
    fn usage_without_a_time_counts_only_in_all_time() {
        let mut fixture = fixture();
        // Claude Desktop can have messages like these.
        for id in ["old", "loose"] {
            fixture.add(Log {
                day: None,
                ..fixture.log(id, 0, 8, 0.08)
            });
        }
        let mut logs = fixture.logs();
        let before = fixture.sums();
        assert_eq!((before[0].0, before[2].0), (47, 213));
        fixture.save();
        let scans = || fixture.config.kept.scans.swap(0, Ordering::Relaxed);
        scans();
        fixture.save();
        assert_eq!(scans(), 1);
        fixture.sums();
        assert_eq!(scans(), 6);
        // The next day is no reason to count it there.
        fixture.config.kept.lock().through = fixture.day(1);
        fixture.save();
        for id in ["old", "loose"] {
            fixture.without(id);
            assert_eq!(fixture.sums(), before);
        }
        fixture.restart(|_| ());
        assert_eq!(fixture.sums(), before);
        // New prices count for every day.
        for log in &mut logs {
            log.cost *= 2.0;
        }
        fixture.set(logs);
        fixture.save();
        fixture.without("old");
        assert_eq!((fixture.all().0, fixture.all().1), (213, 2 * before[2].1));
    }

    #[test]
    fn a_scan_without_prices_keeps_the_known_cost() {
        let fixture = fixture();
        fixture.save();
        let before = fixture.all();
        let mut logs = fixture.logs();
        logs.iter_mut().for_each(|log| log.cost = 0.0);
        fixture.set(logs);
        for _ in 0..2 {
            fixture.save();
        }
        fixture.set(Vec::new());
        assert_eq!(fixture.all(), before);
    }

    #[test]
    fn days_that_take_too_long_together_are_read_in_smaller_blocks() {
        let mut fixture = Fixture::new();
        let logs = (0..100).map(|ago| fixture.log("long", ago, 1 + ago, 0.0));
        fixture.set(logs.collect());
        let kept = &fixture.config.kept;
        *kept.slow_from.lock().unwrap() = Some(7);
        let zone = &fixture.calendar.zone;
        // What it read before it was stopped isn't read again.
        let left = std::cell::Cell::new(8);
        let stopped = || {
            left.set(left.get() - 1);
            left.get() < 0
        };
        let read = || {
            let progress = kept.progress.lock().unwrap();
            progress.as_ref().map(|read| read.found.days.len())
        };
        assert!((kept.update(&fixture.config, zone, stopped, || false, None)).is_err());
        let first = read().unwrap();
        assert!((1..99).contains(&first), "{first}");
        kept.scans.store(0, Ordering::Relaxed);
        fixture.save();
        assert_eq!(read(), None);
        let scans = kept.scans.load(Ordering::Relaxed);
        assert!(scans < 100 / 6, "{scans}");
        fixture.set(Vec::new());
        assert_eq!(fixture.all().0, 5050);
        fixture.restart(|_| ());
        assert_eq!(fixture.all().0, 5050);
    }

    #[test]
    fn a_tool_that_hangs_does_not_keep_the_others_from_being_saved() {
        let mut fixture = Fixture::new();
        let claude = |tokens| fixture.log("claude", 0, tokens, 0.0);
        let codex = Log {
            tool: Tool::Codex,
            ..fixture.log("codex", 0, 1_000, 0.0)
        };
        let (before, after) = (claude(10), claude(25));
        assert_ne!(before.tool, Tool::Codex);
        fixture.set(vec![before, codex.clone()]);
        fixture.save();
        let kept = Arc::clone(&fixture.config.kept);
        *kept.hangs.lock().unwrap() = Some(Tool::Codex);
        fixture.set(vec![after, codex.clone()]);
        let zone = &fixture.calendar.zone;
        let look = || kept.update(&fixture.config, zone, || false, || false, None);
        assert_eq!(look(), Err(super::super::SCAN_TIMED_OUT));
        // It is gone before the other tool answers again. Nothing counts as deleted until then.
        fixture.set(vec![codex.clone()]);
        assert_eq!(look(), Err(super::super::SCAN_TIMED_OUT));
        let gone = |kept: &Archive| {
            let state = kept.lock();
            let all = state.sessions.values().flat_map(BTreeMap::values);
            all.filter(|kept| kept.gone).count()
        };
        assert_eq!(gone(&kept), 0);
        // Also after another start.
        fixture.restart(|_| ());
        fixture.save();
        assert_eq!(gone(&fixture.config.kept), 1);
        assert_eq!(fixture.all().0, 1_025);
    }

    #[test]
    fn a_long_look_makes_way_between_two_blocks() {
        let fixture = Fixture::new();
        let logs = (0..100).map(|ago| fixture.log("long", ago, 1 + ago, 0.0));
        fixture.set(logs.collect());
        let kept = &fixture.config.kept;
        *kept.slow_from.lock().unwrap() = Some(25);
        let zone = &fixture.calendar.zone;
        let look = || kept.update(&fixture.config, zone, || false, || true, None);
        // Each one reads some of the days, so it ends although something always waits.
        let looks = (0..)
            .map(|_| look())
            .take_while(|look| *look == Err(PAUSED));
        assert_eq!(looks.count(), 3);
        fixture.set(Vec::new());
        assert_eq!(fixture.all().0, 5050);
    }

    #[test]
    fn a_report_does_not_wait_for_a_look() {
        let fixture = fixture();
        fixture.save();
        let before = fixture.sums();
        fixture.set(Vec::new());
        let kept = fixture.config.kept.clone();
        let looking = kept.looking.lock().unwrap();
        assert_eq!(fixture.sums(), before);
        assert_eq!(fixture.gone(), 0);
        drop(looking);
        assert_eq!(fixture.sums(), before);
        assert_eq!(fixture.gone(), 3);
    }

    #[test]
    fn midnight_and_a_new_month_keep_the_days_apart() {
        let fixture = fixture();
        let (config, zone) = (&fixture.config, &*fixture.calendar.zone);
        let day = |text: &str| text.parse::<NaiveDate>().unwrap();
        let log = |text, tokens| Log {
            day: Some(day(text)),
            ..fixture.log("night", 0, tokens, 0.0)
        };
        let look = |today: &str| {
            let cancelled = || false;
            let scan = Scan {
                config,
                zone,
                cancelled: &cancelled,
                waiting: &cancelled,
                prepared: None,
            };
            config.kept.look(&scan, day(today)).unwrap();
        };
        let used = |first: &str, last: &str| -> u64 {
            let group = super::super::SESSION_GROUP;
            let days = ["--since", first, "--until", last];
            let command = report_command(config, zone, group, days);
            let read = read_json::<Report>;
            let report = read_with_sources(config, command, 1 << 20, read, || false);
            let rows = report.unwrap().unwrap().entries;
            rows.iter().map(|row| row.tokens().unwrap().input).sum()
        };
        fixture.set(vec![log("2026-02-28", 10)]);
        look("2026-02-28");
        fixture.set(vec![log("2026-02-28", 12), log("2026-03-01", 5)]);
        look("2026-03-01");
        fixture.set(Vec::new());
        look("2026-03-02");
        assert_eq!(used("2026-02-01", "2026-02-28"), 12);
        assert_eq!(used("2026-03-01", "2026-03-31"), 5);
        assert_eq!(used("2026-03-01", "2026-03-01"), 5);
        assert_eq!(used("2026-03-02", "2026-03-02"), 0);
    }

    #[test]
    fn other_folders_a_damaged_file_and_the_setting_are_respected() {
        let mut fixture = fixture();
        fixture.save();
        let before = fixture.all().0;
        fixture.without("both");
        fixture.save();
        // Sessions of a folder that was taken out aren't deleted ones. Those of other tools are.
        let extra = |config: &mut Config, tool| {
            let folder = config.home.join("extra");
            config.extra_roots.insert(tool, vec![folder]);
        };
        fixture.restart(|config| extra(config, Tool::Claude));
        fixture.save();
        fixture.without("old");
        fixture.without("today");
        fixture.restart(|config| {
            config.extra_roots.clear();
            extra(config, Tool::Codex);
        });
        assert_eq!(fixture.all().0, before - 120);
        let path = fixture.config.state_root().join(FILE);
        let saved = std::fs::read(&path).unwrap();
        fixture.restart(|config| config.preserve_deleted = false);
        assert_eq!(fixture.all().0, 0);
        fixture.save();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        fixture.restart(|config| config.preserve_deleted = true);
        assert_eq!(fixture.all().0, before - 120);

        std::fs::write(&path, r#"{"version":1,"sessions":3}"#).unwrap();
        fixture.restart(|_| ());
        fixture.add(fixture.log("next", 0, 7, 0.0));
        assert_eq!(fixture.all().0, 7);
        assert!(path.with_extension("unreadable-1.json").is_file());
        fixture.save();
        assert!(path.is_file());
        // The file of a newer version is neither read nor replaced.
        let newer = br#"{"version":2}"#;
        std::fs::write(&path, newer).unwrap();
        fixture.restart(|_| ());
        fixture.save();
        assert_eq!(std::fs::read(&path).unwrap(), newer);
        assert_eq!(fixture.config.kept.notice(), Some(NEWER));
        history::clear(&fixture.config.state_root()).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_second_running_app_and_a_full_file_lose_nothing_else() {
        let fixture = fixture();
        fixture.save();
        let second = fixture.second();
        second.add(fixture.log("seen", 0, 4, 0.0));
        second.save();
        // This one never saw the session, but the file has it.
        fixture.add(Log {
            project: "blog",
            ..fixture.log("own", 0, 1, 0.0)
        });
        fixture.save();
        fixture.save();
        assert_eq!(fixture.all().0, 202);

        // A session with two models can't have fewer than two rows.
        fixture.add(Log {
            model: "claude-other",
            ..fixture.log("old", 39, 2, 0.0)
        });
        fixture.save();
        fixture.set(Vec::new());
        fixture.save();
        assert_eq!(fixture.all().0, 204);
        assert!(fixture.config.kept.lock().shrink());
        assert_eq!(fixture.all().0, 204);
        let mut state = fixture.config.kept.lock();
        while state.shrink() {}
        assert!(state.sessions.is_empty());
    }

    #[test]
    fn clearing_holds_with_a_second_running_app() {
        // The one that cleared can have saved again before the other one looks.
        for saved_again in [false, true] {
            let fixture = fixture();
            fixture.save();
            fixture.without("old");
            fixture.save();
            let second = fixture.second();
            assert_eq!((fixture.all().0, second.all().0), (197, 197));
            let root = fixture.config.state_root();
            // A profile folder that can't be reached isn't a cleared one.
            let away = root.with_extension("away");
            std::fs::rename(&root, &away).unwrap();
            assert_eq!(second.all().0, 197);
            std::fs::rename(&away, &root).unwrap();

            history::clear(&root).unwrap();
            fixture.config.kept.open(&fixture.config);
            if saved_again {
                fixture.save();
            }
            assert_eq!(second.sums()[2].0, 77);
            assert_eq!((second.gone(), fixture.all().0), (0, 77));
            second.save();
            fixture.save();
            assert_eq!((second.all().0, fixture.all().0), (77, 77));
            let saved = std::fs::read_to_string(root.join(FILE)).unwrap();
            assert!(saved.contains("\"both\"") && !saved.contains("\"old\""));
        }
    }

    #[test]
    fn a_look_that_ends_after_a_clear_brings_nothing_back() {
        for keep in [false, true] {
            let mut fixture = fixture();
            fixture.save();
            fixture.without("old");
            fixture.save();
            let root = fixture.config.state_root();
            let mut next = fixture.config.clone();
            next.preserve_deleted = keep;
            let cleared = std::cell::Cell::new(false);
            // Everything here happens while the scanner of the look still runs.
            let hang = || {
                if !cleared.replace(true) {
                    next.kept.close();
                    history::clear(&root).unwrap();
                    next.kept.open(&next);
                }
                false
            };
            let zone = &fixture.calendar.zone;
            let _ = (fixture.config.kept).update(&fixture.config, zone, hang, || false, None);
            assert!(cleared.get() && !root.join(FILE).exists());
            assert_eq!((fixture.gone(), next.kept.lock().open), (0, keep));
            fixture.config = next;
            assert_eq!(fixture.all().0, 77);
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_for_a_moment_is_read_later() {
        let mut fixture = fixture();
        fixture.save();
        fixture.without("old");
        fixture.save();
        let path = fixture.config.state_root().join(FILE);
        let away = path.with_extension("away");
        std::fs::rename(&path, &away).unwrap();
        std::fs::create_dir(&path).unwrap();
        fixture.restart(|_| ());
        assert_eq!(fixture.all().0, 77);
        assert_eq!(fixture.config.kept.notice(), Some(UNREADABLE));
        let zone = &fixture.calendar.zone;
        let update =
            || (fixture.config.kept).update(&fixture.config, zone, || false, || false, None);
        assert_eq!(update(), Err(UNREADABLE));
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&away, &path).unwrap();
        assert_eq!(fixture.all().0, 197);
        assert_eq!((fixture.config.kept.notice(), update()), (None, Ok(())));
    }

    #[test]
    fn a_graph_that_is_not_an_object_stays_as_it_is() {
        for bytes in ["[]", "3", "null", "{}", r#"{"contributions":3}"#] {
            let fixture = fixture();
            fixture.save();
            let sessions = std::mem::take(&mut fixture.config.kept.lock().sessions);
            let rows = sessions
                .into_iter()
                .flat_map(|(tool, all)| all.into_iter().map(move |(id, kept)| ((tool, id), kept)));
            let addition = Addition {
                sessions: rows.collect(),
                ..Default::default()
            };
            let mut graph: io::Result<Vec<u8>> = Ok(bytes.into());
            Completed::add(&mut graph, vec![addition]);
            assert_eq!(graph.unwrap(), bytes.as_bytes());
        }
    }

    #[test]
    fn a_hidden_source_takes_only_its_own_sessions() {
        // The recorded work of ChatGPT is hidden.
        let mut fixture = fixture();
        let recorded = super::super::codex_work::logs(&fixture.config);
        std::fs::create_dir_all(recorded).unwrap();
        fixture.restart(|config| config.codex_work.show = true);
        fixture.save();
        let before = fixture.sums();
        fixture.without("today");
        fixture.restart(|config| config.codex_work.show = false);
        assert_eq!(fixture.sums(), before);
        fixture.save();
        assert_eq!((fixture.sums(), fixture.gone()), (before, 1));

        // WSL is switched off.
        fixture.restart(|config| config.scan_wsl = true);
        let linux = |id, tokens| Log {
            wsl: true,
            ..fixture.log(id, 1, tokens, 0.0)
        };
        let logs = [linux("linux", 1000), linux("deleted", 2000)];
        logs.into_iter().for_each(|log| fixture.add(log));
        fixture.save();
        fixture.without("deleted");
        fixture.save();
        assert_eq!(fixture.all().0, before[2].0 + 3000);
        fixture.without("both");
        fixture.restart(|config| config.scan_wsl = false);
        fixture.save();
        assert_eq!((fixture.all().0, fixture.gone()), (before[2].0 + 2000, 3));
        // Its logs are back, and nothing counts twice.
        fixture.restart(|config| config.scan_wsl = true);
        assert_eq!(fixture.all().0, before[2].0 + 3000);
    }

    #[test]
    fn a_new_fork_takes_nothing_from_another_one_of_the_same_session() {
        // The scanner counts the messages that all of them have in the first session only.
        for (parent, original_too) in [(Some("first"), false), (None, false), (Some("first"), true)]
        {
            let fixture = Fixture::new();
            let log = |id, tokens, parent| Log {
                parent,
                at: Some(600),
                ..fixture.log(id, 0, tokens, 0.0)
            };
            fixture.set(vec![log("first", 100, None), log("deleted", 20, parent)]);
            fixture.save();
            fixture.without("deleted");
            let mut fork = log("fork", 50, parent);
            if original_too {
                fixture.without("first");
                fork.tokens += 100;
            }
            fixture.add(fork);
            fixture.save();
            assert_eq!(fixture.all().0, 170, "{parent:?} {original_too}");
        }
    }

    #[test]
    fn a_full_file_leaves_out_only_the_oldest_sessions() {
        let mut fixture = fixture();
        for id in ["one", "two", "three", "four"] {
            fixture.add(fixture.log(id, 3, 5, 0.0));
        }
        fixture.save();
        let root = fixture.config.state_root();
        let whole = std::fs::metadata(root.join(FILE)).unwrap().len();
        fixture.config.kept.lock().looked_at = None;
        let before = fixture.all().0;
        fixture.config.kept.lock().through = None;
        (fixture
            .config
            .kept
            .lock()
            .save_within(&root, whole - 1, &|| true))
        .unwrap();
        assert!(std::fs::metadata(root.join(FILE)).unwrap().len() < whole);
        assert_eq!(fixture.all().0, before);
        fixture.restart(|_| ());
        assert_eq!(fixture.all().0, before);
        // A folder that can't be written is an error.
        std::fs::remove_file(root.join(FILE)).unwrap();
        std::fs::create_dir(root.join(FILE)).unwrap();
        let kept = &fixture.config.kept;
        kept.lock().revision = uuid::Uuid::nil();
        let zone = &fixture.calendar.zone;
        let result = kept.update(&fixture.config, zone, || false, || false, None);
        assert_eq!(result, Err(SAVE_ERROR));
    }

    #[test]
    fn a_scan_that_fails_or_misses_folders_deletes_nothing() {
        let mut fixture = fixture();
        fixture.save();
        let before = fixture.sums();
        let path = fixture.config.state_root().join(FILE);
        let saved = std::fs::read(&path).unwrap();
        let logs = fixture.logs();
        for restart in [false, true] {
            if restart {
                fixture.restart(|_| ());
            }
            // Without generated logs, the scanner itself has to run, and there is none.
            *fixture.config.kept.logs.lock().unwrap() = None;
            let kept = &fixture.config.kept;
            let zone = &fixture.calendar.zone;
            assert!((kept.update(&fixture.config, zone, || false, || false, None)).is_err());
            assert_eq!(fixture.gone(), 0);
            fixture.set(logs.clone());
        }
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        // This one ends well but couldn't open most of the folders.
        fixture.set(logs[4..].to_vec());
        assert_eq!(fixture.sums(), before);
        fixture.restart(|_| ());
        assert_eq!(fixture.sums(), before);
        fixture.set(logs);
        assert_eq!(fixture.sums(), before);
        assert_eq!(fixture.gone(), 0);
    }

    /// A folder that was added, one that a tool has itself, or a distribution goes away.
    #[test]
    fn a_drive_that_is_away_neither_loses_nor_doubles_its_usage() {
        for (tool, folder) in [
            (Tool::Claude, Some("drive")),
            (Tool::Qwen, Some(".qwen/projects")),
            (Tool::Qwen, None),
        ] {
            let mut fixture = fixture();
            let mut logs = fixture.logs();
            logs.iter_mut().for_each(|log| log.tool = tool);
            fixture.set(logs);
            let drive = folder.map(|folder| fixture.config.home.join(folder));
            if let Some(drive) = &drive {
                std::fs::create_dir_all(drive).unwrap();
            }
            fixture.restart(|config| {
                let added = drive.clone().filter(|_| tool == Tool::Claude);
                config.extra_roots.insert(tool, added.into_iter().collect());
                config.scan_wsl = drive.is_none();
            });
            let log = |fixture: &Fixture, id, ago, tokens, cost| Log {
                tool,
                ..fixture.log(id, ago, tokens, cost)
            };
            fixture.add(log(&fixture, "here", 0, 3, 0.03));
            fixture.save();
            let [today, _, all] = fixture.sums();
            match &drive {
                Some(drive) => std::fs::remove_dir(drive).unwrap(),
                None => {
                    assert!(
                        (fixture.config.kept.lock().sources.distributions).insert("Linux".into())
                    )
                }
            }
            fixture.without("both");
            // The other session goes on in the same project with the same model, and a new one
            // has all that the missing one has.
            fixture.add(log(&fixture, "here", 0, 25, 0.25));
            fixture.add(log(&fixture, "new", 1, 30, 0.25));
            fixture.add(log(&fixture, "new", 0, 40, 0.5));
            fixture.save();
            let more = |(tokens, cost, unpriced): Sum, new: (u64, i64)| {
                (tokens + 25 + new.0, cost + 25 + new.1, unpriced)
            };
            let today = more(today, (40, 50));
            let all = more(all, (70, 75));
            for restart in [false, true] {
                if restart {
                    fixture.restart(|_| ());
                }
                let sums = fixture.sums();
                assert_eq!((sums[0], sums[2]), (today, all), "{tool:?}");
            }
            // It is back, with what was used on it in the meantime.
            if let Some(drive) = &drive {
                std::fs::create_dir(drive).unwrap();
            }
            fixture.add(log(&fixture, "both", 1, 30, 0.25));
            fixture.add(log(&fixture, "both", 0, 41, 0.51));
            for _ in 0..2 {
                let (tokens, cost, unpriced) = all;
                assert_eq!(fixture.all(), (tokens + 1, cost + 1, unpriced));
                fixture.save();
            }
            assert_eq!(fixture.gone(), 0);
        }
    }

    #[test]
    fn a_graph_does_not_count_a_drive_that_is_back_twice() {
        let mut fixture = fixture();
        let drive = fixture.config.home.join(".qwen/projects");
        fixture.add(Log {
            tool: Tool::Qwen,
            model: "qwen",
            ..fixture.log("drive", 2, 9, 0.0)
        });
        let logs = fixture.logs();
        std::fs::create_dir_all(&drive).unwrap();
        fixture.save();
        std::fs::remove_dir(&drive).unwrap();
        fixture.without("drive");
        fixture.save();
        assert_eq!(fixture.gone(), 1);
        for restart in [false, true] {
            if restart {
                fixture.restart(|_| ());
                fixture.config.kept.lock().looked_at = Some(Instant::now());
            } else {
                std::fs::create_dir(&drive).unwrap();
                fixture.set(logs.clone());
            }
            let (config, calendar) = (&fixture.config, &fixture.calendar);
            let first = fixture.day(5).unwrap();
            let trends = scan_model_trends(config, calendar, first, false, || false).unwrap();
            let day = fixture.day(2).unwrap();
            assert_eq!(trends.days[&day][&Tool::Qwen]["qwen"], 9);
        }
    }

    #[test]
    fn a_tool_that_is_switched_off_is_read_until_it_works() {
        let mut fixture = fixture();
        fixture.save();
        fixture.add(fixture.log("late", 0, 3, 0.0));
        let before = fixture.all().0;
        fixture.restart(|config| assert!(config.untracked.insert(Tool::Claude)));
        *fixture.config.kept.slow_from.lock().unwrap() = Some(0);
        assert_eq!(fixture.all().0, before - 3);
        fixture.restart(|_| ());
        assert_eq!(fixture.all().0, before);
    }

    #[test]
    fn nothing_is_read_again_without_a_reason() {
        let fixture = fixture();
        fixture.save();
        let scans = || fixture.config.kept.scans.swap(0, Ordering::Relaxed);
        scans();
        fixture.save();
        assert_eq!(scans(), 1);
        // Two reports with their graphs, today and the projects.
        fixture.sums();
        assert_eq!(scans(), 6);
        fixture.config.kept.lock().looked_at = None;
        fixture.without("old");
        fixture.sums();
        let first = scans();
        fixture.sums();
        assert_eq!((first, scans()), (7, 6));
    }

    /// Needs `TOKEN_MONITOR_TEST_SCANNER`. `TOKEN_MONITOR_TEST_SESSIONS` adds more sessions.
    #[test]
    #[ignore = "needs the pinned scanner"]
    fn deleted_logs_match_the_pinned_scanner() {
        let mut fixture = Fixture::new();
        *fixture.config.kept.logs.lock().unwrap() = None;
        let tools = Tool::ALL.into_iter();
        fixture.config.untracked = tools.filter(|tool| *tool != Tool::Claude).collect();
        fixture.config.scanner = std::env::var_os("TOKEN_MONITOR_TEST_SCANNER")
            .unwrap()
            .into();
        let cache = fixture.config.cache.clone();
        let folder = fixture.config.claude_home.join("projects/shop");
        for folder in [&cache, &folder] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let rates = json!({"models": {"claude-test": {
            "input_cost_per_token": 0.001, "output_cost_per_token": 0.002,
        }}});
        std::fs::write(cache.join("custom-pricing.json"), rates.to_string()).unwrap();
        let line = |session: &str, turn: u64, ago: u64, input: u64, model: &str| {
            let day = fixture.day(ago).unwrap().and_hms_opt(0, 0, turn as u32);
            let time = Local.from_local_datetime(&day.unwrap()).unwrap();
            let id = format!("{session}-{turn}");
            let line = json!({"timestamp": time.to_rfc3339(), "type": "assistant",
                "sessionId": session, "uuid": id, "requestId": id, "cwd": "C:/work/shop",
                "message": {"id": id, "role": "assistant", "model": model, "content": [],
                    "usage": {"input_tokens": input, "output_tokens": 5}}});
            format!("{line}\n")
        };
        let path = |id: &str| folder.join(format!("{id}.jsonl"));
        let [old, both, fork] = [1, 2, 3].map(|n| format!("00000000-0000-4000-8000-{n:012}"));
        let old_log = line(&old, 1, 40, 100, "claude-test") + &line(&old, 2, 39, 20, "other");
        let first = line(&both, 1, 1, 30, "claude-test");
        let both_log = first.clone() + &line(&both, 2, 0, 40, "claude-test");
        std::fs::write(path(&old), &old_log).unwrap();
        std::fs::write(path(&both), &both_log).unwrap();
        let more = std::env::var("TOKEN_MONITOR_TEST_SESSIONS").map_or(0, |n| n.parse().unwrap());
        for n in 10..10 + more {
            let id = format!("00000000-0000-4000-8000-{n:012}");
            let turns: String = (0..4)
                .map(|turn| line(&id, turn, n % 200 + turn, 7, "claude-test"))
                .collect();
            std::fs::write(path(&id), turns).unwrap();
        }
        let before = fixture.sums();
        for name in ["first look", "next look"] {
            let start = Instant::now();
            fixture.save();
            println!("{name}: {:?}", start.elapsed());
        }
        let file = std::fs::metadata(fixture.config.state_root().join(FILE)).unwrap();
        println!("file: {} bytes", file.len());
        assert_eq!(fixture.sums(), before);
        assert_eq!(before[2].0, 210 + more * 48);
        // The fork begins with a message of the other session, which the scanner counts once.
        let session = format!(r#""sessionId":"{both}""#);
        let copy = first.replace(&session, &session.replace(&both, &fork));
        assert_ne!(copy, first);
        let fork_log = copy + &line(&fork, 3, 0, 50, "claude-test");
        std::fs::write(path(&fork), &fork_log).unwrap();
        let before = fixture.sums();
        assert_eq!(before[2].0, 210 + more * 48 + 55);
        fixture.save();
        for ids in [vec![&old, &both], vec![&fork]] {
            for id in &ids {
                std::fs::remove_file(path(id)).unwrap();
                assert_eq!(fixture.sums(), before);
            }
            fixture.save();
            assert_eq!(fixture.gone(), ids.len());
            for (id, log) in [(&old, &old_log), (&both, &both_log), (&fork, &fork_log)] {
                std::fs::write(path(id), log).unwrap();
            }
            fixture.save();
            assert_eq!((fixture.sums(), fixture.gone()), (before, 0));
        }
    }

    #[test]
    fn a_report_by_session_folds_into_the_one_by_model() {
        let row = |id: &str, input: i64, timed: Option<u64>| {
            let mut row = json!({"client": "codex", "sessionId": id, "model": "gpt-test",
                "input": input, "output": 2, "cacheRead": 3, "cacheWrite": 4, "cost": 0.5});
            if let Some(timed) = timed {
                row["performance"] = json!({"timedTokens": timed, "timedOutputTokens": 1,
                    "totalDurationMs": 10, "msPer1KTokens": 1.5});
            }
            row
        };
        let report = json!({"groupBy": "client,session,model",
            "entries": [row("a", 1, None), row("b", 5, Some(7)), row("c", 6, Some(8)),
                {"client": "codex", "sessionId": "bad", "model": "gpt-test", "input": "bad"}]});
        let bytes = report.to_string();
        let report: SessionReports = serde_json::from_str(&bytes).unwrap();
        assert!(report.partial());
        assert_eq!(report.seen()[&Tool::Codex].len(), 3);
        let folded = by_model(report.entries.as_deref().unwrap(), None);
        let expected = json!({"groupBy": "client,model", "entries": [{
            "client": "codex", "model": "gpt-test", "input": 12, "output": 6, "cacheRead": 9,
            "cacheWrite": 12, "reasoning": 0, "cost": 1.5,
            "performance": {"timedTokens": 15, "timedOutputTokens": 2,
                "timedReasoningTokens": null, "totalDurationMs": 20},
        }]});
        assert_eq!(serde_json::to_value(folded).unwrap(), expected);
    }
}
