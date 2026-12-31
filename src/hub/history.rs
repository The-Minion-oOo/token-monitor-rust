use crate::calendar::activity_start;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use super::devices::{add_value, cost, count};
use super::projects::normalized_client;

#[cfg(desktop)]
pub(crate) mod dashboard;

const NUMBERS: &[&str] = &[
    "tokens",
    "cacheReadTokens",
    "cacheWriteTokens",
    "outputTokens",
    "messages",
    "activeTimeMs",
    "unclassifiedTokens",
    "unpricedTokens",
];
const TIME_METRICS: &[&str] = &[
    "totalActiveTimeMs",
    "longestContinuousMs",
    "maxConcurrentSessions",
    "sessionCount",
];
const BREAKDOWNS: &[(&str, &str)] = &[
    ("perClient", "perClientOmitted"),
    ("perModel", "perModelOmitted"),
];
const MAX_BREAKDOWN_ENTRIES: usize = 512;
/// A history that would grow over this with the kept days stays as it came.
const MAX_KEPT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Default)]
enum HistoryChange {
    #[default]
    Omitted,
    Unavailable,
    Available(Arc<HistoryDocument>),
}

#[derive(Clone, Default)]
pub(super) struct HistoryUpdate {
    availability: Option<bool>,
    change: HistoryChange,
}

impl HistoryUpdate {
    pub(super) fn omitted(&self) -> bool {
        matches!(self.change, HistoryChange::Omitted)
    }

    pub(super) fn read(device: &Value) -> Self {
        let change = match device.get("history") {
            None => HistoryChange::Omitted,
            Some(history) => HistoryDocument::read(history)
                .map(|history| HistoryChange::Available(Arc::new(history)))
                .unwrap_or(HistoryChange::Unavailable),
        };
        Self {
            availability: device["historyAvailable"].as_bool(),
            change,
        }
    }

    pub(super) fn retain(&mut self, previous: Option<&Self>) -> bool {
        let mut retained = false;
        if let Some(previous) = previous {
            self.availability = self.availability.or(previous.availability);
            if matches!(self.change, HistoryChange::Omitted) {
                self.change.clone_from(&previous.change);
            } else if self.availability != Some(false)
                && let (HistoryChange::Available(current), HistoryChange::Available(previous)) =
                    (&mut self.change, &previous.change)
                && !current.wire["dailyTotals"].is_array()
                && current.wire["dailyTotalsOmitted"]
                    .as_u64()
                    .is_some_and(|omitted| omitted > 0)
                && current.wire["dailyTotalsRevision"].is_string()
                && current.wire["dailyTotalsRevision"] == previous.wire["dailyTotalsRevision"]
                && previous.wire["summary"]["activeDaysComplete"] == true
                && previous.wire["dailyTotals"].as_array().is_some_and(|rows| {
                    Some(rows.len() as u64) == current.wire["dailyTotalsOmitted"].as_u64()
                })
            {
                let mut wire = current.wire.clone();
                wire["dailyTotals"] = previous.wire["dailyTotals"].clone();
                wire["summary"]["activeDaysComplete"] = true.into();
                wire.as_object_mut().unwrap().remove("dailyTotalsOmitted");
                *current = Arc::new(HistoryDocument::new(wire));
                retained = true;
            }
        }
        if self.availability == Some(false)
            && let HistoryChange::Available(history) = &mut self.change
            && history.wire["summary"]["activeDaysComplete"] == true
        {
            let mut wire = history.wire.clone();
            wire["summary"]["activeDaysComplete"] = false.into();
            *history = Arc::new(HistoryDocument::new(wire));
        }
        retained
    }

    /// Adds the days that `previous` has of the tools this sender doesn't track. Another program on
    /// the same computer sent them.
    pub(super) fn keep_untracked(
        &mut self,
        previous: &Self,
        tracked: &BTreeSet<String>,
        today: NaiveDate,
    ) {
        if let (HistoryChange::Available(current), HistoryChange::Available(previous)) =
            (&mut self.change, &previous.change)
            && let Some(kept) = current.with_untracked(previous, tracked, today)
        {
            *current = Arc::new(kept);
        }
    }

    pub(super) fn complete(
        &self,
        history: HistoryDocument,
        tracked: &BTreeSet<String>,
        today: NaiveDate,
    ) -> HistoryDocument {
        let HistoryChange::Available(previous) = &self.change else {
            return history;
        };
        let kept = history.with_untracked(previous, tracked, today);
        kept.unwrap_or(history)
    }

    pub(super) fn available(&self) -> bool {
        self.availability != Some(false) && self.wire().is_some()
    }

    pub(super) fn wire(&self) -> Option<&Value> {
        match &self.change {
            HistoryChange::Available(history) => Some(&history.wire),
            _ => None,
        }
    }

    pub(super) fn encoded_size(&self) -> usize {
        match &self.change {
            HistoryChange::Available(history) => history.bytes,
            _ => 0,
        }
    }

    pub(super) fn recovery_size(&self, history: &HistoryDocument) -> Option<usize> {
        (self.availability != Some(false)).then_some(history.bytes)
    }

    pub(super) fn restore(&mut self, history: HistoryDocument) -> bool {
        let changed = self.wire() != Some(&history.wire);
        if changed {
            self.change = HistoryChange::Available(Arc::new(history));
        }
        changed
    }
}

#[derive(Clone)]
pub(super) struct HistoryDocument {
    wire: Value,
    bytes: usize,
}

impl HistoryDocument {
    fn new(wire: Value) -> Self {
        let bytes = serde_json::to_vec(&wire)
            .expect("JSON history serializes")
            .len();
        Self { wire, bytes }
    }

