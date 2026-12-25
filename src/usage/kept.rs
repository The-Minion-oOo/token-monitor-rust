//! Keeps the usage of sessions whose logs are gone and of tools that aren't tracked any more.
//!
//! Every few minutes the usage of each session is saved by day, project and model. A report then
//! gets what is saved of the sessions that no log has now. A session that has a log always counts
//! from its log, so nothing counts twice, and a correction in a log replaces what was saved.

use super::{
    Config, Report, ReportEntry, SESSION_WORKSPACE_GROUP, SessionTime, Tokens, Tool, Workspace,
    graph_command, read_bytes, read_json, read_live, report_command,
};
use crate::history;
use crate::profile_json;
use crate::scanner_report::{Graph, WindowBatch};
use chrono::{Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub(crate) const FILE: &str = "kept-sessions.json";
const VERSION: u8 = 1;
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
/// How often the usage of the sessions is saved while there is activity.
pub(super) const INTERVAL: Duration = super::wait_millis(300_000);
/// A missing session is looked for again only after this time.
const LOOK_AGAIN: Duration = super::wait_millis(30_000);
/// Some sessions have usage without a date. All of their days are read only this often.
const READ_ALL_AGAIN: Duration = super::wait_millis(1_800_000);
/// A process can only be given a command of 32,767 characters on Windows.
const MAX_WINDOWS: usize = 365;
const EVERYTHING: &str = "all";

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
    day: NaiveDate,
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
    scope: String,
    zone: String,
    tracked: BTreeSet<Tool>,
    through: Option<NaiveDate>,
    names: Vec<String>,
    /// The project folders that the scanner found for its keys.
    folders: BTreeMap<String, String>,
    /// The folders each tool was read from at the last look, and the running distributions.
    #[serde(default)]
    sources: BTreeMap<Tool, BTreeSet<String>>,
    #[serde(default)]
    distributions: BTreeSet<String>,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
    rows: Vec<SavedRow>,
}

/// Day, project, model, the five kinds of tokens, cost, price and messages.
type SavedRow = (NaiveDate, Option<usize>, usize, [u64; 5], f64, Price, u64);

#[derive(Default)]
struct State {
    /// Whether this run of the collector uses the file.
    open: bool,
    revision: uuid::Uuid,
    scope: String,
    zone: String,
    tracked: BTreeSet<Tool>,
    through: Option<NaiveDate>,
    folders: BTreeMap<Arc<str>, String>,
    sources: BTreeMap<Tool, BTreeSet<String>>,
    distributions: BTreeSet<String>,
    sessions: BTreeMap<Tool, BTreeMap<String, Kept>>,
    /// Tools that were switched off since the last look. They are read once more.
    leaving: BTreeSet<Tool>,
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
    state: Mutex<State>,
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
}

fn includes(first: Option<NaiveDate>, last: Option<NaiveDate>, day: NaiveDate) -> bool {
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
    fn seen(&self) -> Option<Seen<'_>>;
    fn add(&mut self, additions: Vec<Addition>);
}

