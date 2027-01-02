#[cfg(desktop)]
use super::DeviceReport;
use super::Published;
use super::history::{self, HistoryDocument, HistoryUpdate, Source};
use super::limits;
use super::projects::{self, ProjectInfo, ProjectReport};
use super::tracked;
use crate::device_kind::Kind;
#[cfg(desktop)]
use crate::usage::{ByTool, ModelTotal, Tool};
use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Utc};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

const PERIODS: [&str; 3] = ["today", "month", "allTime"];
/// What a session says about its turn.
const TURN: [&str; 3] = ["turnEnded", "waitingForInput", "liveActivity"];
const MAX_TOTAL: u64 = i64::MAX as u64;
pub(super) const DEFAULT_STALE_MS: i64 = 10 * 60 * 1000;
const COMPONENTS: &[(&str, &str)] = &[
    ("cacheReadTokens", "cache_read_tokens"),
    ("cacheWriteTokens", "cache_write_tokens"),
    ("outputTokens", "output_tokens"),
];
/// What the speed is made of. Only a device that times its replies sends all three.
const TIMED: [(&str, &str); 3] = [
    ("timedTokens", "timed_tokens"),
    ("timedOutputTokens", "timed_output_tokens"),
    ("timedDurationMs", "timed_duration_ms"),
];
const COUNT_MAPS: &[(&str, usize)] = &[
    ("clients", 1),
    ("clientCacheReads", 1),
    ("clientCacheWrites", 1),
    ("clientOutputs", 1),
    ("clientUnclassifiedTokens", 1),
    ("clientUnpricedTokens", 1),
    ("models", 1),
    ("modelUnclassifiedTokens", 1),
    ("modelUnpricedTokens", 1),
    ("modelCacheReads", 1),
    ("modelCacheWrites", 1),
    ("modelOutputs", 1),
    ("clientModels", 2),
    ("clientModelUnpricedTokens", 2),
    ("modelThroughput", 2),
];
const COST_MAPS: &[(&str, usize)] = &[
    ("clientCosts", 1),
    ("modelCosts", 1),
    ("clientModelCosts", 2),
];

#[derive(Clone)]
pub(super) struct Device {
    id: String,
    name: Option<String>,
    platform: Option<String>,
    kind: Option<Kind>,
    updated: Option<DateTime<Utc>>,
    fixed_stamp: Option<String>,
    fixed_watermark: Option<DateTime<Utc>>,
    received: DateTime<Utc>,
    interval_ms: i64,
    limits_only: bool,
    usage_unknown: bool,
    ends_at: [Option<DateTime<Utc>>; 2],
    time_zone: Option<String>,
    periods: [Option<Map<String, Value>>; 3],
    period_bytes: usize,
    /// The sessions of today and this month that aren't among the periods.
    omitted_sessions: [u64; 2],
    shares_titles: bool,
    history: HistoryUpdate,
    history_day: Option<NaiveDate>,
    history_cutoff: Option<NaiveDate>,
    project_info: ProjectInfo,
    tracked: Option<BTreeSet<String>>,
    /// The app that sent this.
    app: Option<String>,
    app_version: Option<String>,
    os_name: Option<String>,
    os_version: Option<String>,
    limits: Option<limits::Summary>,
    /// Which tools it reads, and why one of them shows what it shows.
    health: [Option<Value>; 2],
}

const HEALTH: [&str; 2] = ["clientStatus", "clientHealth"];

/// Numbers and short names without anything that could be a path or a text.
fn plain(value: &Value, depth: usize) -> Option<Value> {
    let name = |text: &str, most: usize| {
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.:+".contains(&byte);
        text.len() <= most && text.bytes().all(safe)
    };
    match value {
        Value::Object(fields) if depth > 0 && fields.len() <= 128 => {
            let fields = fields.iter().filter(|(key, _)| name(key, 64));
            let fields =
                fields.filter_map(|(key, value)| Some((key.clone(), plain(value, depth - 1)?)));
            Some(Value::Object(fields.collect()))
        }
        Value::String(text) => name(text, 64).then(|| value.clone()),
        Value::Number(_) | Value::Bool(_) | Value::Null => Some(value.clone()),
        _ => None,
    }
}

/// The size of the totals. Their sessions aren't counted, because all devices share one limit.
fn periods_size(periods: &[Option<Map<String, Value>>; 3]) -> usize {
    let rows = periods
        .iter()
        .flatten()
        .filter_map(|period| period.get("sessions"));
    let sessions: usize = rows.map(|rows| rows.to_string().len()).sum();
    let all = serde_json::to_vec(periods).expect("JSON periods serialize");
    all.len() - sessions
}

impl Device {
    pub(super) fn new(id: &str, raw: &Value, now: DateTime<Utc>) -> Self {
        let intervals = [0, 600_000, 1_200_000, 1_800_000];
        let interval_ms = raw["syncUploadIntervalMs"]
            .as_i64()
            .filter(|value| intervals.contains(value))
            .unwrap_or(0);
        let limits_only = raw["limitsOnly"] == true;
        let mut project_info = ProjectInfo::read(raw);
        let mut omitted_sessions = std::array::from_fn(|idx| {
            count(&raw["sessionDetailsOmitted"][PERIODS[idx]]).unwrap_or(0)
        });
        let mut room = super::fixed_ranges::INLINE_BYTES;
        let periods = std::array::from_fn(|idx| {
            let key = PERIODS[idx];
            let data = raw
                .get(key)
                .filter(|period| period.is_object())
                .unwrap_or(&raw["periods"][key]);
            let mut fields = (!limits_only).then(|| period(data)).flatten()?;
            if project_info.enabled() && projects::add_to_period(&mut fields, data) {
                project_info.withhold(idx);
            }
            if let Some(omitted) = omitted_sessions.get_mut(idx) {
                let (rows, more) = super::fixed_ranges::schema::inline_sessions(
                    &data["sessions"],
                    project_info.enabled(),
                    &mut room,
                );
                *omitted = omitted.saturating_add(more).min(MAX_TOTAL);
                if !rows.is_empty() {
                    fields.insert("sessions".into(), rows.into());
                }
            }
            Some(fields)
        });
        project_info.check_overlap(&periods);
        let period_bytes = periods_size(&periods);
        let updated = time(&raw["updatedAt"]);
        Self {
            id: id.to_owned(),
            name: display_text(&raw["hostname"], 120),
            platform: display_text(&raw["platform"], 24),
            kind: raw.get("deviceKind").map(kind),
            updated,
            fixed_stamp: raw["updatedAt"]
                .as_str()
                .filter(|stamp| stamp.len() <= 40)
                .filter(|_| updated.is_some())
                .map(str::to_owned),
            fixed_watermark: updated,
            received: now,
            interval_ms,
            limits_only,
            usage_unknown: raw["allTimeTokensUnavailable"] == true,
            ends_at: std::array::from_fn(|idx| time(&raw["periodWindows"][PERIODS[idx]]["endsAt"])),
            time_zone: raw["periodWindows"]["timeZone"]
                .as_str()
                .filter(|value| crate::hub_wire::valid_time_zone_name(value))
                .map(str::to_owned),
            periods,
            period_bytes,
            omitted_sessions,
            shares_titles: raw["sessionTitlesShared"] == true,
            history: HistoryUpdate::read(raw),
            health: HEALTH.map(|key| {
                raw.get(key)
                    .filter(|value| value.is_object())
                    .and_then(|value| plain(value, 6))
            }),
            history_day: raw["periodWindows"]["today"]["key"]
                .as_str()
                .and_then(history::parse_date),
            history_cutoff: None,
            project_info,
            tracked: tracked::read(raw),
            app: display_text(&raw["agentRuntime"], 40),
            app_version: display_text(&raw["agentVersion"], 40),
            os_name: display_text(&raw["osName"], 64),
            os_version: display_text(&raw["osVersion"], 128),
            limits: raw
                .get("limits")
                .map(|limits| limits::Summary::read(limits).received(updated, now)),
        }
    }

    pub(super) fn carry_usage(&mut self, previous: Option<&Self>) -> bool {
        let new_history = !self.history.omitted();
        if !new_history {
            self.history_cutoff = previous.and_then(|device| device.history_cutoff);
        }
        let retained_calendar = self.history.retain(previous.map(|device| &device.history));
        if let Some(previous) = previous {
            self.project_info.preserve_disabled(&previous.project_info);
            self.fixed_watermark = self.fixed_watermark.max(previous.fixed_watermark);
            self.kind = self.kind.or(previous.kind);
            match (&mut self.limits, &previous.limits) {
                (Some(limits), Some(earlier)) => {
                    limits.keep_saved(earlier, [&previous.app, &self.app].map(Option::as_deref));
                }
                (limits, earlier) => *limits = limits.take().or_else(|| earlier.clone()),
            }
        }
        if self.limits_only
            && let Some(previous) = previous
        {
            for (new, known) in [
                (&mut self.name, &previous.name),
                (&mut self.platform, &previous.platform),
                (&mut self.app_version, &previous.app_version),
                (&mut self.os_name, &previous.os_name),
                (&mut self.os_version, &previous.os_version),
            ] {
                if new.is_none() {
                    new.clone_from(known);
                }
            }
            self.updated = Some(previous.updated.unwrap_or(previous.received));
            self.fixed_stamp.clone_from(&previous.fixed_stamp);
            self.fixed_watermark = previous.fixed_watermark;
            self.ends_at = previous.ends_at;
            if self.interval_ms == 0 {
                self.interval_ms = previous.interval_ms;
            }
            for (new, known) in self.health.iter_mut().zip(&previous.health) {
                if new.is_none() {
                    new.clone_from(known);
                }
            }
            self.time_zone.clone_from(&previous.time_zone);
            self.periods.clone_from(&previous.periods);
            self.period_bytes = previous.period_bytes;
            self.omitted_sessions = previous.omitted_sessions;
            self.shares_titles = previous.shares_titles;
            self.usage_unknown = previous.usage_unknown;
            self.history_day = previous.history_day;
            if self.project_info.enabled() {
                self.project_info = previous.project_info.clone();
            }
            if self.tracked.is_none() {
                self.tracked.clone_from(&previous.tracked);
            }
        } else if self.limits_only {
            self.ends_at = [None; 2];
            self.time_zone = None;
            self.periods = [None, None, None];
        } else if let Some(previous) = previous {
            self.keep_untracked(previous);
        }
        if new_history && let Some((previous, tracked)) = previous.zip(self.tracked.as_ref()) {
            let day = self.own_day();
            self.history.keep_untracked(&previous.history, tracked, day);
        }
        if !self.project_info.enabled() {
            for period in self.periods.iter_mut().flatten() {
                period.remove("projects");
                let sessions = period.get_mut("sessions").and_then(Value::as_object_mut);
                for row in sessions
                    .into_iter()
                    .flatten()
                    .filter_map(|(_, row)| row.as_object_mut())
                {
                    row.remove("projectId");
                    row.remove("projectLabel");
                }
            }
        }
        if let Some(cutoff) = self.check_history_day() {
            self.history_cutoff = Some(
                self.history_cutoff
                    .map_or(cutoff, |known| known.min(cutoff)),
            );
        }
        retained_calendar
    }