    fn read(raw: &Value) -> Option<Self> {
        if !raw["daily"].is_array() && !raw["monthly"].is_array() && !raw["dailyTotals"].is_array()
        {
            return None;
        }
        let daily = normalize_rows(&raw["daily"], "date", true);
        let monthly = normalize_rows(&raw["monthly"], "month", true);
        let mut wire =
            json!({"daily":daily, "monthly":monthly, "summary":{"activeDaysComplete":false}});
        for field in [
            "activeDays",
            "activeTimeMs",
            "currentStreak",
            "longestStreak",
            "messages",
            "peakDayTokens",
            "totalTokens",
            "unpricedTokens",
        ] {
            if let Some(value) = count(&raw["summary"][field]) {
                wire["summary"][field] = value.into();
            }
        }
        if let Some(value) = cost(&raw["summary"]["totalCost"]) {
            wire["summary"]["totalCost"] = json!(value);
        }
        if let Some(model) = raw["summary"]["favoriteModel"].as_str() {
            let model =
                (!model.is_empty()).then(|| crate::scanner_report::canonical_model_label(model));
            wire["summary"]["favoriteModel"] = model.as_deref().unwrap_or("").into();
        }
        // The yearly recap of a device tells its longest run and its most sessions at once.
        if raw["summary"]["timeMetrics"].is_object() {
            let read = |field: &str| {
                Some((
                    field.to_owned(),
                    count(&raw["summary"]["timeMetrics"][field])?.into(),
                ))
            };
            let metrics = TIME_METRICS.iter().filter_map(|field| read(field));
            wire["summary"]["timeMetrics"] = Value::Object(metrics.collect());
        }
        if raw["dailyTotals"].is_array() {
            let totals = normalize_rows(&raw["dailyTotals"], "date", false);
            let has_all_dates = raw["dailyTotals"]
                .as_array()
                .is_some_and(|rows| rows.len() == totals.len());
            wire["dailyTotals"] = totals.into();
            wire["summary"]["activeDaysComplete"] =
                (has_all_dates && raw["summary"]["activeDaysComplete"] == true).into();
        }
        if let Some(omitted) = count(&raw["dailyTotalsOmitted"]) {
            wire["dailyTotalsOmitted"] = omitted.into();
        }
        if let Some(revision) = raw["dailyTotalsRevision"].as_str()
            && revision.len() == 64
            && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            wire["dailyTotalsRevision"] = revision.into();
        }
        Some(Self::new(wire))
    }

    /// The same history with the untracked tools of `previous`, or nothing without any.
    fn with_untracked(
        &self,
        previous: &Self,
        tracked: &BTreeSet<String>,
        today: NaiveDate,
    ) -> Option<Self> {
        let window = activity_start(today)..=today;
        let days: Vec<_> = rows(&previous.wire["daily"])
            .filter(|row| {
                let day = row_key(row, "date").and_then(parse_date);
                day.is_some_and(|day| window.contains(&day))
            })
            .collect();
        let mut months = months(days.iter().copied()).0;
        // A month in the history can have more than its days.
        for row in rows(&previous.wire["monthly"]) {
            if let Some((month, row)) = row_key(row, "month").zip(row.as_object()) {
                months.insert(month.into(), (row.clone(), 0));
            }
        }
        let through = today.to_string();
        let months: Vec<Value> = months
            .into_iter()
            .filter(|(month, _)| month.as_str() <= &through[..7])
            .map(|(_, (row, _))| row.into())
            .collect();

        let mut wire = self.wire.clone();
        let kept = add_untracked(&mut wire["daily"], days.into_iter(), "date", tracked);
        let more = add_untracked(&mut wire["monthly"], months.iter(), "month", tracked);
        if kept.is_empty() && more.is_empty() {
            return None;
        }
        let sum = |parts: &[Value]| {
            parts
                .iter()
                .filter_map(|row| count(&row["tokens"]))
                .sum::<u64>()
        };
        if let Some(total) = count(&wire["summary"]["totalTokens"]) {
            wire["summary"]["totalTokens"] = total.checked_add(sum(&more))?.into();
        }
        if let Some(active) = count(&wire["summary"]["activeDays"]) {
            let was_quiet = |part: &&Value| {
                rows(&self.wire["daily"])
                    .all(|row| row["date"] != part["date"] || count(&row["tokens"]) == Some(0))
            };
            wire["summary"]["activeDays"] =
                (active + kept.iter().filter(was_quiet).count() as u64).into();
        }
        // The next history that leaves the totals out means those without the kept days.
        wire.as_object_mut()?.remove("dailyTotalsRevision");
        if wire["dailyTotals"].is_array() {
            let known: BTreeSet<_> = rows(&previous.wire["daily"])
                .map(|row| row["date"].as_str())
                .collect();
            let complete = wire["summary"]["activeDaysComplete"] == true
                && previous.wire["summary"]["activeDaysComplete"] == true
                && rows(&previous.wire["dailyTotals"])
                    .all(|row| known.contains(&row["date"].as_str()));
            wire["summary"]["activeDaysComplete"] = complete.into();
            let totals = normalize_rows(&kept.into(), "date", false);
            let both = [
                &json!({"rows": wire["dailyTotals"]}),
                &json!({"rows": totals}),
            ];
            wire["dailyTotals"] = merge_rows(&both, "rows", "date", None).0.into();
        }
        Some(Self::new(wire)).filter(|kept| kept.bytes <= MAX_KEPT_BYTES)
    }

    pub(super) fn recovery(raw: &Value) -> Option<Self> {
        let history = Self::read(raw)?;
        (history.wire["summary"]["activeDaysComplete"] == true).then_some(history)
    }
}

pub(crate) fn parse_date(value: &str) -> Option<NaiveDate> {
    if value.len() != 10 {
        return None;
    }
    let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
    (date.to_string() == value).then_some(date)
}

fn row_key<'a>(row: &'a Value, key: &str) -> Option<&'a str> {
    let value = row[key].as_str()?;
    let date = if key == "month" {
        if value.len() != 7 {
            return None;
        }
        parse_date(&format!("{value}-01"))
    } else {
        parse_date(value)
    };
    date.map(|_| value)
}

fn number_fields(raw: &Value) -> Option<Map<String, Value>> {
    let tokens = count(&raw["tokens"])?;
    let mut fields: Map<String, Value> = NUMBERS
        .iter()
        .filter_map(|&name| count(&raw[name]).map(|number| (name.into(), number.into())))
        .collect();
    if let Some(cost) = cost(&raw["cost"]) {
        fields.insert("cost".into(), json!(cost));
    }
    for name in ["unpricedTokens", "unclassifiedTokens"] {
        if let Some(value) = fields.get_mut(name) {
            *value = count(value).unwrap_or(0).min(tokens).into();
        }
    }
    if let Some(available) = raw["tokenComponentsAvailable"].as_bool() {
        fields.insert("tokenComponentsAvailable".into(), available.into());
    }
    Some(fields)
}

fn normalize_rows(value: &Value, key: &str, detailed: bool) -> Vec<Value> {
    normalize_rows_with_limit(value, key, detailed, MAX_BREAKDOWN_ENTRIES)
}

