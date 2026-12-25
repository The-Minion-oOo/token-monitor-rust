//! The year behind the recap. Every figure a chapter shows is computed here, once, from the
//! usage of each day and the sessions. The thresholds are those of Javis's recap.

pub(crate) mod formations;

use crate::scanner_report::{Graph, shared_model_label};
use crate::usage::WorkReport;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;

pub(crate) const CLOCK_BINS: usize = 144;
/// Less than this, in US dollars, would be written as zero.
pub(crate) const LEAST_MONEY: f64 = 0.005;
/// Below this a chart of start times says more about chance than habit.
const MIN_CLOCK_SESSIONS: usize = 20;
const MAX_PROJECTS: usize = 6;
const PEAK_SESSIONS: usize = 4;
/// The invitation needs as many active days as the recap needs to choose a year by itself.
pub(crate) const MIN_ACTIVE_DAYS: usize = 7;

/// Amounts by tool or model.
type Mix = BTreeMap<String, f64>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Records {
    /// The most sessions at once.
    pub sessions: f64,
    pub longest_ms: f64,
}

/// What the scanner told about this computer.
pub(crate) struct Report {
    pub history: History,
    pub sessions: Vec<Session>,
}

/// What a year's recap can only learn during that year.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct YearNote {
    pub last_day: NaiveDate,
    pub max_concurrent: f64,
    pub longest_ms: f64,
}

pub(crate) type Notes = BTreeMap<i32, YearNote>;

/// The most sessions at once and the longest run are lifetime figures that cannot be split by
/// year afterwards, so a year's are noted while it is still all there is.
pub(crate) fn year_note(
    [first, last_day]: [NaiveDate; 2],
    records: Records,
) -> Option<(i32, YearNote)> {
    let note = YearNote {
        last_day,
        max_concurrent: records.sessions,
        longest_ms: records.longest_ms,
    };
    (first.year() == last_day.year()).then_some((first.year(), note))
}

/// The notes of several devices as one. A year has none as long as one of its devices could
/// have done better.
pub(crate) fn shared_notes(devices: &[(&History, Notes)]) -> Notes {
    let years = devices.iter().flat_map(|(_, notes)| notes.keys());
    let note = |&year: &i32| {
        let mut shared: Option<YearNote> = None;
        for (history, notes) in devices {
            let used = |day: &&Day| day.tokens > 0.0 && day.date.year() <= year;
            let Some(last) = history.days.iter().rfind(used) else {
                continue;
            };
            let note = notes.get(&year).filter(|note| note.last_day >= last.date)?;
            shared = Some(shared.map_or(*note, |best| YearNote {
                last_day: best.last_day.max(note.last_day),
                max_concurrent: best.max_concurrent.max(note.max_concurrent),
                longest_ms: best.longest_ms.max(note.longest_ms),
            }));
        }
        Some((year, shared?))
    };
    years.filter_map(note).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Day {
    pub date: NaiveDate,
    pub tokens: f64,
    pub cost: f64,
    unpriced: f64,
    active_ms: f64,
    read: f64,
    write: f64,
    output: f64,
    unclassified: f64,
    pub tools: Mix,
    pub tool_costs: Mix,
    pub models: Mix,
    model_costs: Mix,
}

impl Day {
    fn new(date: NaiveDate) -> Self {
        Self {
            date,
            tokens: 0.0,
            cost: 0.0,
            unpriced: 0.0,
            active_ms: 0.0,
            read: 0.0,
            write: 0.0,
            output: 0.0,
            unclassified: 0.0,
            tools: Mix::new(),
            tool_costs: Mix::new(),
            models: Mix::new(),
            model_costs: Mix::new(),
        }
    }

    fn add(&mut self, other: &Self) {
        for (sum, amount) in [
            (&mut self.tokens, other.tokens),
            (&mut self.cost, other.cost),
            (&mut self.unpriced, other.unpriced),
            (&mut self.active_ms, other.active_ms),
            (&mut self.read, other.read),
            (&mut self.write, other.write),
            (&mut self.output, other.output),
            (&mut self.unclassified, other.unclassified),
        ] {
            *sum += amount;
        }
        for (sums, amounts) in [
            (&mut self.tools, &other.tools),
            (&mut self.tool_costs, &other.tool_costs),
            (&mut self.models, &other.models),
            (&mut self.model_costs, &other.model_costs),
        ] {
            for (id, amount) in amounts {
                bump(sums, id, *amount);
            }
        }
    }
}

/// One device's days, or the days of several devices together.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct History {
    pub days: Vec<Day>,
    /// Whether every day there ever was is among them.
    complete: bool,
    /// The tokens of each year by its months, for a history that may miss days.
    years: BTreeMap<i32, f64>,
    records: Option<Records>,
    /// The tokens of each device by day, when there are several.
    devices: Vec<(String, Vec<(NaiveDate, f64)>)>,
}

/// A session its owner began, or one automated run.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Session {
    pub automated: bool,
    pub title: String,
    pub tokens: f64,
    pub cost: f64,
    /// When it began, or else when it was last used.
    pub day: NaiveDate,
    /// The local minute of the day it began, when that is known.
    pub minute: Option<u32>,
    pub tool: String,
    pub project: String,
    pub subagents: bool,
}