    fn keep_untracked(&mut self, previous: &Self) {
        let Some(tracked) = &self.tracked else {
            return;
        };
        let mut kept = false;
        for idx in 0..PERIODS.len() {
            let Some(source) = &previous.periods[idx] else {
                continue;
            };
            if !self.same_period(previous, idx) {
                continue;
            }
            if tracked::keep(&mut self.periods[idx], source, tracked) {
                // The Hub has no sessions to divide the kept usage by project.
                self.project_info.withhold(idx);
                kept = true;
            }
        }
        if kept {
            self.period_bytes = periods_size(&self.periods);
        }
    }

    /// Whether both reports are from the same day or month of the device, whenever they arrived.
    fn same_period(&self, previous: &Self, idx: usize) -> bool {
        if idx == 2 {
            return true;
        }
        let (was, now) = (
            previous.updated.unwrap_or(previous.received),
            self.updated.unwrap_or(self.received),
        );
        let (before, after) = (previous.ends_at[idx], self.ends_at[idx]);
        if before
            .zip(after)
            .is_some_and(|(before, after)| before != after)
            || before.or(after).is_some_and(|end| was.max(now) >= end)
        {
            return false;
        }
        if before.is_some() && after.is_some() {
            // Two days can end together on both sides of the date line.
            let days = previous.history_day.zip(self.history_day);
            return idx != 0 || days.is_none_or(|(before, after)| before == after);
        }
        !expired(idx, None, Some(was), now)
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn fixed_observation(&self) -> Option<super::fixed_ranges::Observation> {
        let instant = self.updated?;
        if Some(instant) != self.fixed_watermark {
            return None;
        }
        Some(super::fixed_ranges::Observation {
            stamp: self.fixed_stamp.clone()?,
            instant,
            day: self.history_day?,
            projects: self.project_info.enabled(),
        })
    }

    pub(super) fn project_claim(&self) -> Option<&str> {
        self.project_info.claim()
    }

    pub(super) fn projects_enabled(&self) -> bool {
        self.project_info.enabled()
    }

    pub(super) fn received(&mut self, now: DateTime<Utc>) {
        self.received = now;
    }

    pub(super) fn received_at(&self) -> DateTime<Utc> {
        self.received
    }

    pub(super) fn limits(&self, now: DateTime<Utc>) -> Option<limits::Source<'_>> {
        self.limits.as_ref().map(|limits| limits::Source {
            device: &self.id,
            stale: self.stale(now),
            interval_ms: self.interval_ms,
            limits,
        })
    }

    pub(super) fn stale(&self, now: DateTime<Utc>) -> bool {
        (now - self.received).num_milliseconds() > DEFAULT_STALE_MS.max(self.interval_ms * 2)
    }

    pub(super) fn clock_changed(&self, earlier: DateTime<Utc>, now: DateTime<Utc>) -> bool {
        self.stale(earlier) != self.stale(now)
            || (0..2).any(|idx| {
                self.active_period(idx, earlier).is_some() != self.active_period(idx, now).is_some()
            })
            || self.history_day(earlier) != self.history_day(now)
            || self
                .limits
                .as_ref()
                .is_some_and(|limits| limits.aged(self.interval_ms, [earlier, now]))
    }

    /// Whether it shares its sessions and its projects.
    pub(super) fn shares(&self) -> [bool; 2] {
        let mut periods = self.periods[..2].iter().flatten();
        let sessions = periods.any(|period| period.contains_key("sessions"));
        [sessions, self.project_info.enabled()]
    }

    /// Whether the pages that follow have titles again.
    pub(super) fn shares_titles(&self) -> bool {
        self.shares_titles
    }

    pub(super) fn projection_size(&self) -> usize {
        // Include inactive periods, since an explicit producer window can use a
        // different time zone and a corrected clock may make a period visible.
        // The limits are in the device and again among those of all devices.
        let limits = self.limits.as_ref().map_or(0, limits::Summary::size);
        self.period_bytes + self.history.encoded_size() + 2 * limits + 2048
    }

    /// A recovered history with the days of other tools that the Hub keeps for this device.
    pub(super) fn complete_history(&self, history: HistoryDocument) -> HistoryDocument {
        match &self.tracked {
            Some(tracked) => self.history.complete(history, tracked, self.own_day()),
            None => history,
        }
    }

    pub(super) fn recovery_projection_size(&self, history: &HistoryDocument) -> Option<usize> {
        Some(
            self.projection_size() - self.history.encoded_size()
                + self.history.recovery_size(history)?,
        )
    }

    pub(super) fn restore_history(&mut self, history: HistoryDocument) -> bool {
        let changed = self.history.restore(history);
        let previous = self.history_cutoff;
        self.history_cutoff = self.check_history_day();
        changed || self.history_cutoff != previous
    }

    fn active_period(&self, idx: usize, now: DateTime<Utc>) -> Option<&Map<String, Value>> {
        let period = self.periods[idx].as_ref()?;
        let ends = self.ends_at.get(idx).copied().flatten();
        let expired = expired(idx, ends, Some(self.updated.unwrap_or(self.received)), now);
        (!expired).then_some(period)
    }

    pub(super) fn wire(&self, now: DateTime<Utc>) -> Value {
        let periods: Map<String, Value> = PERIODS
            .iter()
            .enumerate()
            .filter_map(|(idx, &key)| {
                self.active_period(idx, now)
                    .map(|period| (key.to_owned(), Value::Object(period.clone())))
            })
            .collect();
        self.wire_with_periods(now, periods)
    }

    /// Enough of the normalized record to keep the offline device in the range views.
    pub(super) fn retained_record(&self) -> Value {
        let periods = PERIODS
            .into_iter()
            .zip(&self.periods)
            .filter_map(|(key, data)| Some((key.to_owned(), Value::Object(data.clone()?))))
            .collect();
        let mut record = self.wire_with_periods(self.received, periods);
        // Whether a session runs is old by the time that this is read again.
        for key in &PERIODS[..2] {
            let period = record["periods"].get_mut(key);
            let rows = period.and_then(|period| period.get_mut("sessions"));
            let rows = rows.and_then(Value::as_object_mut);
            for row in rows.into_iter().flat_map(Map::values_mut) {
                if let Some(row) = row.as_object_mut() {
                    row.retain(|field, _| !TURN.contains(&field.as_str()));
                }
            }
        }
        if let Some(limits) = &self.limits {
            record["limits"] = limits.retained();
        }
        if let Some(stamp) = &self.fixed_stamp {
            record["updatedAt"] = json!(stamp);
        }
        if let Some(history) = self.history.wire() {
            record["history"] = history.clone();
        }
        if self.usage_unknown {
            record["allTimeTokensUnavailable"] = true.into();
        }
        if let Some(cutoff) = self.history_cutoff {
            record["historyThrough"] = json!(cutoff);
        }
        record
    }

    /// The same for a device with pages, which have to fit to it.
    pub(super) fn restore_record(record: &Value) -> Option<Self> {
        Self::restore(record).filter(|device| device.fixed_observation().is_some())
    }

    pub(super) fn restore(record: &Value) -> Option<Self> {
        let id = record["deviceId"]
            .as_str()
            .filter(|id| super::uploads::valid_device(id))?;
        let mut device = Self::new(id, record, time(&record["receivedAt"])?);
        device.history_cutoff = record["historyThrough"]
            .as_str()
            .and_then(history::parse_date);
        Some(device)
    }

    fn wire_with_periods(&self, now: DateTime<Utc>, periods: Map<String, Value>) -> Value {
        let mut object = json!({
            "deviceId": self.id, "hostname": self.name.as_deref().unwrap_or(&self.id),
            "updatedAt": self.updated.unwrap_or(self.received), "receivedAt": self.received,
            "stale": self.stale(now), "historyAvailable": self.history.available(), "periods": periods,
        });
        for (key, value) in [
            ("platform", &self.platform),
            ("osName", &self.os_name),
            ("osVersion", &self.os_version),
            ("agentVersion", &self.app_version),
            ("agentRuntime", &self.app),
        ] {
            if let Some(value) = value {
                object[key] = value.as_str().into();
            }
        }
        if let Some(kind) = self.kind {
            object["deviceKind"] = kind.id().into();
        }
        if self.interval_ms > 0 {
            object["syncUploadIntervalMs"] = self.interval_ms.into();
        }
        for (index, end) in self.ends_at.iter().enumerate() {
            if let Some(end) = end {
                object["periodWindows"][PERIODS[index]]["endsAt"] = json!(end);
            }
        }
        if let Some(zone) = &self.time_zone {
            object["periodWindows"]["timeZone"] = zone.as_str().into();
        }
        if let Some(day) = self.history_day {
            object["periodWindows"]["today"]["key"] = json!(day);
            let month = day.format("%Y-%m").to_string();
            object["periodWindows"]["month"]["key"] = month.into();
        }
        if let Some(tracked) = &self.tracked {
            object["trackedClients"] = json!(tracked);
        }
        for (key, omitted) in PERIODS.iter().zip(self.omitted_sessions) {
            if omitted > 0 && object["periods"][key].is_object() {
                object["sessionDetailsOmitted"][key] = omitted.into();
            }
        }
        for (key, health) in HEALTH.iter().zip(&self.health) {
            if let Some(health) = health {
                object[key] = health.clone();
            }
        }
        self.project_info.write(&mut object);
        object
    }