fn normalize_rows_with_limit(
    value: &Value,
    key: &str,
    detailed: bool,
    max_entries: usize,
) -> Vec<Value> {
    rows(value)
        .filter_map(|entry| {
            let key_value = row_key(entry, key)?;
            let mut row = if detailed {
                number_fields(entry)?
            } else {
                let mut compact = number_fields(entry)?;
                compact.retain(|name, _| {
                    matches!(
                        name.as_str(),
                        "tokens" | "cost" | "activeTimeMs" | "unpricedTokens"
                    )
                });
                compact
            };
            if detailed {
                for &(name, omitted) in BREAKDOWNS {
                    let items = entry[name].as_object();
                    if entry[omitted] == true
                        || items.is_some_and(|items| items.len() > max_entries)
                    {
                        row.insert(omitted.into(), true.into());
                    } else if let Some(items) = items {
                        let values: Map<String, Value> = items
                            .iter()
                            .filter_map(|(label, fields)| {
                                if label.is_empty()
                                    || label.len() > 256
                                    || label.chars().any(char::is_control)
                                {
                                    return None;
                                }
                                number_fields(fields).map(|fields| (label.clone(), fields.into()))
                            })
                            .collect();
                        row.insert(name.into(), values.into());
                    }
                }
            }
            row.insert(key.into(), key_value.into());
            Some((key_value, row.into()))
        })
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

#[cfg(test)]
#[test]
fn review_a_detailed_history_can_omit_an_over_limit_breakdown_and_keep_totals() {
    let values = json!([{
        "date": "2026-12-28",
        "tokens": 140,
        "cost": 0.5,
        "perClient": {"codex": {"tokens": 70}, "claude": {"tokens": 70}},
        "perModel": {"gpt-5": {"tokens": 140}},
    }]);
    let normalized = normalize_rows_with_limit(&values, "date", true, 1);
    assert_eq!(normalized[0]["tokens"], 140);
    assert_eq!(normalized[0]["cost"], 0.5);
    assert!(normalized[0].get("perClient").is_none());
    assert_eq!(normalized[0]["perClientOmitted"], true);
    assert_eq!(normalized[0]["perModel"]["gpt-5"]["tokens"], 140);
    let mut result = json!({"perClient":{"codex":{"tokens":70}}});
    let second = json!({"perClient":{"claude":{"tokens":70}}});
    merge_breakdown(
        result.as_object_mut().unwrap(),
        second.as_object().unwrap(),
        "perClient",
        "perClientOmitted",
        1,
    )
    .unwrap();
    assert_eq!(result, json!({"perClientOmitted":true}));
    merge_breakdown(
        result.as_object_mut().unwrap(),
        second.as_object().unwrap(),
        "perClient",
        "perClientOmitted",
        1,
    )
    .unwrap();
    assert_eq!(result, json!({"perClientOmitted":true}));
    assert!(untracked_part(&values[0], "date", &BTreeSet::new(), Some(&result)).is_none());
    let existing = json!({"perClient":{" Codex CLI ":{"tokens":2},"claude":{"tokens":0}}});
    let preserved = untracked_part(&values[0], "date", &BTreeSet::new(), Some(&existing)).unwrap();
    assert_eq!(preserved["tokens"], 70);
    assert_eq!(preserved["perClient"]["claude"]["tokens"], 70);
}

/// The fields a desktop export may include from a connected Hub.
#[cfg(desktop)]
fn export_rows(value: &Value, key: &str, detailed: bool) -> Vec<Value> {
    let mut rows = normalize_rows(value, key, detailed);
    for row in &mut rows {
        for &(name, _) in BREAKDOWNS {
            let Some(items) = row.get_mut(name).and_then(Value::as_object_mut) else {
                continue;
            };
            for (label, usage) in std::mem::take(items) {
                let label = if name == "perClient" {
                    std::borrow::Cow::Borrowed(
                        super::device_report::tool(&label).map_or("other", |tool| tool.id()),
                    )
                } else {
                    crate::scanner_report::canonical_model_label(&label)
                };
                match items.get_mut(label.as_ref()) {
                    Some(current) => {
                        let mut sum = current.clone();
                        if let Some((sum_fields, usage)) =
                            sum.as_object_mut().zip(usage.as_object())
                            && add_fields(sum_fields, usage).is_some()
                        {
                            *current = sum;
                        }
                    }
                    None => {
                        items.insert(label.into_owned(), usage);
                    }
                }
            }
        }
    }
    rows
}

fn rows(value: &Value) -> impl DoubleEndedIterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Coverage {
    from: Option<NaiveDate>,
    through: Option<NaiveDate>,
    missing_devices: usize,
    compact_through: Option<NaiveDate>,
}

fn continuous_coverage(daily: &Value, today: NaiveDate) -> Coverage {
    let mut dates = rows(daily)
        .rev()
        .filter_map(|row| parse_date(row["date"].as_str()?))
        .filter(|day| *day <= today);
    let through = dates.next();
    let mut from = through;
    for date in dates {
        if date.succ_opt() != from {
            break;
        }
        from = Some(date);
    }
    Coverage {
        from,
        through,
        missing_devices: usize::from(from.is_none()),
        compact_through: None,
    }
}

pub(super) struct Source<'a> {
    pub history: Option<&'a Value>,
    pub zero_usage: bool,
    pub reports_current: bool,
    pub cutoff: Option<NaiveDate>,
}

impl Source<'_> {
    fn empty_zero(&self) -> bool {
        self.zero_usage
            && self.history.is_none_or(|history| {
                ["daily", "monthly", "dailyTotals"]
                    .iter()
                    .all(|key| history[*key].as_array().is_none_or(Vec::is_empty))
                    && [
                        &history["dailyTotalsOmitted"],
                        &history["summary"]["activeDays"],
                        &history["summary"]["totalTokens"],
                    ]
                    .iter()
                    .all(|value| count(value).unwrap_or(0) == 0)
            })
    }
}

fn add_fields(current: &mut Map<String, Value>, additions: &Map<String, Value>) -> Option<()> {
    if current.contains_key("tokens") && current.contains_key("date") {
        let available = current
            .get("tokenComponentsAvailable")
            .is_some_and(|value| value == true)
            && additions
                .get("tokenComponentsAvailable")
                .is_some_and(|value| value == true);
        current.insert("tokenComponentsAvailable".into(), available.into());
    }
    for (key, value) in additions {
        if matches!(key.as_str(), "date" | "month" | "tokenComponentsAvailable")
            || BREAKDOWNS
                .iter()
                .any(|&(name, omitted)| key == name || key == omitted)
        {
            continue;
        }
        if let Some(old) = current.get_mut(key) {
            add_value(old, value, key == "cost")?;
        } else {
            current.insert(key.clone(), value.clone());
        }
    }
    for &(name, omitted) in BREAKDOWNS {
        merge_breakdown(current, additions, name, omitted, MAX_BREAKDOWN_ENTRIES)?;
    }
    Some(())
}

fn merge_breakdown(
    current: &mut Map<String, Value>,
    additions: &Map<String, Value>,
    name: &str,
    omitted: &str,
    limit: usize,
) -> Option<()> {
    let incoming = additions.get(name).and_then(Value::as_object);
    let prior = current.get(name).and_then(Value::as_object);
    let too_many = incoming.is_some_and(|incoming| {
        let prior_len = prior.map_or(0, Map::len);
        let new = incoming
            .keys()
            .filter(|label| prior.is_none_or(|prior| !prior.contains_key(*label)));
        new.take(limit.saturating_sub(prior_len) + 1).count() + prior_len > limit
    });
    if current.get(omitted).is_some_and(|value| value == true)
        || additions.get(omitted).is_some_and(|value| value == true)
        || too_many
    {
        current.remove(name);
        current.insert(omitted.into(), true.into());
    } else if let Some(incoming) = incoming {
        let current = current
            .entry(name)
            .or_insert_with(|| Value::Object(Map::new()));
        let current = current.as_object_mut()?;
        for (label, counts) in incoming {
            if let Some(prior) = current.get_mut(label) {
                add_fields(prior.as_object_mut()?, counts.as_object()?)?;
            } else {
                current.insert(label.clone(), counts.clone());
            }
        }
    }
    Some(())
}