impl Report {
    fn add_kept(&mut self, addition: Addition) {
        let by_project = self.group_by == SESSION_WORKSPACE_GROUP;
        let mut added = BTreeSet::new();
        for ((tool, id), kept) in addition.sessions {
            let project = |row: &Row| row.workspace.clone().filter(|_| by_project);
            for ((_, workspace, model), used) in
                sums(&kept.rows, |row| (None, project(row), row.model.clone()))
            {
                added.extend(workspace.clone());
                let input = i64::try_from(used.tokens.input).unwrap_or(i64::MAX);
                self.entries.push(ReportEntry {
                    client: tool,
                    session_id: (!id.is_empty()).then(|| id.clone()),
                    model: model.to_string(),
                    workspace_key: workspace.map(|key| key.to_string()),
                    input,
                    output: used.tokens.output,
                    cache_read: used.tokens.cache_read,
                    cache_write: used.tokens.cache_write,
                    reasoning: used.tokens.reasoning,
                    performance: None,
                    cost: Some(used.cost),
                    message_count: Some(used.messages),
                });
            }
            if !id.is_empty() {
                self.sessions.push(SessionTime {
                    client: tool,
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
                seen.entry(entry.client).or_default().insert(id);
            }
        }
    }
}

impl Completed for serde_json::Result<Report> {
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
                let Tokens {
                    input,
                    output,
                    cache_read,
                    cache_write,
                    reasoning,
                } = row.tokens;
                days.entry(row.day).or_default().push(json!({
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
        let Some(contributions) = graph["contributions"].as_array_mut() else {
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

/// A row of a report by session and model. Only these fields of the report are used.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionRow<'a> {
    #[serde(borrow)]
    client: Cow<'a, str>,
    #[serde(borrow)]
    session_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    model: Cow<'a, str>,
    input: i64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    #[serde(default)]
    reasoning: u64,
    cost: f64,
    performance: Option<Timed>,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Timed {
    timed_tokens: Option<u64>,
    timed_output_tokens: Option<u64>,
    timed_reasoning_tokens: Option<u64>,
    total_duration_ms: Option<u64>,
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
    cost: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    performance: Option<Timed>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionRows<'a> {
    #[serde(borrow)]
    entries: Vec<SessionRow<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelRows<'a> {
    group_by: &'static str,
    entries: Vec<ModelRow<'a>>,
}

/// Either one report or one for each window.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionReports<'a> {
    #[serde(borrow)]
    entries: Option<Vec<SessionRow<'a>>>,
    #[serde(borrow, default)]
    windows: BTreeMap<String, SessionRows<'a>>,
    schema_version: Option<u8>,
}

impl SessionReports<'_> {
    fn seen(&self) -> Seen<'_> {
        let mut seen = Seen::new();
        let windows = self.windows.values().flat_map(|report| &report.entries);
        for row in self.entries.iter().flatten().chain(windows) {
            let id = row.session_id.as_deref().filter(|id| !id.is_empty());
            if let Some((tool, id)) = tool(&row.client).zip(id) {
                seen.entry(tool).or_default().insert(id);
            }
        }
        seen
    }
}

fn tool(client: &str) -> Option<Tool> {
    let id = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(client);
    super::scanner_tool(id).ok()
}

/// Adds up the rows of the sessions, so the report is the same as one by model.
fn by_model<'a>(rows: &'a [SessionRow<'a>], addition: Option<&'a Addition>) -> ModelRows<'a> {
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
                cost: 0.0,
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
        sum.cost += row.cost;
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
        add(ModelRow {
            client: &row.client,
            model: &row.model,
            input: row.input,
            output: row.output,
            cache_read: row.cache_read,
            cache_write: row.cache_write,
            reasoning: row.reasoning,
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
            cost: row.cost,
            performance: None,
        });
    }
    ModelRows {
        group_by: "client,model",
        entries,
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
    fn key(entry: &ReportEntry) -> Option<Key> {
        let id = (entry.session_id.as_deref()).filter(|_| entry.client != Tool::Reasonix);
        // These follow their own choice and their recordings.
        let task = id.is_some_and(|id| super::codex_work::thread(id).is_some());
        (!task).then(|| (entry.client, id.unwrap_or_default().to_owned()))
    }

    fn read_days(&mut self, day: NaiveDate, report: Report) -> Stopped {
        self.days.insert(day);
        for workspace in report.workspaces {
            if let Some(path) = workspace.path {
                let key = self.name(&workspace.workspace_key);
                self.folders.insert(key, path);
            }
        }
        for entry in report.entries {
            let Some(key) = Self::key(&entry) else {
                continue;
            };
            let tokens = entry.tokens()?;
            let row = Row {
                day,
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

    fn read_totals(&mut self, report: Report) -> Stopped {
        let mut times: HashMap<_, _> = (report.sessions.into_iter())
            .map(|time| ((time.client, time.session_id.clone()), time))
            .collect();
        for entry in report.entries {
            let Some(key) = Self::key(&entry) else {
                continue;
            };
            let used = Used {
                tokens: entry.tokens()?,
                cost: entry.cost.filter(|cost| *cost > 0.0).unwrap_or(0.0),
                messages: entry.message_count.unwrap_or(0),
            };
            let model = self.name(&entry.model);
            let (_, models) = self.totals.entry(key).or_insert_with_key(|key| {
                let time = times.remove(key);
                let kept = Kept {
                    first_ms: time.as_ref().and_then(|time| time.first_active_ms),
                    last_ms: time.as_ref().and_then(|time| time.last_active_ms),
                    parent: time.and_then(|time| time.parent_session_id),
                    ..Default::default()
                };
                (kept, BTreeMap::new())
            });
            models.entry(model).or_default().add(&used);
        }
        Ok(())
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

/// How the archive runs the scanner. Every read leaves out what the archive adds.
struct Scan<'a, C> {
    config: &'a Config,
    zone: &'a str,
    cancelled: &'a C,
}

impl<C: Fn() -> bool> Scan<'_, C> {
    fn windows(&self, days: &[NaiveDate], totals: bool, found: &mut Found) -> Stopped {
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
        let mut windows = batch.windows;
        let missing = "The scanner did not return all session usage.";
        if totals {
            found.read_totals(windows.remove(EVERYTHING).ok_or(missing)?)?;
        }
        for (i, &day) in days.iter().enumerate() {
            found.read_days(day, windows.remove(&format!("d{i}")).ok_or(missing)?)?;
        }
        Ok(())
    }

    fn graph(&self, from: Option<(NaiveDate, NaiveDate)>) -> Result<Graph, &'static str> {
        let mut command = graph_command(self.config, self.zone);
        if let Some((first, last)) = from {
            let days = [first.to_string(), last.to_string()];
            command.args(["--since", &days[0], "--until", &days[1]]);
        }
        let limit = super::REPORT_LIMIT;
        read_live(self.config, command, limit, read_bytes, self.cancelled)?
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .ok_or("The scanner returned an unreadable usage graph.")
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
fn source(config: &Config, tool: Tool) -> Option<Arc<str>> {
    let sources = config.history_sources();
    match tool {
        Tool::Cursor => sources.cursor,
        Tool::Antigravity => sources.antigravity,
        Tool::Amp => sources.amp,
        _ => None,
    }
    .map(Arc::from)
}

impl Archive {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Reads the file, or stops using it when deleted usage isn't kept.
    pub(super) fn open(&self, config: &Config) {
        let mut state = self.lock();
        *state = State::default();
        if !config.preserve_deleted {
            return;
        }
        let path = config.state_root().join(FILE);
        let saved = match load(&path) {
            Ok(saved) => saved,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Saved::default(),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                if profile_json::set_aside(&path).is_err() {
                    return;
                }
                Saved::default()
            }
            // Another version wrote it, or it can't be read now. It stays as it is.
            Err(_) => return,
        };
        state.take(saved);
        state.open = true;
        let tracked = &state.tracked;
        state.leaving = (tracked.iter().copied())
            .filter(|&tool| !config.tracks(tool))
            .collect();
    }

    pub(super) fn is_open(&self) -> bool {
        self.lock().open
    }

    /// Saves the usage of the sessions as the logs have it now.
    pub(super) fn update(
        &self,
        config: &Config,
        zone: &str,
        cancelled: impl Fn() -> bool,
    ) -> Stopped {
        let mut state = self.lock();
        if !state.open {
            return Ok(());
        }
        let scan = Scan {
            config,
            zone,
            cancelled: &cancelled,
        };
        state.look(&scan, Local::now().date_naive())
    }

    /// Completes a report that the scanner returned for these arguments.
    fn complete<T: Completed>(
        &self,
        scan: &Scan<'_, impl Fn() -> bool>,
        request: &Request,
        report: &mut T,
    ) -> Stopped {
        let additions = self.additions(scan, request, report.seen())?;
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
    ) -> Result<Vec<Addition>, &'static str> {
        let mut state = self.lock();
        let state = &mut *state;
        if !state.open {
            return Ok(Vec::new());
        }
        let tools = scanned(scan.config);
        if let Some(seen) = &seen {
            for (tool, ids) in seen {
                for (id, kept) in state.sessions.get_mut(tool).into_iter().flatten() {
                    kept.gone &= !ids.contains(id.as_str());
                }
            }
        }
        let is_seen = |tool: Tool, id: &str| {
            (seen.as_ref()).is_some_and(|seen| seen.get(&tool).is_some_and(|ids| ids.contains(id)))
        };
        let current: HashMap<_, _> = [Tool::Cursor, Tool::Antigravity, Tool::Amp]
            .map(|tool| (tool, source(scan.config, tool)))
            .into();
        let current = |tool: Tool, kept: &Kept| match current.get(&tool) {
            Some(current) => current.is_some() && *current == kept.source,
            None => true,
        };
        let used = |row: &Row| {
            let mut windows = request.windows.iter();
            windows.any(|(_, first, last)| includes(*first, *last, row.day))
        };
        // A session that is missing can also have moved to another day, so look once.
        let missing = |state: &State| {
            seen.is_some()
                && state.sessions.iter().any(|(&tool, sessions)| {
                    tools.contains(&tool)
                        && sessions.iter().any(|(id, kept)| {
                            !kept.gone
                                && !id.is_empty()
                                && !is_seen(tool, id)
                                && current(tool, kept)
                                && kept.rows.iter().any(used)
                        })
                })
        };
        // A graph names no sessions, so the first one of a run needs a look too.
        let unknown = request.graph && state.looked_at.is_none() && !state.sessions.is_empty();
        let in_vain = (state.in_vain_at).is_some_and(|at| at.elapsed() < LOOK_AGAIN);
        if !state.leaving.is_empty() || unknown || (!in_vain && missing(state)) {
            let day = Local::now().date_naive();
            let looked = state.look(scan, day);
            state.in_vain_at = missing(state).then(Instant::now);
            if (scan.cancelled)() {
                return looked.and(Err(super::STOPPED));
            }
        }
        let unclear = missing(state);
        let mut additions = Vec::new();
        for (window, first, last) in &request.windows {
            let mut addition = Addition {
                window: window.clone(),
                ..Default::default()
            };
            for (&tool, sessions) in &state.sessions {
                let tracked = scan.config.tracks(tool);
                for (id, kept) in sessions {
                    let counts = if tracked {
                        // What has just been looked for and isn't there counts from here too.
                        !id.is_empty()
                            && tools.contains(&tool)
                            && !is_seen(tool, id)
                            && (kept.gone || unclear)
                    } else {
                        true
                    };
                    if !counts || !current(tool, kept) {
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
}

impl Kept {
    fn clone_without_rows(&self) -> Self {
        Self {
            first_ms: self.first_ms,
            last_ms: self.last_ms,
            parent: self.parent.clone(),
            source: self.source.clone(),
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

    /// Makes the days add up to the whole session. Usage without a date goes to the last day.
    fn settle(&mut self, totals: &BTreeMap<Arc<str>, Used>, today: NaiveDate) {
        let last = self.rows.iter().map(|row| row.day).max();
        let active = (self.last_ms)
            .filter(|&ms| ms > 0)
            .and_then(|ms| Local.timestamp_millis_opt(ms).single())
            .map(|time| time.date_naive().min(today));
        let last = last.or(active).unwrap_or(today);
        let project =
            (self.rows.iter().max_by_key(|row| row.day)).and_then(|row| row.workspace.clone());
        let known = self.models();
        self.rows.retain(|row| totals.contains_key(&row.model));
        for (model, total) in totals {
            let sum = known.get(model).copied().unwrap_or_default();
            if let Some(rest) = less(total.tokens, sum.tokens) {
                if rest.total() > 0 {
                    self.rows.push(Row {
                        day: last,
                        workspace: project.clone(),
                        model: model.clone(),
                        tokens: rest,
                        cost: 0.0,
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

/// What a day has of a model. Today it also counts in which project, because another session can
/// use the same model there at the same time.
type Place = (NaiveDate, Arc<str>, Option<Arc<str>>);

fn place(row: &Row, today: NaiveDate) -> Place {
    let project = row.workspace.clone().filter(|_| row.day >= today);
    (row.day, row.model.clone(), project)
}

impl State {
    fn take(&mut self, saved: Saved) {
        self.revision = saved.revision;
        self.scope = saved.scope;
        self.zone = saved.zone;
        self.tracked = saved.tracked;
        self.through = saved.through;
        let names: Vec<Arc<str>> = saved.names.into_iter().map(Arc::from).collect();
        self.folders = (names.iter())
            .filter_map(|name| Some((name.clone(), saved.folders.get(&**name)?.clone())))
            .collect();
        self.sources = saved.sources;
        self.distributions = saved.distributions;
        self.sessions.clear();
        let name = |at: usize| names.get(at).cloned();
        for session in saved.sessions {
            let rows = session.rows.into_iter();
            let kept = Kept {
                first_ms: session.first,
                last_ms: session.last,
                parent: session.parent,
                source: session.source.and_then(name),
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

    /// Reads the logs and replaces what is saved of every session that they have.
    fn look(&mut self, scan: &Scan<'_, impl Fn() -> bool>, today: NaiveDate) -> Stopped {
        if !self.leaving.is_empty() {
            let config = scan.only(&self.leaving);
            let last = Scan {
                config: &config,
                ..*scan
            };
            let (tools, through) = (scanned(&config), self.through);
            // Without its logs, what was saved until now is the best there is.
            let read = self.look_at(&last, &tools, today);
            if (scan.cancelled)() {
                return read;
            }
            self.through = through;
            self.leaving.clear();
        }
        let tools = scanned(scan.config);
        self.look_at(scan, &tools, today)?;
        self.tracked = tools;
        self.scope = scan.config.source_key();
        self.distributions = scan.config.wsl_sources.mounted();
        self.looked_at = Some(Instant::now());
        // Another running app may have saved more. What it has is as new as this.
        let _ = self.save(&scan.config.state_root());
        Ok(())
    }

    fn look_at(
        &mut self,
        scan: &Scan<'_, impl Fn() -> bool>,
        tools: &BTreeSet<Tool>,
        today: NaiveDate,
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

        let mut live = BTreeMap::<Key, Kept>::new();
        let mut wide = BTreeSet::new();
        for (key, (kept, totals)) in &found.totals {
            let mut kept = kept.clone();
            let new = found.rows.get(key).cloned().unwrap_or_default();
            let old = self
                .sessions
                .get(&key.0)
                .and_then(|sessions| sessions.get(&key.1));
            kept.rows = new.clone();
            if !kept.adds_up(totals) {
                let old = old.into_iter().flat_map(|old| &old.rows);
                let old = old.filter(|row| !whole && !found.days.contains(&row.day));
                kept.rows.extend(old.cloned());
            }
            if !kept.adds_up(totals) || self.rough.contains(key) {
                wide.insert(key.clone());
            }
            live.insert(key.clone(), kept);
        }
        let missing: Vec<Key> = (self.sessions.iter())
            .filter(|(tool, _)| tools.contains(tool))
            .flat_map(|(&tool, sessions)| {
                let known = sessions.iter().filter(|(_, kept)| !kept.gone);
                known.map(move |(id, _)| (tool, id.clone()))
            })
            .filter(|key| !live.contains_key(key))
            .collect();
        let again = (self.read_all_at).is_none_or(|at| at.elapsed() >= READ_ALL_AGAIN);
        let new = wide.iter().any(|(tool, id)| {
            let known = self.sessions.get(tool);
            known.is_none_or(|sessions| !sessions.contains_key(id))
        });
        self.rough.clear();
        if !wide.is_empty() {
            if again || whole || !missing.is_empty() || new {
                read_all(scan, &wide, &mut live, &mut found)?;
                self.read_all_at = Some(Instant::now());
            } else {
                self.rough.clone_from(&wide);
            }
        }
        for (key, kept) in &mut live {
            let totals = &found.totals[key].1;
            if !kept.adds_up(totals) {
                kept.settle(totals, today);
            }
            kept.price(totals);
            kept.source = source(scan.config, key.0);
        }
        self.price(scan, &mut live, &mut found, &recent)?;

        // From here on nothing can fail any more.
        let mut gains = HashMap::<(Tool, Place), Tokens>::new();
        if !missing.is_empty() {
            for (key, kept) in &live {
                let old = self
                    .sessions
                    .get(&key.0)
                    .and_then(|sessions| sessions.get(&key.1));
                let mut before = HashMap::<Place, Tokens>::new();
                for row in old.into_iter().flat_map(|old| &old.rows) {
                    let sum = before.entry(place(row, today)).or_default();
                    let _ = sum.add(row.tokens);
                }
                let mut now = HashMap::<Place, Tokens>::new();
                for row in &kept.rows {
                    let _ = now.entry(place(row, today)).or_default().add(row.tokens);
                }
                for (place, tokens) in now {
                    let before = before.get(&place).copied().unwrap_or_default();
                    let gain = Tokens {
                        input: tokens.input.saturating_sub(before.input),
                        output: tokens.output.saturating_sub(before.output),
                        cache_read: tokens.cache_read.saturating_sub(before.cache_read),
                        cache_write: tokens.cache_write.saturating_sub(before.cache_write),
                        reasoning: tokens.reasoning.saturating_sub(before.reasoning),
                    };
                    let _ = gains.entry((key.0, place)).or_default().add(gain);
                }
            }
        }
        let moved = self.scope != scan.config.source_key();
        let claimed = Claimed::read(scan.config);
        let elsewhere = |id: &str| live.keys().any(|(_, other)| other == id);
        // A drive that isn't connected or a stopped distribution takes the logs with it.
        let mut sources = super::source_paths::reachable(scan.config);
        sources.retain(|tool, _| tools.contains(tool));
        let stopped = !(self.distributions).is_subset(&scan.config.wsl_sources.mounted());
        let away = |tool: Tool| {
            let known = self.sources.get(&tool);
            let found = sources.get(&tool);
            stopped || known.is_some_and(|known| !found.is_some_and(|now| known.is_subset(now)))
        };
        let away: BTreeSet<_> = tools.iter().copied().filter(|&tool| away(tool)).collect();
        for (tool, id) in missing {
            let superseded = id.len() >= 16 && elsewhere(&id);
            let Some(sessions) = self.sessions.get_mut(&tool) else {
                continue;
            };
            let Some(kept) = sessions.get_mut(&id) else {
                continue;
            };
            let same_source = kept.source == source(scan.config, tool);
            if id.is_empty() || superseded || claimed.has(tool, &id, &live) || moved {
                sessions.remove(&id);
                continue;
            }
            if !same_source {
                continue;
            }
            kept.gone = true;
            // Its log can still be there, so no other session took over its messages.
            if away.contains(&tool) {
                continue;
            }
            // Another log can have a copy of these messages, which counts there from now on.
            for row in &mut kept.rows {
                if let Some(gain) = gains.get_mut(&(tool, place(row, today))) {
                    row.give(gain);
                }
            }
            kept.rows
                .retain(|row| row.tokens.total() > 0 || row.cost > 0.0);
            if kept.rows.is_empty() {
                sessions.remove(&id);
            }
        }
        for ((tool, id), kept) in live {
            self.sessions.entry(tool).or_default().insert(id, kept);
        }
        self.sessions.retain(|_, sessions| !sessions.is_empty());
        self.folders.append(&mut found.folders);
        self.sources.retain(|tool, _| !tools.contains(tool));
        self.sources.append(&mut sources);
        self.zone = scan.zone.to_owned();
        self.through = Some(today);
        Ok(())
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
                old.day == row.day
                    && old.model == row.model
                    && old.workspace == row.workspace
                    && old.tokens == row.tokens
                    && (old.cost > 0.0) == (row.cost > 0.0)
            };
            old.rows.iter().find(same).map(|old| old.price)
        };
        let mut open = false;
        for (key, kept) in live.iter_mut() {
            for row in &mut kept.rows {
                let price = (found.prices.get(&(row.day, key.0, row.model.clone()))).copied();
                match price.or_else(|| known(key, row)) {
                    Some(price) => row.price = price,
                    None => open = true,
                }
            }
        }
        if !open {
            return Ok(());
        }
        let range = recent.first().copied().zip(recent.last().copied());
        let graph = scan.graph(range)?;
        found.read_prices(&graph);
        for (key, kept) in live {
            for row in &mut kept.rows {
                let price = found.prices.get(&(row.day, key.0, row.model.clone()));
                if let Some(&price) = price {
                    row.price = price;
                }
            }
        }
        Ok(())
    }

    fn save(&mut self, root: &Path) -> io::Result<()> {
        std::fs::create_dir_all(root)?;
        let _lock = history::lock(root)?;
        let path = root.join(FILE);
        match load(&path) {
            Ok(saved) if saved.revision != self.revision => {
                self.take(saved);
                return Ok(());
            }
            Ok(saved) if self.is(&saved) => return Ok(()),
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        loop {
            let saved = self.saved(uuid::Uuid::new_v4());
            let bytes = serde_json::to_vec(&saved)?;
            if bytes.len() as u64 <= FILE_LIMIT {
                profile_json::write_bytes(&path, bytes, FILE_LIMIT)?;
                self.revision = saved.revision;
                return Ok(());
            }
            if !self.shrink() {
                return Err(io::ErrorKind::InvalidData.into());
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
            scope: self.scope.clone(),
            zone: self.zone.clone(),
            tracked: self.tracked.clone(),
            through: self.through,
            names,
            folders,
            sources: self.sources.clone(),
            distributions: self.distributions.clone(),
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
    /// Leaves out what another session has now, and takes it from `gain`.
    fn give(&mut self, gain: &mut Tokens) {
        let before = self.tokens.total();
        for (own, gain) in [
            (&mut self.tokens.input, &mut gain.input),
            (&mut self.tokens.output, &mut gain.output),
            (&mut self.tokens.cache_read, &mut gain.cache_read),
            (&mut self.tokens.cache_write, &mut gain.cache_write),
            (&mut self.tokens.reasoning, &mut gain.reasoning),
        ] {
            let part = (*own).min(*gain);
            *own -= part;
            *gain -= part;
        }
        if before > 0 {
            self.cost *= self.tokens.total() as f64 / before as f64;
        }
    }
}

/// Reads every day on which these sessions can have been used.
fn read_all(
    scan: &Scan<'_, impl Fn() -> bool>,
    keys: &BTreeSet<Key>,
    live: &mut BTreeMap<Key, Kept>,
    found: &mut Found,
) -> Stopped {
    let config = scan.only(&keys.iter().map(|(tool, _)| *tool).collect());
    let scan = Scan {
        config: &config,
        ..*scan
    };
    let graph = scan.graph(None)?;
    found.read_prices(&graph);
    let days: BTreeSet<_> = (graph.contributions.iter())
        .filter(|day| !day.clients.is_empty() && !found.days.contains(&day.date))
        .map(|day| day.date)
        .collect();
    let days: Vec<_> = days.into_iter().collect();
    for days in days.chunks(MAX_WINDOWS) {
        scan.windows(days, false, found)?;
    }
    for key in keys {
        if let Some(kept) = live.get_mut(key) {
            kept.rows = found.rows.get(key).cloned().unwrap_or_default();
        }
    }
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

fn load(path: &Path) -> io::Result<Saved> {
    #[derive(Deserialize)]
    struct Version {
        version: u8,
    }
    let bytes = std::fs::read(path)?;
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let version: Version = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if version.version != VERSION {
        return Err(io::Error::other("The kept usage has another format"));
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid())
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
    let request = Request::read(&arguments).filter(|_| config.kept.is_open());
    let Some(request) = request else {
        return read_live(config, command, limit, read, cancelled);
    };
    let scan = Scan {
        config,
        zone: &request.zone,
        cancelled,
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
    let bytes = read_live(config, command, limit, read_bytes, cancelled)?
        .map_err(|_| super::UNREADABLE_OUTPUT)?;
    let reports: SessionReports<'_> =
        serde_json::from_slice(&bytes).map_err(|_| super::UNREADABLE_OUTPUT)?;
    let additions = config
        .kept
        .additions(&scan, &request, Some(reports.seen()))?;
    let addition = |name: Option<&str>| {
        let mut additions = additions.iter();
        additions.find(|addition| addition.window.as_deref() == name)
    };
    let folded = match &reports.entries {
        Some(rows) => serde_json::to_vec(&by_model(rows, addition(None))),
        None => {
            let windows: BTreeMap<_, _> = (reports.windows.iter())
                .map(|(name, report)| (name, by_model(&report.entries, addition(Some(name)))))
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
}

#[cfg(test)]
impl Archive {
    pub(super) fn generated(&self, config: &Config, arguments: &[OsString]) -> Option<Vec<u8>> {
        let logs = self.logs.lock().unwrap();
        let logs: Vec<_> = (logs.as_ref()?.iter())
            .filter(|log| config.tracks(log.tool))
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
                Some(day) => includes(first, last, day),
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
                let session = json!({"client": log.tool.id(), "sessionId": log.id});
                sessions.insert((log.tool, log.id), session);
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
                let Some(day) = log.day.filter(|day| includes(first, last, *day)) else {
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
    use chrono::Days;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Fixture {
        root: tempfile::TempDir,
        config: Config,
        calendar: Calendar,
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
                root,
                config,
                calendar,
            }
        }

        fn logs(&self) -> Vec<Log> {
            self.config.kept.logs.lock().unwrap().clone().unwrap()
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
            kept.update(&self.config, &self.calendar.zone, || false)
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
            assert!(life.today.is_some() && life.overview.is_some());
            let recent = scan_recent_models(config, calendar, || false).unwrap();
            assert!(recent.graph_matched && recent.ranges.len() == 4);
            let today = scan_today(config, calendar, &AtomicBool::new(false), false).unwrap();
            assert_eq!(today.snapshot.total, sum(&recent.today).0);
            let range = ProjectRange::AllTime;
            let projects = project_entries(config, calendar, range, || false).unwrap();
            let rows = projects.entries.iter();
            let tokens: u64 = rows.map(|row| row.input as u64 + row.output).sum();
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
        let fixture = fixture();
        // The fork has the messages of the first session too, which count there.
        fixture.add(fixture.log("fork", 0, 11, 0.11));
        fixture.save();
        let before = fixture.all();
        fixture.without("both");
        fixture.add(fixture.log("fork", 1, 30, 0.25));
        fixture.add(fixture.log("fork", 0, 40, 0.5));
        fixture.save();
        assert_eq!(fixture.all(), before);
        // Another project of today is no copy.
        fixture.without("fork");
        fixture.add(Log {
            project: "blog",
            ..fixture.log("other", 0, 51, 0.5)
        });
        fixture.save();
        assert_eq!(fixture.all().0, before.0 + 51);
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
    fn the_days_of_a_session_add_up_to_it() {
        let fixture = fixture();
        // The scanner reports usage without a date only for all time.
        fixture.add(Log {
            day: None,
            ..fixture.log("old", 0, 8, 0.08)
        });
        let mut logs = fixture.logs();
        fixture.save();
        fixture.without("old");
        assert_eq!(fixture.all().0, 205);
        assert_eq!(fixture.all().1, 183);
        // New prices count for every day.
        for log in &mut logs {
            log.cost *= 2.0;
        }
        fixture.set(logs);
        fixture.save();
        fixture.without("old");
        assert_eq!(fixture.all().0, 205);
        assert_eq!(fixture.all().1, 366);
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
            };
            config.kept.lock().look(&scan, day(today)).unwrap();
        };
        let used = |first: &str, last: &str| -> u64 {
            let group = super::super::SESSION_GROUP;
            let days = ["--since", first, "--until", last];
            let command = report_command(config, zone, group, days);
            let read = read_json::<Report>;
            let report = read_with_sources(config, command, 1 << 20, read, || false);
            let rows = report.unwrap().unwrap().entries;
            rows.iter().map(|row| row.input as u64).sum()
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
        // Sessions of a folder that was taken out aren't deleted ones.
        let extra = fixture.root.path().join("extra");
        fixture.without("old");
        fixture.restart(|config| drop(config.extra_roots.insert(Tool::Codex, vec![extra])));
        assert_eq!(fixture.all().0, before - 120);
        let path = fixture.config.state_root().join(FILE);
        let saved = std::fs::read(&path).unwrap();
        fixture.restart(|config| config.preserve_deleted = false);
        assert_eq!(fixture.all().0, 7);
        fixture.save();
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        fixture.restart(|config| config.preserve_deleted = true);
        assert_eq!(fixture.all().0, before - 120);

        std::fs::write(&path, r#"{"version":1,"sessions":3}"#).unwrap();
        fixture.restart(|_| ());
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
        history::clear(&fixture.config.state_root()).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_second_running_app_and_a_full_file_lose_nothing_else() {
        let fixture = fixture();
        fixture.save();
        let mut second = Fixture::new();
        second.config = fixture.config.clone();
        second.config.kept = Arc::default();
        second.set(fixture.logs());
        second.config.kept.open(&second.config);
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
            assert!((kept.update(&fixture.config, &fixture.calendar.zone, || false)).is_err());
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
                None => drop((fixture.config.kept.lock().distributions).insert("Linux".into())),
            }
            fixture.without("both");
            // The other session goes on in the same project with the same model.
            fixture.add(log(&fixture, "here", 0, 25, 0.25));
            fixture.save();
            let more = |(tokens, cost, unpriced): Sum| (tokens + 25, cost + 25, unpriced);
            for restart in [false, true] {
                if restart {
                    fixture.restart(|_| ());
                }
                let sums = fixture.sums();
                assert_eq!((sums[0], sums[2]), (more(today), more(all)), "{tool:?}");
            }
            // It is back, with what was used on it in the meantime.
            if let Some(drive) = &drive {
                std::fs::create_dir(drive).unwrap();
            }
            fixture.add(log(&fixture, "both", 1, 30, 0.25));
            fixture.add(log(&fixture, "both", 0, 41, 0.51));
            for _ in 0..2 {
                let (tokens, cost, unpriced) = more(all);
                assert_eq!(fixture.all(), (tokens + 1, cost + 1, unpriced));
                fixture.save();
            }
            assert_eq!(fixture.gone(), 0);
        }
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
            "entries": [row("a", 1, None), row("b", 5, Some(7)), row("c", 6, Some(8))]});
        let bytes = report.to_string();
        let report: SessionReports<'_> = serde_json::from_str(&bytes).unwrap();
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