    /// The day of the device when it sent this.
    fn own_day(&self) -> NaiveDate {
        self.history_day
            .unwrap_or_else(|| self.updated.unwrap_or(self.received).date_naive())
    }

    fn check_history_day(&self) -> Option<NaiveDate> {
        let history = self.history.wire()?;
        let day = self.own_day();
        let today_tokens = count(&self.periods[0].as_ref()?["totalTokens"])?;
        let day_key = day.to_string();
        let retained = ["daily", "dailyTotals"]
            .iter()
            .filter_map(|field| history[*field].as_array())
            .flatten()
            .find(|row| row["date"] == day_key)
            .and_then(|row| count(&row["tokens"]));
        if retained == Some(today_tokens) {
            None
        } else {
            day.pred_opt()
        }
    }

    fn history_source(&self) -> Source<'_> {
        let total = |idx: usize| {
            self.periods[idx]
                .as_ref()
                .and_then(|fields| count(&fields["totalTokens"]))
        };
        Source {
            history: self.history.wire(),
            reports_current: self.history.available(),
            cutoff: self.history_cutoff,
            zero_usage: !self.usage_unknown
                && total(2) == Some(0)
                && (0..2).all(|idx| total(idx).unwrap_or(0) == 0),
        }
    }

    fn history_day(&self, now: DateTime<Utc>) -> Option<NaiveDate> {
        if self.history.wire()?["daily"]
            .as_array()
            .is_none_or(Vec::is_empty)
        {
            return None;
        }
        let mut day = self.history_day?;
        if self.ends_at[0].is_some_and(|end| now >= end) {
            day = day.succ_opt()?;
        }
        let first = now.checked_sub_signed(TimeDelta::hours(12))?.date_naive();
        let last = now.checked_add_signed(TimeDelta::hours(14))?.date_naive();
        (first..=last).contains(&day).then_some(day)
    }
}

pub(super) fn expired(
    period: usize,
    end: Option<DateTime<Utc>>,
    observed: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    if period == 2 {
        return false;
    }
    if let Some(end) = end {
        return now >= end;
    }
    observed.is_some_and(|observed| {
        if period == 0 {
            now.date_naive() != observed.date_naive()
        } else {
            (now.year(), now.month()) != (observed.year(), observed.month())
        }
    })
}

#[cfg(desktop)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub system: String,
    /// What sort of computer it is, for the icon beside its name.
    pub kind: Kind,
    pub today: Option<u64>,
    pub received_at: Option<DateTime<Utc>>,
    pub stale: bool,
    pub observed_at: Option<DateTime<Utc>>,
    pub observation_day: Option<NaiveDate>,
    pub shares_projects: bool,
    accounting: [Option<DeviceAccounting>; 3],
    tools: [Box<[DeviceTool]>; 3],
    models: [Option<Box<[ModelTotal]>>; 3],
    reports: [Option<DeviceReport>; 3],
    ends_at: [Option<DateTime<Utc>>; 2],
}

/// What one tool used on a device, with its models. This app may not know the tool.
#[cfg(desktop)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeviceTool {
    pub id: String,
    pub tokens: u64,
    pub models: Vec<(String, u64)>,
}

#[cfg(desktop)]
impl DeviceTool {
    fn read(period: &Value) -> Box<[Self]> {
        let counts = |value: &Value| -> Vec<(String, u64)> {
            let rows = value.as_object().into_iter().flatten();
            rows.filter_map(|(key, value)| {
                let tokens = count(value).filter(|&tokens| tokens > 0)?;
                Some((clean(key, 120)?, tokens))
            })
            .collect()
        };
        counts(&period["clients"])
            .into_iter()
            .map(|(id, tokens)| Self {
                models: counts(&period["clientModels"][&id]),
                id,
                tokens,
            })
            .collect()
    }
}

/// The models of a period, or nothing when they are missing or more than the period has.
#[cfg(desktop)]
fn model_totals(period: &Value) -> Option<Box<[ModelTotal]>> {
    let total = count(field(period, "totalTokens", "total_tokens"))?;
    let models = period["models"].as_object().into_iter().flatten();
    let models = models.map(|(model, tokens)| {
        let part = |map: &str| &period[map][model];
        let parts = [
            part("modelOutputs"),
            part("modelCacheReads"),
            part("modelCacheWrites"),
            part("modelUnclassifiedTokens"),
        ];
        (model, tokens, parts)
    });
    read_models(total, models)
}

/// The tokens and the models of a day in a history, with the same rule.
#[cfg(desktop)]
pub(super) fn day_models(day: &Value) -> Option<(u64, Box<[ModelTotal]>)> {
    let total = count(&day["tokens"])?;
    let models = day["perModel"].as_object().into_iter().flatten();
    let models = models.map(|(model, fields)| {
        let parts = [
            &fields["outputTokens"],
            &fields["cacheReadTokens"],
            &fields["cacheWriteTokens"],
            &fields["unclassifiedTokens"],
        ];
        (model, &fields["tokens"], parts)
    });
    Some((total, read_models(total, models)?))
}

/// Reads each model with its tokens, output, cache reads and writes, and unclassified tokens.
#[cfg(desktop)]
fn read_models<'a>(
    total: u64,
    models: impl Iterator<Item = (&'a String, &'a Value, [&'a Value; 4])>,
) -> Option<Box<[ModelTotal]>> {
    let mut rows = Vec::new();
    let mut sum = 0_u64;
    for (model, tokens, parts) in models {
        let tokens = count(tokens)?;
        sum = sum.checked_add(tokens)?;
        let part = |value: &Value| match value {
            Value::Null => Some(None),
            value => count(value).map(Some),
        };
        let row = ModelTotal {
            name: clean(model, 120).unwrap_or_default(),
            tokens,
            output: part(parts[0])?,
            cache_read: part(parts[1])?,
            cache_write: part(parts[2])?,
            unclassified: part(parts[3])?,
        };
        let parts = [
            row.output,
            row.cache_read,
            row.cache_write,
            row.unclassified,
        ];
        let known: u128 = parts.into_iter().flatten().map(u128::from).sum();
        if known > u128::from(tokens) {
            return None;
        }
        if tokens > 0 {
            rows.push(row);
        }
    }
    (sum <= total && (sum > 0 || total == 0)).then(|| rows.into())
}

#[cfg(desktop)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeviceAccounting {
    pub tokens: u64,
    #[cfg(desktop)]
    pub counts: crate::usage::OverviewCounts,
    pub cost_usd: Option<serde_json::Number>,
    pub unpriced_tokens: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub output: Option<u64>,
    pub unclassified: Option<u64>,
    pub token_components: bool,
    pub clients: Option<Box<ByTool<u64>>>,
}

#[cfg(desktop)]
impl DeviceAccounting {
    pub(crate) fn read(row: &Value) -> Option<Self> {
        let tokens = count(field(row, "totalTokens", "total_tokens"))?;
        Some(Self::read_fields(row, tokens, &row["clients"]))
    }

    pub(crate) fn usd(&self) -> f64 {
        let usd = self.cost_usd.as_ref();
        usd.and_then(serde_json::Number::as_f64).unwrap_or(0.0)
    }

    #[cfg(desktop)]
    pub(crate) fn unknown_components(&self) -> u64 {
        let known = [self.cache_read, self.cache_write, self.output]
            .into_iter()
            .flatten()
            .fold(0, u64::saturating_add);
        let remaining = self.tokens.saturating_sub(known);
        match self.unclassified {
            Some(value) if value > 0 => value.min(remaining),
            _ if !self.token_components => remaining,
            _ => 0,
        }
    }

    pub(crate) fn read_day(row: &Value) -> Option<Self> {
        let tokens = count(&row["tokens"])?;
        let mut usage = Self::read_fields(row, tokens, &row["perClient"]);
        if let Some(available) = row["tokenComponentsAvailable"].as_bool() {
            usage.token_components = available;
        }
        Some(usage)
    }

    fn read_fields(row: &Value, tokens: u64, clients: &Value) -> Self {
        let usd = cost(field(row, "costUsd", "cost_usd")).or_else(|| cost(&row["cost"]));
        let component =
            |name, alias| count(field(row, name, alias)).filter(|&count| count <= tokens);
        let cache_read = component("cacheReadTokens", "cache_read_tokens");
        let cache_write = component("cacheWriteTokens", "cache_write_tokens");
        let output = component("outputTokens", "output_tokens");
        let token_components = row["capabilities"]["tokenComponents"].as_bool().unwrap_or(
            tokens == 0
                || [cache_read, cache_write, output]
                    .into_iter()
                    .any(|value| value.is_some()),
        );
        Self {
            tokens,
            #[cfg(desktop)]
            counts: crate::usage::OverviewCounts {
                messages: count(field(row, "messages", "messageCount")),
                active_ms: count(field(row, "activeTimeMs", "active_time_ms")),
            },
            cost_usd: usd.and_then(serde_json::Number::from_f64),
            unpriced_tokens: component("unpricedTokens", "unpriced_tokens"),
            cache_read,
            cache_write,
            output,
            unclassified: component("unclassifiedTokens", "unclassified_tokens"),
            token_components,
            clients: clients.as_object().and_then(|clients| {
                let counts = Tool::ALL.map(|tool| {
                    clients
                        .get(tool.id())
                        .and_then(|item| count(item).or_else(|| count(&item["tokens"])))
                        .unwrap_or(0)
                });
                (counts.iter().copied().map(u128::from).sum::<u128>() <= u128::from(tokens))
                    .then(|| Box::new(counts))
            }),
        }
    }
}