/// The usage in `row` of the tools that are neither tracked nor in `target`.
fn untracked_part(
    row: &Value,
    key: &str,
    tracked: &BTreeSet<String>,
    target: Option<&Value>,
) -> Option<Value> {
    let mut part = Map::from_iter([
        (key.to_owned(), row[key].clone()),
        ("tokens".into(), 0.into()),
    ]);
    if key == "date" {
        part.insert("tokenComponentsAvailable".into(), true.into());
    }
    if target.is_some_and(|target| target["perClientOmitted"] == true) {
        return None;
    }
    let reported: BTreeSet<_> = target
        .and_then(|target| target["perClient"].as_object())
        .into_iter()
        .flatten()
        .filter(|(_, fields)| count(&fields["tokens"]).unwrap_or(0) > 0)
        .filter_map(|(name, _)| normalized_client(name))
        .collect();
    for (client, fields) in row["perClient"].as_object()? {
        let Some(name) = normalized_client(client) else {
            continue;
        };
        let tokens = count(&fields["tokens"]).unwrap_or(0);
        if tokens == 0 || reported.contains(&name) || tracked.contains(&name) {
            continue;
        }
        let mut added = fields.as_object()?.clone();
        if fields["tokenComponentsAvailable"] != true {
            let known = ["cacheReadTokens", "cacheWriteTokens", "outputTokens"];
            let known = known.iter().filter_map(|part| count(&fields[*part])).sum();
            added
                .entry("unclassifiedTokens")
                .or_insert(tokens.saturating_sub(known).into());
        }
        added.insert("perClient".into(), json!({ client: fields }));
        add_fields(&mut part, &added)?;
    }
    (part["tokens"] != 0).then(|| part.into())
}

/// Adds those parts of `source` to the rows and returns them.
fn add_untracked<'a>(
    target: &mut Value,
    source: impl Iterator<Item = &'a Value>,
    key: &str,
    tracked: &BTreeSet<String>,
) -> Vec<Value> {
    let mut merged: BTreeMap<String, Value> = rows(target)
        .filter_map(|row| Some((row_key(row, key)?.to_owned(), row.clone())))
        .collect();
    let mut kept = Vec::new();
    for row in source {
        let Some(label) = row_key(row, key) else {
            continue;
        };
        let current = merged.get(label);
        let Some(part) = untracked_part(row, key, tracked, current) else {
            continue;
        };
        let mut sum = current.unwrap_or(&part).clone();
        if current.is_some()
            && add_fields(sum.as_object_mut().unwrap(), part.as_object().unwrap()).is_none()
        {
            continue;
        }
        merged.insert(label.into(), sum);
        kept.push(part);
    }
    *target = merged.into_values().collect();
    kept
}

fn merge_rows(
    sources: &[&Value],
    field: &str,
    key: &str,
    window: Option<(NaiveDate, NaiveDate)>,
) -> (Vec<Value>, bool) {
    let mut merged = BTreeMap::<&str, Value>::new();
    let mut overflow = false;
    for source in sources {
        for row in rows(&source[field]) {
            let Some(label) = row_key(row, key) else {
                continue;
            };
            if window.is_some_and(|(from, through)| {
                parse_date(label).is_some_and(|date| date < from || date > through)
            }) {
                continue;
            }
            let entry = merged.entry(label);
            match entry {
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    if let Some(current) = entry.get_mut().as_object_mut()
                        && add_fields(current, row.as_object().unwrap()).is_none()
                    {
                        *entry.get_mut() = Value::Null;
                        overflow = true;
                    }
                }
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(row.clone());
                }
            }
        }
    }
    (
        merged
            .into_values()
            .filter(|value| !value.is_null())
            .collect(),
        overflow,
    )
}