fn number(value: &Value) -> f64 {
    let number = value.as_f64().unwrap_or(0.0);
    if number.is_finite() && number > 0.0 {
        number
    } else {
        0.0
    }
}

fn date(value: &Value) -> Option<NaiveDate> {
    value.as_str()?.get(..10)?.parse().ok()
}

fn month_of(day: NaiveDate) -> NaiveDate {
    crate::usage::month_start(day)
}

fn bump(mix: &mut Mix, id: &str, amount: f64) {
    if amount > 0.0 {
        if let Some(sum) = mix.get_mut(id) {
            *sum += amount;
        } else {
            mix.insert(id.to_owned(), amount);
        }
    }
}

fn sum_of(mix: &Mix) -> f64 {
    mix.values().sum()
}

/// The most used first, and equal ones by name.
fn ranked(mix: &Mix) -> Vec<(&str, f64)> {
    let mut rows: Vec<_> = mix
        .iter()
        .map(|(id, &amount)| (id.as_str(), amount))
        .collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| by_name(a.0, b.0)));
    rows
}

fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

/// A model's ID without its vendor, `:latest` and the date stamp.
fn short_model(id: &str) -> &str {
    let id = id.trim();
    let id = id.rsplit('/').next().unwrap_or(id);
    let id = match id.len().checked_sub(7) {
        Some(end) if id.is_char_boundary(end) && id[end..].eq_ignore_ascii_case(":latest") => {
            &id[..end]
        }
        _ => id,
    };
    match id.len().checked_sub(9) {
        Some(end)
            if id.is_char_boundary(end)
                && id[end..].starts_with("-20")
                && id[end + 1..].bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            &id[..end]
        }
        _ => id,
    }
}

fn is_named(id: &str) -> bool {
    let bare = id.strip_prefix('<').unwrap_or(id);
    let bare = bare.strip_suffix('>').unwrap_or(bare);
    !id.is_empty()
        && !bare.eq_ignore_ascii_case("unknown")
        && !bare.eq_ignore_ascii_case("synthetic")
}

/// Some tools name a workspace after an ID. It groups usage but tells a reader nothing.
fn is_readable_project(name: &str) -> bool {
    let hex = |text: &str| text.bytes().all(|byte| byte.is_ascii_hexdigit());
    let parts: Vec<_> = name.split('-').collect();
    let uuid = parts.iter().map(|part| part.len()).eq([8, 4, 4, 4, 12]);
    !name.is_empty()
        && !(uuid && parts.iter().all(|part| hex(part)))
        && !(name.len() >= 16 && hex(name))
        && !name
            .get(..7)
            .is_some_and(|start| start.eq_ignore_ascii_case("sha256:"))
}

/// The amounts of a row by tool or model.
fn mix_of(row: &Value, field: &str, of: &str) -> Mix {
    let mut mix = Mix::new();
    for (id, value) in row[field].as_object().into_iter().flatten() {
        let id = if field == "perModel" {
            short_model(id)
        } else {
            id.trim()
        };
        if is_named(id) {
            bump(&mut mix, id, number(&value[of]));
        }
    }
    mix
}

/// What a month's split has left once its detailed days are taken out.
fn beyond<'a>(mut whole: Mix, parts: impl Iterator<Item = &'a Mix>) -> Mix {
    for part in parts {
        for (id, amount) in part {
            if let Some(left) = whole.get_mut(id) {
                *left -= amount;
            }
        }
    }
    whole.retain(|_, left| *left > 0.0);
    whole
}