#[cfg(desktop)]
impl DeviceSummary {
    pub(crate) fn raw_accounting(&self, period: &str) -> Option<&DeviceAccounting> {
        let index = PERIODS.iter().position(|&key| key == period)?;
        self.accounting[index].as_ref()
    }

    /// The tools behind `accounting` for the same period.
    pub(crate) fn tools(&self, period: &str) -> &[DeviceTool] {
        let index = PERIODS.iter().position(|&key| key == period);
        index.map_or(&[], |index| &self.tools[index])
    }

    /// Whether the device never used anything, so that it has no history to wait for.
    #[cfg(desktop)]
    pub(crate) fn unused(&self) -> bool {
        let known = self.raw_accounting("allTime");
        known.is_some_and(|usage| usage.tokens == 0)
    }

    /// The tools and models behind `accounting` for the same period, with their costs.
    pub(crate) fn report(&self, period: &str) -> Option<&DeviceReport> {
        let index = PERIODS.iter().position(|&key| key == period)?;
        self.reports[index].as_ref()
    }

    /// The models behind `accounting` for the same period, when they are complete.
    pub(crate) fn models(&self, period: &str) -> Option<&[ModelTotal]> {
        let index = PERIODS.iter().position(|&key| key == period)?;
        self.models[index].as_deref()
    }

    pub(crate) fn accounting(&self, period: &str, now: DateTime<Utc>) -> Option<&DeviceAccounting> {
        let index = PERIODS.iter().position(|&key| key == period)?;
        if self.accounting_expired(index, now) {
            return None;
        }
        self.accounting[index].as_ref()
    }

    fn accounting_expired(&self, index: usize, now: DateTime<Utc>) -> bool {
        expired(
            index,
            self.ends_at.get(index).copied().flatten(),
            self.observed_at.or(self.received_at),
            now,
        )
    }

    pub(crate) fn aggregate_period(
        &self,
        period: &str,
        published_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> AggregatePeriod<'_> {
        let Some(index) = PERIODS.iter().position(|&key| key == period) else {
            return AggregatePeriod::Current(None);
        };
        let row = self.accounting[index].as_ref();
        if !self.accounting_expired(index, now) {
            return AggregatePeriod::Current(row);
        }
        let has_usage = row.is_some_and(|row| {
            row.tokens > 0
                || row
                    .cost_usd
                    .as_ref()
                    .and_then(serde_json::Number::as_f64)
                    .is_some_and(|usd| usd > 0.0)
        });
        if has_usage && published_at.is_none_or(|at| !self.accounting_expired(index, at)) {
            AggregatePeriod::AwaitingPublication
        } else {
            AggregatePeriod::Excluded
        }
    }

    pub(crate) fn next_accounting_expiry(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let today = now.date_naive();
        let next_day = || today.succ_opt();
        let next_month = || {
            today
                .with_day(1)?
                .checked_add_months(chrono::Months::new(1))
        };
        ["today", "month"]
            .into_iter()
            .enumerate()
            .filter_map(|(index, key)| {
                self.accounting(key, now)?;
                self.ends_at[index].or_else(|| {
                    self.observed_at.or(self.received_at)?;
                    let day = if index == 0 {
                        next_day()?
                    } else {
                        next_month()?
                    };
                    day.and_hms_opt(0, 0, 0).map(|midnight| midnight.and_utc())
                })
            })
            .min()
    }

    pub(crate) fn read(devices: &Value, now: DateTime<Utc>) -> Vec<Self> {
        let Some(devices) = devices.as_array() else {
            return Vec::new();
        };
        let mut seen = BTreeSet::new();
        devices
            .iter()
            .filter_map(|row| {
                let id = row["deviceId"].as_str()?;
                if id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
                    return None;
                }
                if !seen.insert(id) {
                    return None;
                }
                let received_at = time(&row["receivedAt"]).or_else(|| time(&row["updatedAt"]));
                let observed_at = time(&row["updatedAt"]);
                let period = |key| row["periods"].get(key).or_else(|| row.get(key));
                let mut device = Self {
                    id: id.to_owned(),
                    // Its owner chose the ID, unless it is a random one.
                    name: Some(id)
                        .filter(|id| !crate::this_computer::random_id(id))
                        .map(str::to_owned)
                        .or_else(|| display_text(&row["hostname"], 120))
                        .unwrap_or_else(|| id.to_owned()),
                    system: system(row),
                    kind: kind(&row["deviceKind"]),
                    today: None,
                    received_at,
                    stale: row["stale"] == true,
                    observed_at,
                    observation_day: row["periodWindows"]["today"]["key"]
                        .as_str()
                        .and_then(history::parse_date),
                    shares_projects: row["projectsEnabled"] != false,
                    accounting: PERIODS.map(|key| period(key).and_then(DeviceAccounting::read)),
                    tools: PERIODS.map(|key| period(key).map(DeviceTool::read).unwrap_or_default()),
                    models: PERIODS.map(|key| period(key).and_then(model_totals)),
                    reports: PERIODS.map(|key| period(key).and_then(DeviceReport::period)),
                    ends_at: std::array::from_fn(|index| {
                        time(&row["periodWindows"][PERIODS[index]]["endsAt"])
                    }),
                };
                device.today = device.accounting("today", now).map(|period| period.tokens);
                Some(device)
            })
            .collect()
    }
}

fn kind(value: &Value) -> Kind {
    Kind::from_id(value.as_str().unwrap_or_default())
}

/// The operating system and app a device reports.
#[cfg(desktop)]
fn system(row: &Value) -> String {
    let text = |key, limit| display_text(&row[key], limit).unwrap_or_default();
    let platform = text("platform", 24);
    let label = match platform
        .to_lowercase()
        .split('-')
        .next()
        .unwrap_or_default()
    {
        "darwin" => "macOS".to_owned(),
        "win32" => "Windows".to_owned(),
        "linux" => "Linux".to_owned(),
        _ => platform,
    };
    let name = display_text(&row["osName"], 60).unwrap_or(label);
    let runtime = match text("agentRuntime", 40).as_str() {
        "electron-widget" => "Widget".to_owned(),
        "headless-agent" => "Agent".to_owned(),
        other => other.to_owned(),
    };
    let version =
        display_text(&row["agentVersion"], 40).map_or_else(String::new, |v| format!("v{v}"));
    let join = |parts: [String; 2], between: &str| {
        let shown: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        shown.join(between)
    };
    let os = join([name, text("osVersion", 60)], " ");
    join([os, join([runtime, version], " ")], " · ")
}

#[cfg(desktop)]
pub(crate) enum AggregatePeriod<'a> {
    Current(Option<&'a DeviceAccounting>),
    Excluded,
    AwaitingPublication,
}

pub(super) fn time(value: &Value) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value.as_str()?)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

fn display_text(value: &Value, limit: usize) -> Option<String> {
    clean(value.as_str()?, limit)
}

pub(super) fn clean(value: &str, limit: usize) -> Option<String> {
    let value: String = value
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(limit)
        .collect();
    (!value.is_empty()).then_some(value)
}

pub(super) fn count(value: &Value) -> Option<u64> {
    value.as_u64().filter(|&n| n <= MAX_TOTAL)
}

pub(super) fn cost(value: &Value) -> Option<f64> {
    value.as_f64().filter(|&n| n.is_finite() && n >= 0.0)
}

pub(super) fn field<'a>(source: &'a Value, key: &str, alias: &str) -> &'a Value {
    source
        .get(key)
        .filter(|value| !value.is_null())
        .unwrap_or(&source[alias])
}

fn numeric_map(value: &Value, depth: usize, decimal: bool) -> Option<Value> {
    if depth > 0 {
        let object = value
            .as_object()?
            .iter()
            .filter_map(|(key, item)| {
                if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
                    return None;
                }
                numeric_map(item, depth - 1, decimal).map(|clean| (key.clone(), clean))
            })
            .collect();
        Some(Value::Object(object))
    } else if decimal {
        cost(value).map(|number| json!(number))
    } else {
        count(value).map(Value::from)
    }
}

fn period(source: &Value) -> Option<Map<String, Value>> {
    let total = count(field(source, "totalTokens", "total_tokens"))?;
    let mut fields = Map::from_iter([("totalTokens".into(), total.into())]);
    let mut known = 0_u64;
    for &(key, alias) in COMPONENTS {
        if let Some(number) = count(field(source, key, alias)) {
            known = known.saturating_add(number);
            fields.insert(key.into(), number.into());
        }
    }
    let token_components = source["capabilities"]["tokenComponents"]
        .as_bool()
        .unwrap_or(total == 0 || fields.len() > 1);
    let remaining = total.saturating_sub(known);
    if let Some(number) = count(field(source, "unclassifiedTokens", "unclassified_tokens")) {
        fields.insert("unclassifiedTokens".into(), number.min(remaining).into());
    } else if !token_components {
        fields.insert("unclassifiedTokens".into(), remaining.into());
    }
    let has_cost = cost(field(source, "costUsd", "cost_usd")).or_else(|| cost(&source["cost"]));
    if let Some(cost) = has_cost {
        fields.insert("costUsd".into(), json!(cost));
    }
    if let Some(number) = count(field(source, "unpricedTokens", "unpriced_tokens")) {
        fields.insert("unpricedTokens".into(), number.min(total).into());
    } else if has_cost.is_none() {
        fields.insert("unpricedTokens".into(), total.into());
    }
    for (list, decimal) in [(COUNT_MAPS, false), (COST_MAPS, true)] {
        for &(key, depth) in list {
            if let Some(map) = numeric_map(&source[key], depth, decimal) {
                fields.insert(key.into(), map);
            }
        }
    }
    let timed = TIMED.map(|(key, alias)| Some((key, count(field(source, key, alias))?)));
    let timed = timed.into_iter().collect::<Option<Vec<_>>>();
    let timed = timed.filter(|_| source["capabilities"]["throughput"] != false);
    let throughput = timed.is_some() || total == 0;
    for (key, number) in timed.into_iter().flatten() {
        fields.insert(key.into(), number.into());
    }
    fields.insert(
        "capabilities".into(),
        json!({
            "tokenComponents": token_components,
            "throughput": throughput,
        }),
    );
    Some(fields)
}