pub(super) fn aggregate(sources: &[Source<'_>], today: NaiveDate) -> Value {
    let sources: Vec<_> = sources
        .iter()
        .filter(|source| !source.empty_zero())
        .collect();
    let histories: Vec<_> = sources.iter().filter_map(|source| source.history).collect();
    let (daily, bad_daily) = merge_rows(
        &histories,
        "daily",
        "date",
        Some((activity_start(today), today)),
    );
    let (monthly, bad_monthly) = merge_rows(&histories, "monthly", "month", None);
    let mut coverage = Coverage {
        from: Some(activity_start(today)),
        through: None,
        missing_devices: usize::from(bad_daily),
        compact_through: Some(today),
    };
    for source in &sources {
        let Some(history) = source.history else {
            coverage.missing_devices += 1;
            coverage.compact_through = None;
            continue;
        };
        let available = continuous_coverage(&history["daily"], today);
        coverage.missing_devices += available
            .missing_devices
            .max(usize::from(!source.reports_current));
        coverage.from = coverage.from.max(available.from);
        if let Some(end) = available.through {
            let end = source.cutoff.map_or(end, |cutoff| end.min(cutoff));
            coverage.through = Some(coverage.through.map_or(end, |previous| previous.min(end)));
        }
        let last_compact = rows(&history["dailyTotals"])
            .rev()
            .filter_map(|row| parse_date(row["date"].as_str()?))
            .find(|date| *date <= today);
        let end = available.through.max(last_compact);
        coverage.compact_through = coverage.compact_through.zip(end).map(|(previous, end)| {
            previous.min(source.cutoff.map_or(end, |cutoff| end.min(cutoff)))
        });
    }
    if coverage.through.is_none() || coverage.through < coverage.from {
        coverage.from = None;
        coverage.through = None;
    }
    let complete = !histories.is_empty()
        && sources.iter().all(|source| {
            source.history.is_some_and(|history| {
                source.reports_current
                    && history["dailyTotals"].is_array()
                    && history["summary"]["activeDaysComplete"] == true
            })
        });
    let (compact, bad_compact) = if complete {
        merge_rows(
            &histories,
            "dailyTotals",
            "date",
            Some((NaiveDate::MIN, today)),
        )
    } else {
        (Vec::new(), false)
    };
    let complete = complete && !bad_compact;
    let active = if complete { &compact } else { &daily };
    let total_tokens = (!bad_monthly)
        .then(|| {
            monthly
                .iter()
                .try_fold(0_u64, |sum, row| sum.checked_add(count(&row["tokens"])?))
                .filter(|sum| *sum <= i64::MAX as u64)
        })
        .flatten();
    let mut summary = summary(&daily, &monthly, active, today, complete);
    summary["totalTokens"] = json!(total_tokens);
    let mut wire = json!({
        "daily":daily, "monthly":monthly, "coverage":coverage, "summary":summary,
    });
    if complete {
        wire["dailyTotals"] = compact.into();
    }
    wire
}

fn sum_counters(values: impl Iterator<Item = u64>) -> Option<u64> {
    let mut values = values.peekable();
    values.peek()?;
    values
        .try_fold(0_u64, |sum, value| sum.checked_add(value))
        .filter(|sum| count(&(*sum).into()).is_some())
}

fn favorite_model(rows: &[Value]) -> String {
    let mut models = BTreeMap::new();
    for (name, value) in rows
        .iter()
        .filter_map(|row| row["perModel"].as_object())
        .flatten()
    {
        let Some(tokens) = count(&value["tokens"]).filter(|tokens| *tokens > 0) else {
            continue;
        };
        *models
            .entry(crate::scanner_report::canonical_model_label(name))
            .or_insert(0_u128) += u128::from(tokens);
    }
    models
        .into_iter()
        .max_by(|(a, left), (b, right)| left.cmp(right).then_with(|| b.cmp(a)))
        .map_or_else(String::new, |(model, _)| model.into_owned())
}

fn summary(
    daily: &[Value],
    monthly: &[Value],
    active: &[Value],
    today: NaiveDate,
    complete: bool,
) -> Value {
    let (mut previous, mut run, mut longest) = (None::<NaiveDate>, 0, 0);
    let (mut days, mut peak) = (0, 0);
    for row in active {
        let Some(date) = row["date"]
            .as_str()
            .and_then(parse_date)
            .filter(|date| *date <= today)
        else {
            continue;
        };
        let tokens = count(&row["tokens"]).unwrap_or(0);
        if tokens == 0 {
            continue;
        }
        days += 1;
        peak = peak.max(tokens);
        run = if date.pred_opt() == previous {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        previous = Some(date);
    }
    let total_cost = monthly
        .iter()
        .filter_map(|row| cost(&row["cost"]))
        .sum::<f64>();
    let time = if monthly.is_empty() { daily } else { monthly };
    let active_time = sum_counters(time.iter().filter_map(|row| count(&row["activeTimeMs"])));
    let messages = monthly
        .iter()
        .filter_map(|row| row["perClient"].as_object())
        .flat_map(Map::values)
        .filter_map(|row| count(&row["messages"]));
    let unpriced = monthly
        .iter()
        .filter_map(|row| Some(count(&row["unpricedTokens"])?.min(count(&row["tokens"])?)));
    let mut result = json!({
        "totalCost": total_cost,
        "activeDaysComplete": complete,
        "activeDays": days,
        "peakDayTokens": peak,
        "currentStreak": if previous == Some(today) { run } else { 0 },
        "longestStreak": longest,
        "favoriteModel": if daily.iter().any(|row| row["perModelOmitted"] == true) {
            String::new()
        } else {
            favorite_model(daily)
        },
    });
    if !monthly.iter().any(|row| row["perClientOmitted"] == true)
        && let Some(messages) = sum_counters(messages)
    {
        result["messages"] = messages.into();
    }
    if let Some(time) = active_time {
        result["activeTimeMs"] = time.into();
    }
    if let Some(unpriced) = sum_counters(unpriced).filter(|tokens| *tokens > 0) {
        result["unpricedTokens"] = unpriced.into();
    }
    result
}

/// How strong a day is on a calendar, from 0 to 4 beside the largest one.
fn intensity(value: f64, most: f64) -> u8 {
    match value / most {
        share if share >= 0.75 => 4,
        share if share >= 0.5 => 3,
        share if share >= 0.25 => 2,
        share if share > 0.0 => 1,
        _ => 0,
    }
}

/// Adds what clients expect of each day besides its figures: how strong it is, and which tokens
/// are of an unknown kind.
pub(super) fn complete_days(history: &mut Value) {
    let tokens = |row: &Value| count(&row["tokens"]).unwrap_or(0);
    let price = |row: &Value| cost(&row["cost"]).unwrap_or(0.0);
    let days = rows(&history["daily"]);
    let most = days.fold((0_u64, 0.0_f64), |(most, dear), row| {
        (most.max(tokens(row)), dear.max(price(row)))
    });
    for row in history["daily"].as_array_mut().into_iter().flatten() {
        let all = tokens(row);
        let by_tokens = intensity(all as f64, most.0 as f64);
        let by_cost = intensity(price(row), most.1);
        row["tokenIntensity"] = by_tokens.into();
        row["costIntensity"] = by_cost.into();
        // Older clients know only this one.
        row["intensity"] = by_cost.into();
        if row["tokenComponentsAvailable"] != true && row["unclassifiedTokens"].is_null() {
            let known = ["cacheReadTokens", "cacheWriteTokens", "outputTokens"];
            let known: u64 = known.iter().filter_map(|part| count(&row[*part])).sum();
            row["unclassifiedTokens"] = all.saturating_sub(known).into();
        }
    }
}

pub(crate) fn decorate_stats(stats: &mut Value, history: &Value) {
    let mut hash = DefaultHasher::new();
    history.hash(&mut hash);
    stats["historyRevision"] = format!("{:016x}", hash.finish()).into();
    let preview = |field: &str, size: usize| {
        rows(&history[field])
            .rev()
            .take(size)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|row| {
                let mut object = row.as_object().cloned().unwrap_or_default();
                for &(field, omitted) in BREAKDOWNS {
                    object.remove(field);
                    object.remove(omitted);
                }
                Value::Object(object)
            })
            .collect::<Vec<_>>()
    };
    stats["historyPreview"] = json!({
        "daily":preview("daily", 30), "monthly":preview("monthly", 12), "summary":history["summary"],
    });
}

pub(crate) fn decorate_device_revision(stats: &mut Value, devices: &mut Value) {
    let mut hash = DefaultHasher::new();
    for device in rows(&devices["devices"]) {
        device["deviceId"].hash(&mut hash);
        device["historyAvailable"].hash(&mut hash);
        device["history"].hash(&mut hash);
        device["historyThrough"].hash(&mut hash);
        device["retainedToday"].hash(&mut hash);
        device["periodWindows"]["today"].hash(&mut hash);
        device["periodWindows"]["timeZone"].hash(&mut hash);
    }
    let revision = format!("{:016x}", hash.finish());
    stats["deviceHistoryRevision"] = revision.as_str().into();
    devices["deviceHistoryRevision"] = revision.into();
}

#[cfg(desktop)]
pub(crate) fn keep_local_preview_attribution(stats: &mut Value, history: &Value) {
    if let Some(daily) = history["daily"].as_array() {
        stats["historyPreview"]["daily"] = json!(daily[daily.len().saturating_sub(30)..]);
    }
}

/// The sum of the days in each month, and how many there are.
type Months = BTreeMap<String, (Map<String, Value>, usize)>;

fn months<'a>(daily: impl Iterator<Item = &'a Value>) -> (Months, bool) {
    let mut months = Months::new();
    let mut invalid = false;
    for row in daily {
        let Some(day) = row_key(row, "date") else {
            invalid = true;
            continue;
        };
        let month = &day[..7];
        let (total, observed) = months
            .entry(month.into())
            .or_insert_with(|| (Map::from_iter([("month".into(), month.into())]), 0));
        if add_fields(total, row.as_object().unwrap()).is_none() {
            invalid = true;
            continue;
        }
        *observed += 1;
    }
    (months, invalid)
}