type Axis = (&'static str, fn(&mut Day) -> (&mut Mix, &mut Mix));
const AXES: [Axis; 2] = [
    ("perClient", |day| (&mut day.tools, &mut day.tool_costs)),
    ("perModel", |day| (&mut day.models, &mut day.model_costs)),
];

/// Days outside the detailed window arrive as compact totals, so they share what their month
/// has beyond its detailed days.
fn read_days(history: &Value) -> Vec<Day> {
    let rows = |field: &str| history[field].as_array().into_iter().flatten();
    // Whether each day came with its price and its split by tool and by model.
    let mut days = BTreeMap::<NaiveDate, (Day, bool, [bool; 2])>::new();
    for row in rows("dailyTotals") {
        let Some(date) = date(&row["date"]) else {
            continue;
        };
        let mut day = Day::new(date);
        day.tokens = number(&row["tokens"]);
        day.cost = number(&row["cost"]);
        day.active_ms = number(&row["activeTimeMs"]);
        day.unclassified = day.tokens;
        days.insert(date, (day, false, [false; 2]));
    }
    for row in rows("daily") {
        let Some(date) = date(&row["date"]) else {
            continue;
        };
        let mut day = Day::new(date);
        day.tokens = number(&row["tokens"]);
        day.cost = number(&row["cost"]);
        day.unpriced = number(&row["unpricedTokens"]);
        day.read = number(&row["cacheReadTokens"]);
        day.write = number(&row["cacheWriteTokens"]);
        day.output = number(&row["outputTokens"]);
        day.active_ms = number(&row["activeTimeMs"]);
        if day.active_ms == 0.0 {
            day.active_ms = days.get(&date).map_or(0.0, |(day, ..)| day.active_ms);
        }
        let measured =
            row["tokenComponentsAvailable"] == true || day.read + day.write + day.output > 0.0;
        day.unclassified = match &row["unclassifiedTokens"] {
            Value::Null if measured => 0.0,
            Value::Null => day.tokens,
            value => number(value).min(day.tokens),
        };
        // A day that only used something without a name has still been split.
        let split = AXES.map(|(field, mixes)| {
            let (tokens, costs) = mixes(&mut day);
            *tokens = mix_of(row, field, "tokens");
            *costs = mix_of(row, field, "cost");
            row[field].as_object().is_some_and(|rows| !rows.is_empty())
        });
        days.insert(date, (day, true, split));
    }
    let months: BTreeMap<_, _> = rows("monthly")
        .filter_map(|row| Some((row["month"].as_str()?.get(..7)?, row)))
        .collect();
    let mut days: Vec<_> = days.into_values().collect();
    for days in days.chunk_by_mut(|a, b| month_of(a.0.date) == month_of(b.0.date)) {
        let month = days[0].0.date.format("%Y-%m").to_string();
        let row = months.get(month.as_str()).copied().unwrap_or(&Value::Null);
        for (axis, (field, mixes)) in AXES.into_iter().enumerate() {
            for of in ["tokens", "cost"] {
                let amounts = |day: &mut Day| {
                    let whole = if of == "tokens" { day.tokens } else { day.cost };
                    let (tokens, costs) = mixes(day);
                    (
                        whole,
                        std::mem::take(if of == "tokens" { tokens } else { costs }),
                    )
                };
                let mut taken: Vec<_> = days
                    .iter_mut()
                    .map(|(day, _, split)| (split[axis], amounts(day)))
                    .collect();
                let detailed = || taken.iter().filter(|(split, _)| *split).map(|(_, day)| day);
                let left = beyond(mix_of(row, field, of), detailed().map(|(_, mix)| mix));
                let known: f64 = detailed().map(|(whole, _)| whole).sum();
                let named = sum_of(&left);
                let all = named.max(number(&row[of]) - known);
                for ((day, ..), (split, (whole, mix))) in days.iter_mut().zip(&mut taken) {
                    if !*split {
                        for (id, share) in &left {
                            // The part of the day that has a name, split as the month is.
                            bump(mix, id, share / named * (*whole * named / all));
                        }
                    }
                    let (tokens, costs) = mixes(day);
                    *(if of == "tokens" { tokens } else { costs }) = std::mem::take(mix);
                }
            }
        }
        let known: f64 = days.iter().map(|(day, ..)| day.unpriced).sum();
        let compact: f64 = (days.iter().filter(|(_, priced, _)| !priced))
            .map(|(day, ..)| day.tokens)
            .sum();
        let compact = if compact == 0.0 { 1.0 } else { compact };
        let share = ((number(&row["unpricedTokens"]) - known).max(0.0) / compact).min(1.0);
        for (day, ..) in days.iter_mut().filter(|(_, priced, _)| !priced) {
            day.unpriced = day.tokens * share;
        }
    }
    days.into_iter().map(|(day, ..)| day).collect()
}

impl Records {
    pub(crate) fn read(metrics: &Value) -> Option<Self> {
        metrics.is_object().then(|| Self {
            sessions: number(&metrics["maxConcurrentSessions"]).round(),
            longest_ms: number(&metrics["longestContinuousMs"]),
        })
    }

    fn max(self, other: Self) -> Self {
        Self {
            sessions: self.sessions.max(other.sessions),
            longest_ms: self.longest_ms.max(other.longest_ms),
        }
    }
}

impl History {
    /// The history of one device, as a Hub has it.
    pub(crate) fn read(history: &Value) -> Self {
        let mut years = BTreeMap::new();
        for row in history["monthly"].as_array().into_iter().flatten() {
            let year = row["month"].as_str().and_then(|month| month.get(..4));
            if let Some(year) = year.and_then(|year| year.parse().ok()) {
                *years.entry(year).or_default() += number(&row["tokens"]);
            }
        }
        Self {
            days: read_days(history),
            complete: history["summary"]["activeDaysComplete"] == true,
            years,
            records: Records::read(&history["summary"]["timeMetrics"]),
            devices: Vec::new(),
        }
    }

    /// The history of this computer, which has every day in full.
    pub(crate) fn local(graph: &Graph) -> Result<Self, &'static str> {
        let mut days = BTreeMap::new();
        for row in &graph.contributions {
            let day = days.entry(row.date).or_insert_with(|| Day::new(row.date));
            day.active_ms += row.active_ms(None).unwrap_or(0) as f64;
            for row in &row.clients {
                let tool = row.client.tool;
                let usage = row.usage()?;
                let tokens = usage.tokens.total() as f64;
                day.tokens += tokens;
                day.cost += usage.cost_usd;
                day.unpriced += usage.unpriced_tokens as f64;
                let [_, read, write, output] = crate::usage::dashboard_token_parts(&usage.tokens);
                day.read += read as f64;
                day.write += write as f64;
                day.output += output as f64;
                bump(&mut day.tools, tool.id(), tokens);
                bump(&mut day.tool_costs, tool.id(), usage.cost_usd);
                let model = short_model(shared_model_label(tool.model_label(&row.model_id)));
                if is_named(model) {
                    bump(&mut day.models, model, tokens);
                    bump(&mut day.model_costs, model, usage.cost_usd);
                }
            }
        }
        Ok(Self {
            days: days.into_values().collect(),
            complete: true,
            records: Records::read(&graph.time_metrics),
            ..Self::default()
        })
    }

    fn used(&self) -> bool {
        self.days.iter().any(|day| day.tokens > 0.0)
    }

    /// Several devices together. Peaks on two devices need not have met, so the most sessions
    /// at once is that of a single device.
    pub(crate) fn together<'a>(devices: impl Iterator<Item = (&'a str, &'a Self)>) -> Self {
        let devices: Vec<_> = devices.collect();
        let mut days = BTreeMap::<NaiveDate, Day>::new();
        let mut years = BTreeMap::new();
        for (_, history) in &devices {
            for day in &history.days {
                let sum = days.entry(day.date).or_insert_with(|| Day::new(day.date));
                sum.add(day);
            }
            // A complete device vouches for its own days.
            if history.complete {
                for day in &history.days {
                    *years.entry(day.date.year()).or_default() += day.tokens;
                }
            } else {
                for (&year, tokens) in &history.years {
                    *years.entry(year).or_default() += tokens;
                }
            }
        }
        // A used device without them could hold the record.
        let mut records = devices.iter().filter(|(_, history)| history.used());
        let first = records.next().and_then(|(_, history)| history.records);
        Self {
            days: days.into_values().collect(),
            complete: devices.iter().all(|(_, history)| history.complete),
            years,
            records: records.fold(first, |most, (_, history)| {
                Some(most?.max(history.records?))
            }),
            devices: devices
                .into_iter()
                .map(|(id, history)| {
                    let days = history.days.iter().map(|day| (day.date, day.tokens));
                    (id.to_owned(), days.collect())
                })
                .collect(),
        }
    }

    /// Whether a year's days hold all that its months do. Without a full calendar only the
    /// latest days arrive, and a finished year loses its first ones.
    fn holds_year(&self, year: i32) -> bool {
        let days = self.days.iter().filter(|day| day.date.year() == year);
        self.complete
            || days.map(|day| day.tokens).sum::<f64>()
                >= self.years.get(&year).copied().unwrap_or(0.0)
    }

    pub(crate) fn note(&self) -> Option<(i32, YearNote)> {
        let mut active = self.days.iter().filter(|day| day.tokens > 0.0);
        let first = active.next()?.date;
        let last = active.next_back().map_or(first, |day| day.date);
        year_note([first, last], self.records.filter(|_| self.complete)?)
    }
}