pub(super) fn add_value(total: &mut Value, added: &Value, decimal: bool) -> Option<()> {
    if let Some(added) = added.as_object() {
        let total = total.as_object_mut()?;
        for (key, value) in added {
            if let Some(current) = total.get_mut(key) {
                add_value(current, value, decimal)?;
            } else {
                total.insert(key.clone(), value.clone());
            }
        }
    } else if decimal {
        let sum = cost(total)? + cost(added)?;
        if !sum.is_finite() {
            return None;
        }
        *total = json!(sum);
    } else {
        let sum = count(total)?.checked_add(count(added)?)?;
        if sum > MAX_TOTAL {
            return None;
        }
        *total = sum.into();
    }
    Some(())
}

fn merge_field(merged: &mut Map<String, Value>, key: &str, added: &Value) -> Option<()> {
    if key == "capabilities" {
        let both = |name| {
            let known = merged.get(key).is_none_or(|value| value[name] == true);
            known && added[name] == true
        };
        let known = json!({
            "tokenComponents": both("tokenComponents"),
            "throughput": both("throughput"),
        });
        merged.insert(key.to_owned(), known);
    } else if let Some(current) = merged.get_mut(key) {
        let decimal = key == "costUsd" || COST_MAPS.iter().any(|(name, _)| *name == key);
        add_value(current, added, decimal)?;
    } else {
        merged.insert(key.to_owned(), added.clone());
    }
    Some(())
}

/// Adds a period without projects to another one. `None` when a total grows too large.
pub(super) fn merge_period(
    merged: &mut Map<String, Value>,
    added: &Map<String, Value>,
) -> Option<()> {
    added
        .iter()
        .try_for_each(|(key, value)| merge_field(merged, key, value))
}

fn aggregate_periods<'a>(
    local: Option<&Value>,
    remote: impl IntoIterator<Item = &'a Device> + Clone,
    now: DateTime<Utc>,
) -> Value {
    let mut aggregate = Map::new();
    for (idx, &name) in PERIODS.iter().enumerate() {
        let mut merged = local
            .and_then(|periods| periods.get(name))
            .and_then(period)
            .unwrap_or_default();
        let mut valid = true;
        let mut projects = ProjectReport::default();
        for device in remote.clone() {
            let Some(source) = device.active_period(idx, now) else {
                continue;
            };
            for (key, val) in source {
                if key == "projects" {
                    if let Some(rows) = val.as_object() {
                        projects.add_rows(rows.iter().map(|(label, row)| (label.as_str(), row)));
                    }
                } else if key == "sessions" {
                    // These are added once they have their titles.
                } else if merge_field(&mut merged, key, val).is_none() {
                    valid = false;
                    break;
                }
            }
            if !valid {
                break;
            }
        }
        if valid && !merged.is_empty() {
            if !projects.rows.is_empty() {
                merged.insert("projects".into(), projects.value());
            }
            aggregate.insert(name.to_owned(), Value::Object(merged));
        }
    }
    Value::Object(aggregate)
}

/// Leaves out the oldest sessions that devices together show, so that a phone can read the answer.
pub(super) fn fit_sessions(devices: &mut Value) {
    let size = |device: &Value| -> usize {
        let periods = PERIODS[..2].iter();
        let rows = periods.filter_map(|key| device["periods"][key].get("sessions"));
        rows.map(|rows| rows.to_string().len()).sum()
    };
    let Some(devices) = devices.as_array_mut() else {
        return;
    };
    // The smaller ones leave their room to the others.
    let mut devices: Vec<_> = devices
        .iter_mut()
        .map(|device| (size(device), device))
        .collect();
    devices.sort_by_key(|(size, _)| *size);
    let mut room = super::fixed_ranges::INLINE_BYTES;
    let mut left = devices.len();
    for (size, device) in devices {
        let share = room / left;
        left -= 1;
        if size <= share {
            room -= size;
            continue;
        }
        room -= share;
        let mut share = share;
        for key in &PERIODS[..2] {
            let fields = device["periods"].get_mut(key);
            let Some(rows) = fields.and_then(|fields| fields.get_mut("sessions")) else {
                continue;
            };
            let Value::Object(all) = rows.take() else {
                continue;
            };
            let (kept, more) =
                super::fixed_ranges::latest_within(all.into_iter().collect(), &mut share);
            *rows = kept.into();
            let more = more + count(&device["sessionDetailsOmitted"][key]).unwrap_or(0);
            super::fixed_ranges::say_omitted(device, key, more);
        }
    }
}

/// Adds the sessions of every device to the totals of all.
pub(super) fn add_sessions(stats: &mut Value) {
    fit_sessions(&mut stats["devices"]);
    for key in &PERIODS[..2] {
        let mut all = BTreeMap::<&String, Value>::new();
        let mut omitted = 0_u64;
        for device in stats["devices"].as_array().into_iter().flatten() {
            let more = count(&device["sessionDetailsOmitted"][key]).unwrap_or(0);
            omitted = omitted.saturating_add(more).min(MAX_TOTAL);
            let rows = device["periods"][key]["sessions"].as_object();
            for (id, row) in rows.into_iter().flatten() {
                if let Some(known) = all.get_mut(id) {
                    // Two devices can have the same session, each with its own part of the usage.
                    let _ = super::fixed_ranges::daily::merge_session(known, row);
                } else {
                    all.insert(id, row.clone());
                }
            }
        }
        let all: Map<_, _> = all.into_iter().map(|(id, row)| (id.clone(), row)).collect();
        if !all.is_empty() && stats["periods"][key].is_object() {
            stats["periods"][key]["sessions"] = all.into();
        }
        if omitted > 0 {
            stats["sessionDetailsOmitted"][key] = omitted.into();
        }
    }
}