#[cfg(all(desktop, test))]
#[test]
fn review_a_merged_export_leaves_out_a_month_with_an_incomplete_device() {
    let today = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
    let local = local(
        &[
            json!({"date": "2025-12-31", "tokens": 200}),
            json!({"date": "2026-01-01", "tokens": 300}),
            json!({"date": "2026-01-02", "tokens": 400}),
        ],
        today,
    );
    let peer = json!({
        "daily": [
            {"date": "2025-12-31", "tokens": 25},
            {"date": "2026-01-02", "tokens": 100},
        ],
        "monthly": [
            {"month": "2025-11", "tokens": 800},
            {"month": "2025-12", "tokens": 500},
            {"month": "2026-01", "tokens": 100},
        ],
    });
    let merged = merge(&[local, peer], today);
    let months: Vec<_> = merged["monthly"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["month"].as_str().unwrap(),
                row["tokens"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(months, [("2025-11", 800), ("2026-01", 800)]);
    assert_eq!(merged["daily"][0]["tokens"], 225);
}

/// The histories of several devices as one.
#[cfg(desktop)]
pub(crate) fn merge(histories: &[Value], today: NaiveDate) -> Value {
    let source = |history| Source {
        history: Some(history),
        zero_usage: false,
        reports_current: true,
        cutoff: None,
    };
    let sources: Vec<_> = histories.iter().map(source).collect();
    let mut merged = aggregate(&sources, today);
    let mut incomplete = BTreeSet::new();
    for history in histories {
        let full: BTreeSet<_> = rows(&history["monthly"])
            .filter_map(|row| row_key(row, "month"))
            .collect();
        incomplete.extend(
            rows(&history["daily"])
                .chain(rows(&history["dailyTotals"]))
                .filter_map(|row| row_key(row, "date").map(|day| &day[..7]))
                .filter(|month| !full.contains(month)),
        );
    }
    if !incomplete.is_empty() {
        if let Some(monthly) = merged["monthly"].as_array_mut() {
            monthly.retain(|row| {
                row_key(row, "month").is_some_and(|month| !incomplete.contains(month))
            });
        }
        // The export has verified period totals separately. The monthly rows cannot give a lifetime sum.
        for name in [
            "totalTokens",
            "totalCost",
            "activeTimeMs",
            "messages",
            "unpricedTokens",
        ] {
            if let Some(summary) = merged["summary"].as_object_mut() {
                summary.remove(name);
            }
        }
    }
    merged
}

/// The daily rows of one device with the months that they cover completely.
#[cfg(desktop)]
pub(crate) fn local(daily: &[Value], today: NaiveDate) -> Value {
    let (months, _) = months(daily.iter());
    // The local collector may have only part of the first or newest month.
    let monthly = months
        .into_iter()
        .filter_map(|(month, (row, observed))| covers_month(&month, observed, today).then_some(row))
        .collect::<Vec<_>>();
    let local = json!({"daily":daily,"monthly":monthly});
    local_preview(&local, today)
}

fn covers_month(month: &str, observed: usize, today: NaiveDate) -> bool {
    let Some(first) = parse_date(&format!("{month}-01")).filter(|date| *date <= today) else {
        return false;
    };
    first
        .checked_add_months(chrono::Months::new(1))
        .and_then(|next| next.pred_opt())
        .is_some_and(|last| {
            let expected = 1 + last.min(today).signed_duration_since(first).num_days();
            i64::try_from(observed) == Ok(expected)
        })
}

#[cfg(desktop)]
pub(crate) fn local_preview(local: &Value, today: NaiveDate) -> Value {
    aggregate(
        &[Source {
            history: Some(local),
            zero_usage: false,
            reports_current: true,
            cutoff: None,
        }],
        today,
    )
}

/// Keeps the rich daily window separate from the lifetime month and date totals.
pub(crate) fn upload_parts(daily: Vec<Value>, today: NaiveDate, complete: bool) -> Option<Value> {
    let (monthly, invalid) = months(daily.iter());
    if invalid {
        return None;
    }
    let monthly: Vec<_> = monthly
        .into_iter()
        .filter_map(|(month, (row, observed))| {
            (complete || covers_month(&month, observed, today)).then_some(Value::Object(row))
        })
        .collect();
    let compact = complete.then(|| daily.iter().filter_map(compact_day).collect::<Vec<_>>());
    let first = activity_start(today);
    let daily: Vec<_> = daily
        .into_iter()
        .filter(|row| {
            row["date"]
                .as_str()
                .and_then(parse_date)
                .is_some_and(|date| (first..=today).contains(&date))
        })
        .collect();
    let mut wire = json!({"daily": daily, "monthly": monthly});
    if let Some(compact) = compact {
        wire["dailyTotals"] = compact.into();
    }
    Some(wire)
}

fn compact_day(row: &Value) -> Option<Value> {
    let mut value = number_fields(row)?;
    value.retain(|name, _| {
        matches!(
            name.as_str(),
            "tokens" | "cost" | "activeTimeMs" | "unpricedTokens"
        )
    });
    value.insert("date".into(), row["date"].clone());
    Some(Value::Object(value))
}

/// Adds the live day to the already prepared history through yesterday.
pub(crate) fn append_today(wire: &mut Value, point: Value, complete: bool) -> Option<()> {
    let month = &row_key(&point, "date")?[..7];
    let months = wire["monthly"].as_array_mut()?;
    if months.last().is_none_or(|row| row["month"] != month) {
        months.push(json!({"month":month}));
    }
    add_fields(months.last_mut()?.as_object_mut()?, point.as_object()?)?;
    if complete {
        wire["dailyTotals"]
            .as_array_mut()?
            .push(compact_day(&point)?);
    } else {
        wire.as_object_mut()?.remove("dailyTotals");
    }
    wire["daily"].as_array_mut()?.push(point);
    Some(())
}

pub(crate) fn summarize_upload(history: &mut Value, today: NaiveDate) {
    let daily = history["daily"].as_array().map_or(&[][..], |rows| rows);
    let monthly = history["monthly"].as_array().map_or(&[][..], |rows| rows);
    let compact = history["dailyTotals"].as_array();
    let active = compact.map_or(daily, |rows| rows.as_slice());
    let mut result = summary(daily, monthly, active, today, compact.is_some());
    if let Some(tokens) = sum_counters(monthly.iter().filter_map(|row| count(&row["tokens"]))) {
        result["totalTokens"] = tokens.into();
    }
    if !monthly.is_empty() {
        result["favoriteModel"] = favorite_model(monthly).into();
    }
    history["summary"] = result;
}

#[cfg(any(desktop, test))]
#[derive(Deserialize)]
pub(crate) struct RangeHistory {
    daily: Vec<RangeDay>,
    #[serde(default, rename = "dailyTotals")]
    daily_totals: Option<Vec<RangeDay>>,
    #[serde(default)]
    coverage: Option<Coverage>,
    #[serde(default)]
    summary: RangeHistorySummary,
}

#[cfg(any(desktop, test))]
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RangeHistorySummary {
    #[serde(default)]
    active_days_complete: bool,
}

#[cfg(any(desktop, test))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RangeDay {
    date: NaiveDate,
    tokens: u64,
    #[serde(default)]
    cost: Option<f64>,
    #[serde(default)]
    unpriced_tokens: u64,
}

#[cfg(any(desktop, test))]
#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RangeTotal {
    pub tokens: u64,
    pub cost: f64,
    pub unpriced_tokens: u64,
    pub reported_days: usize,
    pub complete: bool,
}