/// When Codex created a session's file. That can be before the first event with usage in it.
fn named_start(id: &str) -> Option<DateTime<Local>> {
    let time = id.split_once("rollout-")?.1.get(..19)?;
    let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%dT%H-%M-%S").ok()?;
    time.and_local_timezone(Local).earliest()
}

/// The sessions of a report. Each automated run counts toward usage on its own day and
/// project, never as a session.
pub(crate) fn sessions(report: &WorkReport) -> Vec<Session> {
    let local = |ms: i64| Some(DateTime::from_timestamp_millis(ms)?.with_timezone(&Local));
    let read = |member: usize, automated: bool| {
        let session = &report.sessions[member].session;
        let started = session.metadata.started_ms.and_then(local);
        let started = started.into_iter().chain(named_start(&session.id)).min();
        let when = started.or_else(|| session.seen_ms().and_then(local))?;
        Some(Session {
            automated,
            title: report.sessions[member].recorded_title().to_owned(),
            tokens: session.total() as f64,
            cost: session.local_cost.usd,
            day: when.date_naive(),
            minute: started.map(|time| time.hour() * 60 + time.minute()),
            tool: session.tool.id().to_owned(),
            project: session.projects.first().cloned().unwrap_or_default(),
            subagents: false,
        })
    };
    let mut sessions = Vec::with_capacity(report.entries.len());
    for entry in &report.entries {
        use crate::session_history::GroupKind::{GrokBot, Reviews, Subagents};
        match entry.kind {
            Some(Reviews | GrokBot) => {
                sessions.extend(entry.members.iter().filter_map(|&row| read(row, true)));
            }
            kind => {
                let first = &report.sessions[entry.members[0]].session;
                // What a missing session started has no start of its own to count.
                if kind.is_none() && first.metadata.parent.is_some() {
                    continue;
                }
                sessions.extend(read(entry.members[0], false).map(|session| Session {
                    tokens: report.tokens(entry) as f64,
                    cost: report.usage(entry).local_cost.usd,
                    subagents: kind == Some(Subagents),
                    ..session
                }));
            }
        }
    }
    sessions.retain(|session| session.tokens > 0.0);
    sessions
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Range {
    Year(i32),
    /// The last 365 days.
    Rolling,
}

impl Range {
    pub(crate) fn year(self) -> Option<i32> {
        match self {
            Self::Year(year) => Some(year),
            Self::Rolling => None,
        }
    }
}

struct Ranges {
    range: Range,
    available: Vec<Range>,
    start: NaiveDate,
    end: NaiveDate,
}

fn select_range(history: &History, today: NaiveDate, requested: Option<Range>) -> Ranges {
    let mut active = BTreeMap::<i32, usize>::new();
    let used = |day: &&Day| day.tokens > 0.0 && day.date <= today;
    for day in history.days.iter().filter(used) {
        *active.entry(day.date.year()).or_default() += 1;
    }
    let this = today.year();
    let mut years: Vec<_> = active.keys().copied().collect();
    years.retain(|&year| year == this || history.holds_year(year));
    years.sort_by_key(|&year| Reverse(year));
    let mut available: Vec<_> = years.iter().copied().map(Range::Year).collect();
    let year_ago = today - Days::new(364);
    // Twelve months only tell a different story once they reach into last year.
    let rolling = active.keys().any(|&year| year != this)
        && history
            .days
            .iter()
            .filter(used)
            .any(|day| day.date >= year_ago);
    if rolling {
        available.push(Range::Rolling);
    }
    let days = |year: i32| active.get(&year).copied().unwrap_or(0);
    let newest = years.first().copied().map(Range::Year);
    let held = |year: i32| years.contains(&year).then_some(Range::Year(year));
    let range = requested.filter(|range| available.contains(range));
    let range = range.unwrap_or_else(|| {
        // January looks back on the year that just ended.
        if today.month() == 1 && days(this - 1) >= MIN_ACTIVE_DAYS {
            held(this - 1).unwrap_or(Range::Rolling)
        } else if active.len() == 1 || days(this) >= MIN_ACTIVE_DAYS {
            held(this).or(newest).unwrap_or(Range::Rolling)
        } else if rolling {
            Range::Rolling
        } else {
            newest.unwrap_or(Range::Year(this))
        }
    });
    let new_year = |year| NaiveDate::from_ymd_opt(year, 1, 1).expect("a first of January");
    let (start, end) = match range {
        Range::Year(year) if year < this => (new_year(year), new_year(year + 1) - Days::new(1)),
        Range::Year(year) => (new_year(year), today),
        Range::Rolling => (year_ago, today),
    };
    Ranges {
        range,
        available,
        start,
        end,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, PartialOrd)]
pub(crate) enum Chapter {
    Open,
    Year,
    Agent,
    Tools,
    Models,
    Clock,
    Peak,
    Projects,
    Output,
    Value,
    Finale,
}

/// A tool, a model or a project with its part of the year.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Share {
    pub name: String,
    pub tokens: f64,
    pub cost: f64,
    pub pct: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Relay {
    /// The model that led each month.
    pub leaders: Vec<(NaiveDate, String)>,
    /// How often the lead changed hands.
    pub switches: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Peak {
    pub date: NaiveDate,
    pub tokens: f64,
    pub cost: f64,
    pub ratio: f64,
    pub median: f64,
    /// The largest whole month that a single day still outran.
    pub beaten_month: Option<NaiveDate>,
    pub session_count: usize,
    pub sessions: Vec<Session>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Clock {
    pub bins: [u32; CLOCK_BINS],
    pub hours: [u32; 24],
    pub count: usize,
    pub peak_hour: usize,
    pub peak_cost: f64,
    pub quiet_hour: usize,
    pub night_pct: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Projects {
    pub top: Vec<Share>,
    pub count: usize,
    pub tokens: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Anatomy {
    pub read: f64,
    pub write: f64,
    pub output: f64,
    pub fresh: f64,
    pub classified: f64,
    pub output_pct: f64,
    pub cache_pct: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Agent {
    pub hours: f64,
    pub max_concurrent: f64,
    pub longest_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Cost {
    pub total: f64,
    pub unpriced_pct: f64,
    pub per_million: f64,
    pub usual: f64,
    pub dearest: (NaiveDate, f64),
    /// The dearest and the cheapest month by the price of 1M tokens.
    pub months: Option<[(NaiveDate, f64); 2]>,
}

/// What subscriptions returned in a year.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct YearValue {
    pub multiple: f64,
    pub paid: f64,
    pub usage: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AxisKind {
    Time,
    Focus,
    Pace,
    Crew,
}

/// Where the year lies between two poles, from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lean {
    pub kind: AxisKind,
    pub position: f64,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Snapshot {
    pub range: Range,
    pub available: Vec<Range>,
    pub start: NaiveDate,
    pub end: NaiveDate,
    pub days: Vec<Day>,
    pub tokens: f64,
    /// The longest run of active days.
    pub streak: usize,
    pub tools: Vec<Share>,
    pub models: Vec<Share>,
    pub relay: Relay,
    pub peak: Peak,
    pub clock: Option<Clock>,
    pub session_count: usize,
    pub projects: Option<Projects>,
    /// Each used device with its share, the most used first.
    pub devices: Vec<(String, f64)>,
    pub anatomy: Option<Anatomy>,
    pub agent: Option<Agent>,
    pub cost: Option<Cost>,
    pub value: Option<YearValue>,
    pub axes: Vec<Lean>,
    pub chapters: Vec<Chapter>,
}

fn longest_streak(days: &[Day]) -> usize {
    let runs = days.chunk_by(|a, b| b.date - a.date == chrono::TimeDelta::days(1));
    runs.map(<[Day]>::len).max().unwrap_or(0)
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<_> = values.collect();
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        (values[middle - 1] + values[middle]) / 2.0
    }
}

/// Sessions keep their own books, and forked ones count their shared start twice. Parts are
/// drawn in until together they fit the range's own total.
fn fit_into(parts: f64, whole: f64) -> f64 {
    if parts > whole { whole / parts } else { 1.0 }
}

fn build_clock(sessions: &[&Session], total_cost: f64) -> Option<Clock> {
    let mut bins = [0; CLOCK_BINS];
    let mut hours = [0_u32; 24];
    let mut costs = [0.0; 24];
    let mut count = 0;
    for session in sessions.iter().filter(|session| !session.automated) {
        let Some(minute) = session.minute else {
            continue;
        };
        let hour = minute as usize / 60;
        bins[minute as usize * CLOCK_BINS / 1440] += 1;
        hours[hour] += 1;
        costs[hour] += session.cost;
        count += 1;
    }
    if count < MIN_CLOCK_SESSIONS {
        return None;
    }
    let first = |value: Option<&u32>| hours.iter().position(|hour| Some(hour) == value);
    let peak_hour = first(hours.iter().max())?;
    let quiet_hour = first(hours.iter().min())?;
    let night: u32 = hours[22..].iter().chain(&hours[..6]).sum();
    let spent = sessions.iter().map(|session| session.cost).sum();
    Some(Clock {
        bins,
        hours,
        count,
        peak_hour,
        peak_cost: costs[peak_hour] * fit_into(spent, total_cost),
        quiet_hour,
        night_pct: f64::from(night) / count as f64 * 100.0,
    })
}

fn build_projects(sessions: &[&Session], tokens: f64, cost: f64) -> Option<Projects> {
    let mut named = BTreeMap::<String, Share>::new();
    let (mut total, mut spent) = (0.0, 0.0);
    for session in sessions
        .iter()
        .filter(|session| !session.project.is_empty())
    {
        total += session.tokens;
        spent += session.cost;
        if is_readable_project(&session.project) {
            let project = named.entry(session.project.to_lowercase());
            let project = project.or_insert_with(|| Share {
                name: session.project.clone(),
                tokens: 0.0,
                cost: 0.0,
                pct: 0.0,
            });
            project.tokens += session.tokens;
            project.cost += session.cost;
        }
    }
    let count = named.len();
    let mut top: Vec<_> = named.into_values().collect();
    top.sort_by(|a, b| {
        let tokens = b.tokens.total_cmp(&a.tokens);
        tokens.then_with(|| by_name(&a.name, &b.name))
    });
    top.truncate(MAX_PROJECTS);
    for project in &mut top {
        project.tokens *= fit_into(total, tokens);
        project.cost *= fit_into(spent, cost);
        project.pct = project.tokens / tokens * 100.0;
    }
    // The picture compares projects with one another, the shares are of the year.
    (count > 0).then_some(Projects {
        top,
        count,
        tokens: total * fit_into(total, tokens),
    })
}

/// Tokens that have a price.
fn priced(days: &[Day]) -> f64 {
    let priced = |day: &Day| (day.tokens - day.unpriced).max(0.0);
    days.iter().map(priced).sum()
}

/// What the usage comes to at API prices. A year that is mostly unpriced has no honest total,
/// so it says nothing about money at all.
fn build_cost(days: &[Day], tokens: f64) -> Option<Cost> {
    let sum = |days: &[Day], pick: fn(&Day) -> f64| days.iter().map(pick).sum::<f64>();
    let total = sum(days, |day| day.cost);
    if total < LEAST_MONEY || priced(days) < tokens * 0.8 {
        return None;
    }
    // A month with next to no usage has a price, but not one worth quoting.
    let mut months: Vec<_> = days
        .chunk_by(|a, b| month_of(a.date) == month_of(b.date))
        .filter(|days| sum(days, |day| day.tokens) / tokens >= 0.01)
        .map(|days| {
            let paid = sum(days, |day| day.tokens - day.unpriced).max(1.0);
            (
                month_of(days[0].date),
                sum(days, |day| day.cost) / paid * 1e6,
            )
        })
        .filter(|(_, price)| *price >= LEAST_MONEY)
        .collect();
    months.sort_by(|a, b| b.1.total_cmp(&a.1));
    let dearest = days
        .iter()
        .reduce(|best, day| if day.cost > best.cost { day } else { best })?;
    Some(Cost {
        total,
        unpriced_pct: (1.0 - priced(days) / tokens) * 100.0,
        per_million: total / priced(days) * 1e6,
        usual: median(days.iter().map(|day| day.cost)),
        dearest: (dearest.date, dearest.cost),
        months: (months.first().copied())
            .zip(months.last().copied())
            .filter(|(high, low)| high.1 > low.1 * 1.2)
            .map(|(high, low)| [high, low]),
    })
}

fn build_relay(days: &[Day]) -> Relay {
    let leaders: Vec<_> = days
        .chunk_by(|a, b| month_of(a.date) == month_of(b.date))
        .filter_map(|days| {
            let mut mix = Mix::new();
            for (id, tokens) in days.iter().flat_map(|day| &day.models) {
                bump(&mut mix, id, *tokens);
            }
            let leader = ranked(&mix).first()?.0.to_owned();
            Some((month_of(days[0].date), leader))
        })
        .collect();
    let switches = leaders.windows(2).filter(|pair| pair[0].1 != pair[1].1);
    Relay {
        switches: switches.count(),
        leaders,
    }
}

/// Up to four axes that place this year on its own evidence.
fn build_axes(
    days: &[Day],
    tokens: f64,
    top_tool: Option<f64>,
    clock: Option<&Clock>,
    sessions: &[&Session],
) -> Vec<Lean> {
    let mut axes = Vec::new();
    let mut place = |kind, position, value| {
        axes.push(Lean {
            kind,
            position,
            value,
        });
    };
    if let Some(clock) = clock {
        // Eight of 24 hours: an even spread starts a third of the sessions at night.
        let (night, even) = (clock.night_pct, 100.0 / 3.0);
        let position = if night <= even {
            1.0 - night / even * 0.5
        } else {
            0.5 - (night - even) / (100.0 - even) * 0.5
        };
        place(AxisKind::Time, position, night);
    }
    if let Some(pct) = top_tool {
        place(AxisKind::Focus, pct / 100.0, pct);
    }
    if days.len() >= 10 {
        let mut top: Vec<_> = days.iter().map(|day| day.tokens).collect();
        top.sort_by(|a, b| b.total_cmp(a));
        let burst = top[..days.len().div_ceil(10)].iter().sum::<f64>() / tokens * 100.0;
        place(AxisKind::Pace, 1.0 - burst / 100.0, burst);
    }
    let sum = |rows: &mut dyn Iterator<Item = &&Session>| rows.map(|row| row.tokens).sum::<f64>();
    let booked = sum(&mut sessions.iter());
    // The share is of all usage, so the sessions have to account for most of it.
    if sessions.iter().filter(|row| !row.automated).count() >= 10 && booked >= tokens * 0.8 {
        let delegated = sum(&mut sessions.iter().filter(|row| row.subagents));
        let pct = delegated / booked.max(tokens) * 100.0;
        place(AxisKind::Crew, pct / 100.0, pct);
    }
    axes
}

/// Each tool or model with its part of all usage, so what has no name stays in the whole.
fn shares(days: &[Day], tokens: f64, mixes: fn(&Day) -> (&Mix, &Mix)) -> (Vec<Share>, f64) {
    let (mut amounts, mut costs) = (Mix::new(), Mix::new());
    for (day, day_costs) in days.iter().map(mixes) {
        for (id, amount) in day {
            bump(&mut amounts, id, *amount);
        }
        for (id, cost) in day_costs {
            bump(&mut costs, id, *cost);
        }
    }
    let named = sum_of(&amounts);
    let shares = ranked(&amounts).into_iter().map(|(id, amount)| Share {
        name: id.to_owned(),
        tokens: amount,
        cost: costs.get(id).copied().unwrap_or(0.0),
        pct: amount / tokens.max(named) * 100.0,
    });
    (shares.collect(), named)
}

pub(crate) struct Options<'a> {
    pub today: NaiveDate,
    pub range: Option<Range>,
    pub sessions: &'a [Session],
    pub values: &'a dyn Fn(i32) -> Option<YearValue>,
    pub notes: &'a Notes,
}

impl Snapshot {
    /// The recap of a range, or `None` when nothing was used in it.
    pub(crate) fn new(history: &History, options: &Options) -> Option<Self> {
        let Ranges {
            range,
            available,
            start,
            end,
        } = select_range(history, options.today, options.range);
        let inside = |date: NaiveDate| (start..=end).contains(&date);
        let used = |day: &&Day| day.tokens > 0.0;
        let days: Vec<_> = (history.days.iter().filter(used))
            .filter(|day| inside(day.date))
            .cloned()
            .collect();
        let (first, last) = (days.first()?.date, days.last()?.date);
        let total = |pick: fn(&Day) -> f64| days.iter().map(pick).sum::<f64>();
        let tokens = total(|day| day.tokens);
        let total_cost = total(|day| day.cost);
        let (tools, named) = shares(&days, tokens, |day| (&day.tools, &day.tool_costs));
        let (models, _) = shares(&days, tokens, |day| (&day.models, &day.model_costs));

        let sessions: Vec<_> = (options.sessions.iter())
            .filter(|session| session.tokens > 0.0 && inside(session.day))
            .collect();
        let work = || sessions.iter().filter(|session| !session.automated);
        let peak = days
            .iter()
            .reduce(|best, day| if day.tokens > best.tokens { day } else { best })?;
        let median_tokens = median(days.iter().map(|day| day.tokens));
        let whole_months = [peak.date, options.today, first].map(month_of);
        let mut peak_sessions: Vec<_> = work()
            .filter(|session| session.day == peak.date)
            .map(|&session| session.clone())
            .collect();
        peak_sessions.sort_by(|a, b| b.tokens.total_cmp(&a.tokens));
        let session_count = peak_sessions.len();
        peak_sessions.truncate(PEAK_SESSIONS);
        let peak = Peak {
            date: peak.date,
            tokens: peak.tokens,
            cost: peak.cost,
            ratio: peak.tokens / median_tokens,
            median: median_tokens,
            beaten_month: days
                .chunk_by(|a, b| month_of(a.date) == month_of(b.date))
                .map(|days| {
                    let tokens = days.iter().map(|day| day.tokens).sum::<f64>();
                    (month_of(days[0].date), tokens)
                })
                .filter(|(month, tokens)| !whole_months.contains(month) && *tokens < peak.tokens)
                .reduce(|best, month| if month.1 > best.1 { month } else { best })
                .map(|(month, _)| month),
            session_count,
            sessions: peak_sessions,
        };
        let clock = build_clock(&sessions, total_cost);
        let projects = build_projects(&sessions, tokens, total_cost);

        let mut devices: Vec<_> = (history.devices.iter())
            .map(|(id, days)| {
                let days = days.iter().filter(|(date, _)| inside(*date));
                (id.clone(), days.map(|(_, tokens)| tokens).sum::<f64>())
            })
            .filter(|(_, tokens)| *tokens > 0.0)
            .collect();
        let shared: f64 = devices.iter().map(|(_, tokens)| tokens).sum();
        for (_, tokens) in &mut devices {
            *tokens = *tokens / shared * 100.0;
        }
        devices.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| by_name(&a.0, &b.0)));

        let [read, write, output] = [
            total(|day| day.read),
            total(|day| day.write),
            total(|day| day.output),
        ];
        let classified = tokens - total(|day| day.unclassified);
        let input = (classified - output).max(0.0);
        // A split that covers less than most of the year would misstate the rest.
        let anatomy = (output > 0.0 && classified >= tokens * 0.8).then(|| Anatomy {
            read,
            write,
            output,
            fresh: (input - read - write).max(0.0),
            classified,
            output_pct: output / classified * 100.0,
            cache_pct: if input > 0.0 {
                read / input * 100.0
            } else {
                0.0
            },
        });

        // Lifetime figures belong to this range only when it is the whole history they were
        // measured over. A finished year has what was noted during it, as long as nothing
        // later in that year could have outdone it.
        let note = range.year().and_then(|year| options.notes.get(&year));
        let all = history.complete && history.days.iter().filter(used).all(|day| inside(day.date));
        let in_range = |lifetime: f64, noted: Option<f64>| match (note, noted) {
            _ if all => lifetime,
            (_, Some(noted)) if noted == lifetime => lifetime,
            (Some(note), Some(noted)) if note.last_day >= last => noted,
            _ => 0.0,
        };
        let records = history.records.unwrap_or_default();
        let active_ms = total(|day| day.active_ms);
        let agent = (active_ms >= 3_600_000.0).then(|| Agent {
            hours: active_ms / 3_600_000.0,
            max_concurrent: in_range(records.sessions, note.map(|note| note.max_concurrent)),
            longest_ms: in_range(records.longest_ms, note.map(|note| note.longest_ms)),
        });

        // Subscriptions return something by calendar year.
        let value = range.year().and_then(options.values).filter(|value| {
            value.multiple >= 1.0 && value.paid > 0.0 && priced(&days) >= tokens * 0.8
        });
        let relay = build_relay(&days);
        // How spread out the tools are is known only once most usage has one.
        let top_tool = tools.first().filter(|_| named >= tokens * 0.8);
        let top_tool = top_tool.map(|tool| tool.pct);
        let axes = build_axes(&days, tokens, top_tool, clock.as_ref(), &sessions);

        let chapters = [
            (Chapter::Open, true),
            (Chapter::Year, true),
            (Chapter::Agent, agent.is_some()),
            // One tool has a rhythm worth seeing only once there are days to show it.
            (
                Chapter::Tools,
                tools.len() >= 2 || (tools.len() == 1 && days.len() >= 7),
            ),
            (Chapter::Models, models.len() >= 2),
            (Chapter::Clock, clock.is_some()),
            (
                Chapter::Peak,
                days.len() >= 7 && peak.tokens >= median_tokens * 1.3,
            ),
            (
                Chapter::Projects,
                projects
                    .as_ref()
                    .is_some_and(|projects| projects.top.len() >= 2),
            ),
            (Chapter::Output, anatomy.is_some()),
            (Chapter::Value, value.is_some()),
            (Chapter::Finale, true),
        ];
        Some(Self {
            range,
            available,
            start,
            end,
            streak: longest_streak(&days),
            cost: build_cost(&days, tokens),
            session_count: work().count(),
            days,
            tokens,
            tools,
            models,
            relay,
            peak,
            clock,
            projects,
            devices,
            anatomy,
            agent,
            value,
            axes,
            chapters: (chapters.into_iter())
                .filter_map(|(chapter, shown)| shown.then_some(chapter))
                .collect(),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