pub(super) fn combined(
    local: Option<&Published>,
    peers: Vec<&Device>,
    now: DateTime<Utc>,
    day: NaiveDate,
) -> Published {
    let mut merged = local.cloned().unwrap_or_else(|| Published {
        stats: json!({"devices": [], "projectsIncomplete": true}),
        devices: json!({"devices": []}),
        history: json!({"daily": [], "monthly": []}),
    });
    let local_periods = local.map(|wire| &wire.stats["periods"]);
    merged.stats["periods"] = aggregate_periods(local_periods, peers.iter().copied(), now);
    let local_tokens = |key: &str| {
        local_periods
            .and_then(|periods| count(&periods[key]["totalTokens"]))
            .unwrap_or(0)
    };
    merged.stats["projectsIncomplete"] = (local_tokens("allTime") > 0
        || peers.iter().any(|peer| {
            peer.active_period(2, now).is_some_and(|period| {
                peer.project_info
                    .incomplete_all_time(count(&period["totalTokens"]).unwrap_or(0))
            })
        }))
    .into();
    let omitted: Map<String, Value> = PERIODS
        .iter()
        .take(2)
        .enumerate()
        .filter_map(|(idx, key)| {
            let initial = u64::from(local_tokens(key) > 0);
            let total = peers
                .iter()
                .filter_map(|peer| {
                    let period = peer.active_period(idx, now)?;
                    Some(
                        peer.project_info
                            .omissions(idx, count(&period["totalTokens"]).unwrap_or(0)),
                    )
                })
                .fold(initial, u64::saturating_add)
                .min(MAX_TOTAL);
            (total > 0).then(|| ((*key).into(), total.into()))
        })
        .collect();
    if !omitted.is_empty() {
        merged.stats["periodProjectsOmitted"] = omitted.into();
    }
    let at = peers
        .iter()
        .map(|peer| peer.received)
        .chain(local.and_then(|local| time(&local.stats["updatedAt"])))
        .max()
        .unwrap_or(now);
    merged.stats["updatedAt"] = json!(at);
    let history_day = peers
        .iter()
        .filter_map(|peer| peer.history_day(now))
        .chain(local.map(|_| day))
        .max()
        .unwrap_or(day);
    let mut sources = Vec::with_capacity(peers.len() + usize::from(local.is_some()));
    if let Some(local) = local {
        sources.push(Source {
            history: Some(&local.history),
            zero_usage: false,
            reports_current: true,
            cutoff: None,
        });
    }
    for peer in peers {
        let mut device = peer.wire(now);
        if let Some(devices) = merged.stats["devices"].as_array_mut() {
            devices.push(device.clone());
        }
        let source = peer.history_source();
        if let Some(history) = source.history {
            device["history"] = history.clone();
        }
        if source.reports_current {
            if let Some(cutoff) = source.cutoff {
                device["historyThrough"] = json!(cutoff);
            }
            if device["periods"]["today"].is_null()
                && peer.history_day.is_some()
                && let Some(today) = &peer.periods[0]
            {
                let allowed = [
                    "totalTokens",
                    "costUsd",
                    "unpricedTokens",
                    "cacheReadTokens",
                    "cacheWriteTokens",
                    "outputTokens",
                    "unclassifiedTokens",
                    "capabilities",
                    "clients",
                ];
                device["retainedToday"] = Value::Object(
                    today
                        .iter()
                        .filter(|(key, _)| allowed.contains(&key.as_str()))
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect(),
                );
            }
        }
        sources.push(source);
        if let Some(devices) = merged.devices["devices"].as_array_mut() {
            devices.push(device);
        }
    }
    for devices in [&mut merged.stats["devices"], &mut merged.devices["devices"]] {
        if let Some(devices) = devices.as_array_mut() {
            devices.sort_by(|a, b| a["deviceId"].as_str().cmp(&b["deviceId"].as_str()));
        }
    }
    merged.history = history::aggregate(&sources, history_day);
    history::decorate_stats(&mut merged.stats, &merged.history);
    history::complete_days(&mut merged.history);
    merged.stats["staleAfterMs"] = DEFAULT_STALE_MS.into();
    history::decorate_device_revision(&mut merged.stats, &mut merged.devices);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn instant(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[cfg(desktop)]
    #[test]
    fn dashboard_accounting_keeps_unknown_values_and_expires_a_quiet_device() {
        let now = instant("2026-12-16T00:05:00Z");
        let devices = DeviceSummary::read(
            &json!([{
                "deviceId":"fixture-one", "hostname":"Fixture PC", "stale":true,
                "updatedAt":"2026-12-15T23:50:00Z",
                "periodWindows":{"today":{"endsAt":"2026-12-16T06:00:00Z"},
                                 "month":{"endsAt":"2027-01-01T06:00:00Z"}},
                "periods":{"today":{"totalTokens":12,"unpricedTokens":12,"outputTokens":0},
                           "month":{"totalTokens":84,"costUsd":0.25,"unpricedTokens":0},
                           "allTime":{"totalTokens":90}}
            }]),
            now,
        );
        let device = &devices[0];
        assert!(device.stale);
        assert_eq!(device.today, Some(12));
        let today = device.accounting("today", now).unwrap();
        assert_eq!(today.cost_usd, None);
        assert_eq!(today.unpriced_tokens, Some(12));
        assert_eq!(today.output, Some(0));
        assert_eq!(today.cache_read, None);
        let day_end = instant("2026-12-16T06:00:00Z");
        assert!(device.accounting("today", day_end).is_none());
        assert!(device.accounting("week", day_end).is_none());
        let month = device.accounting("month", day_end).unwrap();
        assert_eq!(
            month.cost_usd.as_ref().and_then(serde_json::Number::as_f64),
            Some(0.25)
        );
        assert_eq!(month.unpriced_tokens, Some(0));
        let month_end = instant("2027-01-01T06:00:00Z");
        assert!(device.accounting("month", month_end).is_none());
        assert_eq!(device.accounting("allTime", month_end).unwrap().tokens, 90);
    }

    #[test]
    fn device_windows_and_staleness_follow_the_producer_and_hub_clocks() {
        let now = instant("2027-01-01T00:05:00Z");
        let device = Device::new(
            "one",
            &json!({
                "hostname":"Machine", "updatedAt":"2026-12-31T23:50:00Z",
                "syncUploadIntervalMs":1_200_000,
                "today":{"totalTokens":100,"clients":{"codex":100}},
                "month":{"totalTokens":200}, "allTime":{"totalTokens":300},
                "periodWindows":{"today":{"endsAt":"2027-01-01T06:00:00Z"},
                                 "month":{"endsAt":"2027-01-01T06:00:00Z"}},
            }),
            now,
        );
        assert!(!device.stale(now + TimeDelta::minutes(40)));
        let late = now + TimeDelta::minutes(41);
        assert!(device.stale(late));
        let stale = combined(None, vec![&device], late, late.date_naive());
        assert_eq!(stale.stats["periods"]["today"]["totalTokens"], 100);
        assert_eq!(stale.stats["devices"][0]["stale"], true);
        let end = instant("2027-01-01T06:00:00Z");
        let ended = combined(None, vec![&device], end, end.date_naive());
        assert!(ended.stats["periods"].get("today").is_none());
        assert!(ended.stats["periods"].get("month").is_none());
        assert_eq!(ended.stats["periods"]["allTime"]["totalTokens"], 300);
    }

    #[test]
    fn a_device_keeps_its_system_through_an_update_of_its_limits() {
        let now = instant("2027-01-01T12:00:00Z");
        let first = json!({
            "platform":"win32-x64", "osName":"  Windows\u{1b} 11 ", "osVersion":"9".repeat(200),
            "agentVersion":"0.114.0", "agentRuntime":"headless-agent", "secret":"generated secret",
        });
        let first = Device::new("a", &first, now);
        let row = first.wire(now);
        assert_eq!(row["platform"], "win32-x64");
        assert_eq!(row["osName"], "Windows 11");
        assert_eq!(row["osVersion"].as_str().unwrap().len(), 128);
        assert_eq!(row["agentVersion"], "0.114.0");
        assert_eq!(row["agentRuntime"], "headless-agent");
        assert!(!row.to_string().contains("secret"));
        let mut limits = Device::new("a", &json!({"limitsOnly":true, "osVersion":7}), now);
        limits.carry_usage(Some(&first));
        let next = limits.wire(now);
        for key in ["platform", "osName", "osVersion", "agentVersion"] {
            assert_eq!(next[key], row[key], "{key}");
        }
        // The type stays through any update without one, and a new word is a computer.
        assert!(next.get("deviceKind").is_none());
        let mut known = None;
        for (body, kind) in [
            (json!({"deviceKind":"laptop"}), "laptop"),
            (json!({"platform":"win32-x64"}), "laptop"),
            (json!({"limitsOnly":true}), "laptop"),
            (json!({"deviceKind":"phone"}), "computer"),
            (json!({"deviceKind":null}), "computer"),
        ] {
            let mut device = Device::new("a", &body, now);
            device.carry_usage(known.as_ref());
            assert_eq!(device.wire(now)["deviceKind"], kind);
            known = Some(device);
        }
        // A device that says nothing about itself has no such fields.
        let bare = Device::new("b", &json!({}), now).wire(now);
        assert!(bare.get("osName").is_none() && bare.get("agentVersion").is_none());
    }

    #[test]
    fn same_names_stay_separate_and_a_limits_update_keeps_previous_usage() {
        let now = instant("2027-01-01T12:00:00Z");
        let one = Device::new(
            "a",
            &json!({
                "hostname":"Machine", "today":{"totalTokens":100,"clients":{"codex":100},
                  "timedTokens":80,"timedOutputTokens":10,"timedDurationMs":500,
                  "sessions":{"codex:demo":{"title":"generated title"}}},
                "periodWindows":{"timeZone":"UTC",
                  "today":{"key":"2027-01-01","endsAt":"2027-01-02T00:00:00Z"}},
            }),
            now,
        );
        let two = Device::new(
            "b",
            &json!({
                "hostname":"Machine", "today":{"totalTokens":40,"clients":{"codex":40},
                  "sessions":{"codex:demo":{"title":"generated title"}}},
            }),
            now,
        );
        let mut next = Device::new(
            "a",
            &json!({
                "limitsOnly":true, "today":{"totalTokens":700}, "secret":"generated secret",
                "periodWindows":{"timeZone":"Europe/Paris"},
            }),
            now + TimeDelta::seconds(5),
        );
        next.carry_usage(Some(&one));
        let merged = combined(None, vec![&two, &next], now, now.date_naive());
        assert_eq!(merged.stats["periods"]["today"]["totalTokens"], 140);
        assert_eq!(merged.stats["periods"]["today"]["clients"]["codex"], 140);
        assert_eq!(merged.stats["devices"][0]["deviceId"], "a");
        assert_eq!(merged.stats["devices"][1]["deviceId"], "b");
        assert_eq!(merged.stats["devices"][0]["hostname"], "Machine");
        assert_eq!(merged.stats["devices"][1]["hostname"], "Machine");
        assert!(merged.stats["periods"]["today"].get("sessions").is_none());
        // One of the two doesn't time its replies, so together they have no speed.
        assert_eq!(
            merged.stats["devices"][0]["periods"]["today"]["timedDurationMs"],
            500
        );
        let today = &merged.stats["periods"]["today"];
        assert_eq!(today["capabilities"]["throughput"], false);
        assert!(merged.stats["devices"][0].get("secret").is_none());
        assert_eq!(
            merged.stats["devices"][0]["periodWindows"]["timeZone"],
            "UTC"
        );

        let next_day = now + TimeDelta::days(1);
        let mut after_midnight = Device::new("a", &json!({"limitsOnly": true}), next_day);
        after_midnight.carry_usage(Some(&one));
        assert!(after_midnight.active_period(0, next_day).is_none());
        let day = after_midnight.wire(next_day);
        assert_eq!(day["periodWindows"]["timeZone"], "UTC");
        assert_eq!(day["periodWindows"]["today"]["key"], "2027-01-01");
    }

    #[test]
    fn sessions_in_a_report_reach_the_totals_without_text_and_within_a_limit() {
        let now = instant("2027-01-01T12:00:00Z");
        let row = |id: &str, tokens: u64, more: Value| {
            let mut row = json!({"client":"claude", "sessionId":id, "totalTokens":tokens,
                "lastUsedAt":"2027-01-01T11:00:00Z", "title":"Private title",
                "projectPath":"C:/private", "projectLabel":"Shop"});
            row.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            row
        };
        let device = |id: &str, sessions: Value, more: Value| {
            let mut raw = json!({"periods":{"today":{"totalTokens":100, "sessions":sessions}}});
            raw.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            Device::new(id, &raw, now)
        };
        let seen = |at: &str, state: &str| json!({"liveActivity":{"state":state,"observedAt":at}});
        let one = device(
            "a",
            json!({
                "claude:same": row("same", 10, seen("2027-01-01T11:59:50Z", "running")),
                "claude:odd": row("odd", 1, seen("2027-01-01T11:59:50Z", "C:/private")),
                "claude:other": row("else", 5, json!({})),
            }),
            json!({"sessionDetailsOmitted":{"today":3}}),
        );
        let two = device(
            "b",
            json!({"claude:same": row("same", 30, seen("2027-01-01T11:59:40Z", "idle"))}),
            json!({"projectsEnabled":false}),
        );
        let mut stats = combined(None, vec![&one, &two], now, now.date_naive()).stats;
        assert!(stats["periods"]["today"].get("sessions").is_none());
        add_sessions(&mut stats);
        let rows = stats["periods"]["today"]["sessions"].as_object().unwrap();
        // The key of the third one belongs to another session.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows["claude:same"]["totalTokens"], 40);
        assert_eq!(rows["claude:same"]["liveActivity"]["state"], "running");
        assert!(rows["claude:odd"].get("liveActivity").is_none());
        assert_eq!(stats["sessionDetailsOmitted"], json!({"today":3}));
        assert!(!stats.to_string().contains("rivate"), "{stats}");
        let hidden = &stats["devices"][1]["periods"]["today"]["sessions"]["claude:same"];
        assert!(hidden["totalTokens"] == 30 && hidden.get("projectLabel").is_none());

        // The latest ones stay.
        let many: Map<_, _> = (0..6000)
            .map(|index| {
                let id = format!("{index:04}");
                let at = now - TimeDelta::seconds(index);
                (
                    format!("claude:{id}"),
                    row(&id, 1, json!({"lastUsedAt": at})),
                )
            })
            .collect();
        let large = device("c", many.into(), json!({})).wire(now);
        let rows = large["periods"]["today"]["sessions"].as_object().unwrap();
        let left = large["sessionDetailsOmitted"]["today"].as_u64().unwrap();
        assert!(left > 0 && rows.len() as u64 + left == 6000);
        assert!(rows.contains_key("claude:0000") && !rows.contains_key("claude:5999"));
        assert!(json!(rows).to_string().len() <= super::super::fixed_ranges::INLINE_BYTES);

        // A phone reads 2 MiB, however many devices there are.
        let all = |id: &str| device(id, rows.clone().into(), json!({}));
        let (first, second, third) = (all("c"), all("d"), two);
        let peers = vec![&first, &second, &third];
        let mut stats = combined(None, peers, now, now.date_naive()).stats;
        add_sessions(&mut stats);
        assert!(stats.to_string().len() < 1024 * 1024);
        let shown = |device: &Value| {
            let rows = device["periods"]["today"]["sessions"].as_object();
            rows.unwrap().len() as u64
        };
        let peers = stats["devices"].as_array().unwrap();
        assert!(
            peers.iter().any(|peer| shown(peer) == 1),
            "the small one keeps its session"
        );
        let left = stats["sessionDetailsOmitted"]["today"].as_u64().unwrap();
        let sent = peers.iter().map(shown).sum::<u64>();
        assert_eq!(sent + left, 2 * rows.len() as u64 + 1);

        // What is kept on the disk doesn't say who works.
        assert!(one.wire(now).to_string().contains("liveActivity"));
        let record = one.retained_record();
        assert!(record["periods"]["today"]["sessions"].is_object());
        assert!(!record.to_string().contains("liveActivity"));
    }

    fn report(updated: &str, tracked: Option<&[&str]>, periods: Value, windows: Value) -> Device {
        let mut raw = json!({"updatedAt": updated, "periods": periods, "periodWindows": windows});
        if let Some(tracked) = tracked {
            raw["trackedClients"] = json!(tracked);
        }
        Device::new("peer", &raw, instant("2026-12-24T12:00:00Z"))
    }

    fn two_tools() -> Value {
        json!({
            "totalTokens":150, "costUsd":1.5, "cacheReadTokens":80, "cacheWriteTokens":15,
            "outputTokens":30, "unpricedTokens":10, "capabilities":{"tokenComponents":true},
            "clients":{"hermes":100,"codex":50}, "clientCosts":{"hermes":1.25,"codex":0.25},
            "clientCacheReads":{"hermes":60,"codex":20}, "clientOutputs":{"hermes":20,"codex":10},
            "clientCacheWrites":{"hermes":10,"codex":5}, "clientUnpricedTokens":{"hermes":10},
            "models":{"sonnet":100,"gpt":50}, "modelCosts":{"sonnet":1.25,"gpt":0.25},
            "modelOutputs":{"sonnet":20,"gpt":10},
            "clientModels":{"hermes":{"sonnet":100},"codex":{"gpt":50}},
            "clientModelCosts":{"hermes":{"sonnet":1.25},"codex":{"gpt":0.25}},
        })
    }

    fn codex_only(tokens: u64) -> Value {
        json!({
            "totalTokens":tokens, "costUsd":0.5, "outputTokens":15,
            "clients":{"codex":tokens,"hermes":0}, "clientCosts":{"codex":0.5},
            "models":{"gpt":tokens}, "clientModels":{"codex":{"gpt":tokens}},
        })
    }

    #[test]
    fn a_tool_a_device_stops_tracking_keeps_its_usage() {
        let periods = |period: Value| json!({"today":period,"month":period,"allTime":period});
        let first = report(
            "2026-12-24T12:00:00Z",
            Some(&["codex", "hermes"]),
            periods(two_tools()),
            Value::Null,
        );
        let mut device = report(
            "2026-12-24T12:01:00Z",
            Some(&["codex"]),
            periods(codex_only(75)),
            Value::Null,
        );
        device.carry_usage(Some(&first));
        // It stays with every later upload too, and counts once.
        for minute in 2..4 {
            let mut next = report(
                &format!("2026-12-24T12:0{minute}:00Z"),
                Some(&["codex"]),
                periods(codex_only(75)),
                Value::Null,
            );
            next.carry_usage(Some(&device));
            device = next;
        }
        let now = instant("2026-12-24T12:05:00Z");
        let wire = device.wire(now);
        assert_eq!(wire["trackedClients"], json!(["codex"]));
        assert_eq!(wire["periodProjectsOmitted"]["today"], 1);
        for key in PERIODS {
            let period = &wire["periods"][key];
            assert_eq!(period["totalTokens"], 175, "{key}");
            assert_eq!(period["costUsd"], 1.75);
            assert_eq!(period["clients"], json!({"codex":75,"hermes":100}));
            assert_eq!(period["models"], json!({"gpt":75,"sonnet":100}));
            assert_eq!(period["clientModels"]["hermes"]["sonnet"], 100);
            assert_eq!(period["clientModelCosts"]["hermes"]["sonnet"], 1.25);
            assert_eq!(period["outputTokens"], 35);
            assert_eq!(period["modelOutputs"]["sonnet"], 20);
            assert_eq!(period["cacheReadTokens"], 60);
            assert_eq!(period["unpricedTokens"], 10);
            assert_eq!(period["capabilities"]["tokenComponents"], true);
        }
        assert_eq!(
            device.period_bytes,
            serde_json::to_vec(&device.periods).unwrap().len()
        );
        let merged = combined(None, vec![&device], now, now.date_naive());
        assert_eq!(merged.stats["periods"]["allTime"]["totalTokens"], 175);

        // Tracked again, the tool's own numbers count.
        let mut again = report(
            "2026-12-24T12:06:00Z",
            Some(&["codex", "hermes"]),
            periods(codex_only(75)),
            Value::Null,
        );
        again.carry_usage(Some(&device));
        assert_eq!(again.wire(now)["periods"]["allTime"]["totalTokens"], 75);
        // Without the list, the upload is all there is.
        let mut silent = report(
            "2026-12-24T12:06:00Z",
            None,
            periods(codex_only(75)),
            Value::Null,
        );
        silent.carry_usage(Some(&device));
        assert_eq!(silent.wire(now)["periods"]["allTime"]["totalTokens"], 75);
    }

    #[test]
    fn a_shared_model_of_a_kept_tool_has_no_known_parts() {
        let shared = json!({
            "totalTokens":150, "outputTokens":30, "capabilities":{"tokenComponents":true},
            "clients":{"hermes":100,"codex":50}, "clientOutputs":{"hermes":20,"codex":10},
            "models":{"gpt":150}, "modelOutputs":{"gpt":30},
            "clientModels":{"hermes":{"gpt":100},"codex":{"gpt":50}},
        });
        let at = "2026-12-24T12:00:00Z";
        let first = report(
            at,
            Some(&["codex", "hermes"]),
            json!({"allTime":shared}),
            Value::Null,
        );
        let mut next = report(
            at,
            Some(&["codex"]),
            json!({"allTime":codex_only(75)}),
            Value::Null,
        );
        next.carry_usage(Some(&first));
        let period = next.periods[2].as_ref().unwrap();
        assert_eq!(period["models"]["gpt"], 175);
        assert_eq!(period["modelUnclassifiedTokens"]["gpt"], 100);
        assert_eq!(period["clientOutputs"]["hermes"], 20);
        assert_eq!(period["capabilities"]["tokenComponents"], false);
    }

    /// The cases of Javis's own test, with his window ends.
    #[test]
    fn a_kept_tool_ends_with_the_devices_own_day_and_month() {
        let kept = |key: &str, before: Value, after: Value, from: &str, to: &str| {
            let hermes = json!({"totalTokens":50,"clients":{"hermes":50}});
            let window = |value: Value| json!({key: value});
            let first = report(from, None, json!({key: hermes}), window(before));
            let mut next = report(to, Some(&["codex"]), json!({}), window(after));
            next.carry_usage(Some(&first));
            let idx = PERIODS.iter().position(|name| *name == key).unwrap();
            let period = next.periods[idx].as_ref();
            period.map_or(0, |period| count(&period["totalTokens"]).unwrap())
        };
        let today = |before: &Value, after: &Value, from: &str, to: &str| {
            kept("today", before.clone(), after.clone(), from, to)
        };
        let (before, after) = ("2026-11-30T15:30:00Z", "2026-11-30T16:30:00Z");
        let closed = json!({"endsAt":"2026-11-30T16:00:00Z"});
        let open = json!({"endsAt":"2026-12-01T16:00:00Z"});
        let none = Value::Null;
        assert_eq!(today(&closed, &open, before, after), 0);
        assert_eq!(today(&open, &closed, after, before), 0);
        assert_eq!(today(&closed, &none, before, after), 0);
        assert_eq!(today(&none, &open, before, after), 50);
        let same_end = json!({"endsAt":"2026-12-02T00:00:00+08:00"});
        assert_eq!(today(&open, &same_end, after, "2026-12-01T01:00:00Z"), 50);
        assert_eq!(today(&open, &none, after, "2026-12-01T01:00:00Z"), 0);
        assert_eq!(today(&open, &open, after, "2026-12-01T16:00:00Z"), 0);
        let end = "2026-12-01T10:00:00Z";
        let kiritimati = json!({"key":"2026-12-01","endsAt":end});
        let honolulu = json!({"key":"2026-11-30","endsAt":end});
        assert_eq!(today(&kiritimati, &honolulu, before, after), 0);
        assert_eq!(kept("month", open.clone(), open.clone(), before, after), 50);
        assert_eq!(kept("month", closed.clone(), open, before, after), 0);
        assert_eq!(kept("allTime", closed.clone(), closed, before, end), 50);
    }

    #[test]
    fn a_limit_reading_from_the_future_is_as_old_as_its_arrival() {
        let now = instant("2026-12-24T12:00:00Z");
        let row = json!({
            "provider":"codex", "status":"ok", "updatedAt":"2026-12-24T23:00:00Z",
            "windows":[{"kind":"session","usedPercent":40}],
        });
        let raw = json!({"limits":{"updatedAt":"2027-01-01T00:00:00Z", "providers":[row]}});
        let limits = format!("{:?}", Device::new("peer", &raw, now).limits);
        assert_eq!(limits.matches("2026-12-24T12:00:00").count(), 2, "{limits}");
        // A clock that is half a day ahead sends a reading from ten minutes before.
        let row = json!({"provider":"codex", "status":"ok", "updatedAt":"2026-12-24T23:50:00Z"});
        let raw = json!({"updatedAt":"2026-12-25T00:00:00Z", "limits":{"providers":[row]}});
        let limits = format!("{:?}", Device::new("peer", &raw, now).limits);
        assert!(limits.contains("2026-12-24T11:50:00"), "{limits}");
    }

    #[test]
    fn kept_days_count_in_the_months_and_in_the_compact_calendar() {
        let now = instant("2026-12-10T12:00:00Z");
        let row = |key: &str, at: &str, codex: u64, cursor: u64| {
            let mut row = json!({key: at, "tokens": codex + cursor, "perClient": {}});
            for (tool, tokens) in [("codex", codex), ("cursor", cursor)] {
                if tokens > 0 {
                    row["perClient"][tool] = json!({"tokens": tokens});
                }
            }
            row
        };
        let device = |tracked: &[&str], daily: &[Value], monthly: Value, complete: bool| {
            let totals: Vec<_> = daily
                .iter()
                .map(|row| json!({"date": row["date"], "tokens": row["tokens"]}))
                .collect();
            let raw = json!({
                "updatedAt": "2026-12-10T12:00:00Z", "trackedClients": tracked,
                "history": {
                    "daily": daily, "monthly": monthly, "dailyTotals": totals,
                    "dailyTotalsRevision": "0".repeat(64),
                    "summary": {"activeDaysComplete": complete, "activeDays": 2, "totalTokens": 30},
                },
            });
            Device::new("one", &raw, now)
        };
        // The app has only the end of November and doesn't name its total.
        let days = [
            row("date", "2026-11-20", 0, 7),
            row("date", "2026-12-09", 10, 100),
            row("date", "2026-12-10", 20, 0),
        ];
        let december = json!([row("month", "2026-12", 30, 100)]);
        let app = device(&["codex", "cursor"], &days, december, true);
        let days = [
            row("date", "2026-12-09", 10, 0),
            row("date", "2026-12-10", 20, 0),
        ];
        let december = json!([row("month", "2026-12", 30, 0)]);
        let mut before = app;
        for _ in 0..3 {
            let mut agent = device(&["codex"], &days, december.clone(), true);
            let sent = HistoryDocument::recovery(&json!({
                "daily": days, "monthly": december, "dailyTotals": days,
                "summary": {"activeDaysComplete": true, "activeDays": 2, "totalTokens": 30},
            }));
            // The kept days mean that the calendar has to be asked for again.
            assert!(!agent.carry_usage(Some(&before)));
            let history = agent.history.wire().unwrap().clone();
            let tokens = |field: &str| {
                let rows = history[field].as_array().unwrap().iter();
                rows.map(|row| row["tokens"].as_u64().unwrap())
                    .collect::<Vec<_>>()
            };
            assert_eq!(tokens("daily"), [7, 110, 20]);
            assert_eq!(tokens("dailyTotals"), [7, 110, 20]);
            assert_eq!(tokens("monthly"), [7, 130]);
            assert_eq!(history["summary"]["totalTokens"], 137);
            assert_eq!(history["summary"]["activeDays"], 3);
            assert_eq!(history["summary"]["activeDaysComplete"], true);
            assert!(history.get("dailyTotalsRevision").is_none());
            // A recovered calendar comes from the agent alone too.
            let recovered = agent.complete_history(sent.unwrap());
            agent.restore_history(recovered);
            let recovered = agent.history.wire().unwrap();
            assert_eq!(recovered["dailyTotals"], history["dailyTotals"]);
            before = agent;
        }
        // Without the older days of the other program, the calendar isn't complete.
        let app = device(
            &["codex", "cursor"],
            &[row("date", "2026-12-09", 10, 100)],
            json!([]),
            false,
        );
        let mut agent = device(&["codex"], &days, december, true);
        agent.carry_usage(Some(&app));
        assert_eq!(
            agent.history.wire().unwrap()["summary"]["activeDaysComplete"],
            false
        );
    }

    #[test]
    fn a_quota_only_upload_keeps_the_tracked_tools_unless_it_names_them() {
        let first = report(
            "2026-12-24T12:00:00Z",
            Some(&["codex", "Claude Code"]),
            json!({"today":two_tools()}),
            Value::Null,
        );
        for (tracked, expected) in [
            (None, json!(["claude", "codex"])),
            (Some(json!(7)), json!(["claude", "codex"])),
            (Some(Value::Null), json!(["claude", "codex"])),
            (Some(json!([])), json!([])),
        ] {
            let mut raw = json!({"limitsOnly":true,"updatedAt":"2026-12-24T12:30:00Z"});
            if let Some(tracked) = tracked {
                raw["trackedClients"] = tracked;
            }
            let now = instant("2026-12-24T12:30:00Z");
            let mut limits = Device::new("peer", &raw, now);
            limits.carry_usage(Some(&first));
            let wire = limits.wire(now);
            assert_eq!(wire["trackedClients"], expected);
            assert_eq!(wire["updatedAt"], "2026-12-24T12:00:00Z");
            assert_eq!(wire["periods"]["today"]["totalTokens"], 150);
        }
    }

    #[test]
    fn legacy_components_keep_their_known_counts() {
        let legacy = |capabilities: Value| {
            period(&json!({
                "total_tokens":100, "cache_read_tokens":10, "output_tokens":30,
                "cost_usd":0.01, "capabilities":capabilities,
                "modelUnclassifiedTokens":{"demo":60},
            }))
            .unwrap()
        };
        let partial = legacy(json!({"tokenComponents":false}));
        assert_eq!(partial["totalTokens"], 100);
        assert_eq!(partial["cacheReadTokens"], 10);
        assert_eq!(partial["outputTokens"], 30);
        assert_eq!(partial["unclassifiedTokens"], 60);
        assert_eq!(partial["modelUnclassifiedTokens"]["demo"], 60);
        assert_eq!(partial["costUsd"], 0.01);
        let inferred = legacy(Value::Null);
        assert_eq!(inferred["capabilities"]["tokenComponents"], true);
        assert!(!inferred.contains_key("unclassifiedTokens"));
        let clamped = period(&json!({
            "totalTokens":100, "outputTokens":50, "unclassifiedTokens":100,
        }))
        .unwrap();
        assert_eq!(clamped["unclassifiedTokens"], 50);
    }

    #[test]
    fn a_live_update_without_new_history_does_not_certify_the_old_today_row() {
        let now = instant("2027-01-01T12:00:00Z");
        let first = Device::new(
            "peer",
            &json!({
                "updatedAt":now,"today":{"totalTokens":10},
                "periodWindows":{"today":{"key":"2027-01-01"}},
                "history":{"daily":[{"date":"2027-01-01","tokens":10}]},
            }),
            now,
        );
        let mut advanced = Device::new(
            "peer",
            &json!({
                "updatedAt":now,"today":{"totalTokens":25},
                "periodWindows":{"today":{"key":"2027-01-01"}},
            }),
            now,
        );
        assert_eq!(first.history_source().cutoff, None);
        advanced.carry_usage(Some(&first));
        let source = advanced.history_source();
        assert_eq!(source.history.unwrap()["daily"][0]["tokens"], 10);
        assert_eq!(source.cutoff, now.date_naive().pred_opt());

        let midnight = instant("2027-01-02T00:00:00Z");
        assert!(advanced.active_period(0, midnight).is_none());
        assert_eq!(
            advanced.history_source().cutoff,
            now.date_naive().pred_opt()
        );
        let mut tomorrow = Device::new(
            "peer",
            &json!({
                "updatedAt":midnight,"today":{"totalTokens":2},
                "periodWindows":{"today":{"key":"2027-01-02"}},
            }),
            midnight,
        );
        tomorrow.carry_usage(Some(&advanced));
        assert_eq!(
            tomorrow.history_source().cutoff,
            now.date_naive().pred_opt()
        );
    }
}