#[cfg(any(desktop, test))]
impl RangeHistory {
    pub(crate) fn range(&self, from: NaiveDate, through: NaiveDate) -> Option<RangeTotal> {
        if from > through {
            return None;
        }
        let bounds = from..=through;
        let mut total = RangeTotal {
            tokens: 0,
            cost: 0.0,
            unpriced_tokens: 0,
            reported_days: 0,
            complete: false,
        };
        let detailed: BTreeMap<_, _> = self
            .daily
            .iter()
            .filter(|day| bounds.contains(&day.date))
            .map(|day| (day.date, day))
            .collect();
        let compact = self
            .daily_totals
            .as_deref()
            .filter(|rows| {
                self.summary.active_days_complete
                    && rows.windows(2).all(|pair| pair[0].date < pair[1].date)
            })
            .map(|rows| {
                rows.iter()
                    .filter(|day| bounds.contains(&day.date))
                    .map(|day| (day.date, day))
                    .collect::<BTreeMap<_, _>>()
            })
            .filter(|compact| {
                detailed.iter().all(|(date, row)| {
                    let amount = compact.get(date).map_or(0, |full| full.tokens);
                    amount >= row.tokens
                })
            });
        let compact_complete = compact.is_some()
            && self.coverage.map_or_else(
                || self.daily.last().is_some_and(|day| day.date >= through),
                |coverage| coverage.compact_through.is_some_and(|day| day >= through),
            );
        // When supplied and consistent, compact totals include every device.
        // A detailed row can describe only some of those devices on that date.
        let selected = compact.as_ref().unwrap_or(&detailed);
        for day in selected.values() {
            let detail = detailed
                .get(&day.date)
                .filter(|detail| detail.tokens == day.tokens);
            let cost = day
                .cost
                .or_else(|| detail.and_then(|row| row.cost))
                .unwrap_or(0.0);
            if !cost.is_finite() || cost < 0.0 {
                return None;
            }
            total.tokens = total.tokens.checked_add(day.tokens)?;
            let unpriced = detail.map_or(day.unpriced_tokens, |row| {
                row.unpriced_tokens.max(day.unpriced_tokens)
            });
            total.unpriced_tokens = total
                .unpriced_tokens
                .checked_add(unpriced.min(day.tokens))?;
            total.cost += cost;
            total.reported_days += 1;
        }
        if total.tokens > i64::MAX as u64 || !total.cost.is_finite() {
            return None;
        }
        total.complete = compact_complete
            || (self
                .daily
                .windows(2)
                .all(|pair| pair[0].date < pair[1].date)
                && self.coverage.is_some_and(|coverage| {
                    coverage.missing_devices == 0
                        && coverage.from.is_some_and(|date| date <= from)
                        && coverage.through.is_some_and(|date| date >= through)
                }));
        Some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_says_how_strong_it_is_and_what_is_unknown() {
        let mut history = json!({"daily":[
            {"date":"2026-12-29","tokens":100,"cost":1.0,"outputTokens":30},
            {"date":"2026-12-30","tokens":40,"cost":4.0,"tokenComponentsAvailable":true},
            {"date":"2026-12-31","tokens":0},
        ]});
        complete_days(&mut history);
        let read = |field: &str| -> Vec<_> {
            rows(&history["daily"])
                .map(|row| row[field].as_u64())
                .collect()
        };
        assert_eq!(read("tokenIntensity"), [Some(4), Some(2), Some(0)]);
        assert_eq!(read("costIntensity"), [Some(2), Some(4), Some(0)]);
        assert_eq!(read("intensity"), read("costIntensity"));
        assert_eq!(read("unclassifiedTokens"), [Some(70), None, Some(0)]);
        let mut empty = json!({"daily":[]});
        complete_days(&mut empty);
        assert_eq!(empty, json!({"daily":[]}));
    }

    #[test]
    fn combined_lifetime_summary_counts_a_shared_day_once() {
        let today = parse_date("2027-01-01").unwrap();
        let recent = |tokens, messages, ms| {
            json!({
                "date":"2027-01-01", "tokens":tokens, "activeTimeMs":ms,
                "perClient":{"codex":{"tokens":tokens,"messages":messages}},
                "perModel":{"gpt-5":{"tokens":tokens}},
            })
        };
        let older = json!({
            "date":"2025-12-25","tokens":500,"cost":1.0,"activeTimeMs":1000,
            "perModel":{"claude-sonnet-4":{"tokens":500}},
        });
        let mut a = upload_parts(vec![older, recent(10, 2, 50)], today, true).unwrap();
        let mut b = upload_parts(vec![recent(40, 4, 400)], today, true).unwrap();
        summarize_upload(&mut a, today);
        summarize_upload(&mut b, today);
        let sources = [&a, &b].map(|history| Source {
            history: Some(history),
            zero_usage: false,
            reports_current: true,
            cutoff: None,
        });
        let merged = aggregate(&sources, today);
        assert_eq!(
            merged["summary"],
            json!({
                "activeDaysComplete":true,"activeDays":2,"totalTokens":550,"totalCost":1.0,
                "activeTimeMs":1450,"messages":6,"favoriteModel":"gpt-5","peakDayTokens":500,
                "longestStreak":1,"currentStreak":1,
            })
        );
        let mut legacy = sources;
        legacy[1].reports_current = false;
        let partial = aggregate(&legacy, today);
        assert_eq!(partial["summary"]["activeDaysComplete"], false);
        assert_eq!(partial["summary"]["activeDays"], 1);
        assert_eq!(partial["summary"]["totalCost"], 1.0);
    }

    fn range_value(report: Value, first: &str, through: &str) -> RangeTotal {
        serde_json::from_value::<RangeHistory>(report)
            .unwrap()
            .range(parse_date(first).unwrap(), parse_date(through).unwrap())
            .unwrap()
    }

    #[test]
    fn complete_compact_rows_do_not_lose_devices_with_no_detail_for_the_date() {
        let day = "2026-12-12";
        let partial = json!({
            "daily":[{"date":day,"tokens":10,"cost":0.1}],
            "dailyTotals":[{"date":day,"tokens":30,"cost":0.3}],
            "summary":{"activeDaysComplete":true}
        });
        let total = range_value(partial, day, day);
        assert_eq!(total.tokens, 30);
        assert_eq!(total.cost, 0.3);
        assert!(total.complete);
        let no_calendar = json!({
            "daily":[{"date":day,"tokens":10}], "summary":{"activeDaysComplete":true}
        });
        assert!(!range_value(no_calendar, day, day).complete);
    }

    #[test]
    fn a_device_keeps_its_longest_run_and_its_most_sessions_at_once() {
        let history = |metrics: Value| {
            let update = HistoryUpdate::read(&json!({"historyAvailable": true, "history": {
                "daily": [{"date": "2026-12-12", "tokens": 10}],
                "summary": {"timeMetrics": metrics}}}));
            update.wire().unwrap()["summary"]["timeMetrics"].clone()
        };
        let metrics = json!({"longestContinuousMs": 7_200_000, "maxConcurrentSessions": 3});
        let mut sent = metrics.clone();
        sent["note"] = json!("private");
        sent["sessionCount"] = json!(-4);
        assert_eq!(history(sent), metrics);
        assert_eq!(history(json!("no")), Value::Null);
    }

    #[test]
    fn history_disable_omission_and_compact_recovery_preserve_the_wire_distinction() {
        let tag = "a".repeat(64);
        let day = "2026-12-12";
        let original = HistoryUpdate::read(&json!({
            "historyAvailable":true,
            "history":{
                "daily":[{"date":day,"tokens":10,"title":"private fixture"}],
                "dailyTotals":[{"date":day,"tokens":10}],
                "dailyTotalsRevision":tag,
                "summary":{"activeDaysComplete":true},
            },
        }));
        assert!(original.available());
        assert!(original.wire().unwrap()["daily"][0].get("title").is_none());
        let mut disabled = HistoryUpdate::read(&json!({"historyAvailable":false}));
        assert!(!disabled.retain(Some(&original)));
        assert!(!disabled.available());
        assert_eq!(disabled.wire().unwrap()["daily"][0]["tokens"], 10);
        assert_eq!(
            disabled.wire().unwrap()["summary"]["activeDaysComplete"],
            false
        );

        let mut reenabled = HistoryUpdate::read(&json!({"historyAvailable":true}));
        assert!(!reenabled.retain(Some(&disabled)));
        assert!(reenabled.available());
        assert_eq!(
            reenabled.wire().unwrap()["summary"]["activeDaysComplete"],
            false
        );
        let recovery = HistoryDocument::recovery(original.wire().unwrap()).unwrap();
        assert!(disabled.recovery_size(&recovery).is_none());
        assert!(reenabled.recovery_size(&recovery).is_some());
        assert!(reenabled.restore(recovery));
        assert_eq!(
            reenabled.wire().unwrap()["summary"]["activeDaysComplete"],
            true
        );
        assert!(
            HistoryDocument::recovery(&json!({
                "dailyTotals":[{"date":day,"tokens":10},{"date":day,"tokens":20}],
                "summary":{"activeDaysComplete":true}
            }))
            .is_none()
        );

        let mut omitted = HistoryUpdate::read(&json!({"history":{
            "daily":[{"date":day, "tokens":10}],
            "dailyTotalsRevision":tag, "dailyTotalsOmitted":1,
        }}));
        assert!(omitted.retain(Some(&original)));
        assert_eq!(omitted.wire().unwrap()["dailyTotals"][0]["tokens"], 10);
        assert_eq!(
            omitted.wire().unwrap()["summary"]["activeDaysComplete"],
            true
        );

        let mut clear = HistoryUpdate::read(&json!({"history":null}));
        assert!(!clear.retain(Some(&original)));
        assert!(clear.wire().is_none());
    }

    #[test]
    fn live_coverage_excludes_future_rows_and_keeps_the_subtotal_after_missing_history() {
        let first = "2026-12-12";
        let day = "2026-12-13";
        let local = json!({"daily":[
            {"date":first,"tokens":10,"tokenComponentsAvailable":true},
            {"date":day,"tokens":20,"tokenComponentsAvailable":true},
            {"date":"2099-01-01","tokens":1000},
        ]});
        let peer = json!({"daily":[
            {"date":first,"tokens":4}, {"date":day,"tokens":6}
        ]});
        let sources = [
            Source {
                history: Some(&local),
                zero_usage: false,
                reports_current: true,
                cutoff: None,
            },
            Source {
                history: Some(&peer),
                zero_usage: false,
                reports_current: true,
                cutoff: None,
            },
            Source {
                history: None,
                zero_usage: false,
                reports_current: false,
                cutoff: None,
            },
        ];
        let today = parse_date(day).unwrap();
        let full = aggregate(&sources[..2], today);
        assert_eq!(full["daily"].as_array().unwrap().len(), 2);
        assert_eq!(full["daily"][0]["tokenComponentsAvailable"], false);
        let range = range_value(full, first, day);
        assert_eq!(range.tokens, 40);
        assert!(range.complete);
        let partial = range_value(aggregate(&sources, today), first, day);
        assert_eq!(partial.tokens, 40);
        assert!(!partial.complete);
    }

    #[test]
    fn a_stale_current_day_caps_compact_coverage_and_a_zero_peer_does_not_block_it() {
        let day = "2026-12-13";
        let previous = "2026-12-12";
        let today = parse_date(day).unwrap();
        let active = json!({"daily":[{"date":previous,"tokens":10},{"date":day,"tokens":20}],
            "dailyTotals":[{"date":previous,"tokens":10},{"date":day,"tokens":20}],
            "summary":{"activeDaysComplete":true}});
        let empty = json!({"daily":[], "monthly":[], "summary":{"activeDaysComplete":false}});
        let mut sources = [
            Source {
                history: Some(&active),
                zero_usage: false,
                reports_current: true,
                cutoff: None,
            },
            Source {
                history: Some(&empty),
                zero_usage: true,
                reports_current: true,
                cutoff: None,
            },
        ];
        let verified = aggregate(&sources, today);
        assert_eq!(verified["summary"]["activeDaysComplete"], true);
        assert!(range_value(verified, previous, day).complete);
        sources[0].cutoff = today.pred_opt();
        let partial = aggregate(&sources, today);
        assert_eq!(range_value(partial.clone(), day, day).tokens, 20);
        assert!(!range_value(partial.clone(), previous, day).complete);
        assert!(range_value(partial, previous, previous).complete);
    }
}
