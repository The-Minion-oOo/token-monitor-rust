use super::{Fault, MAX_DAILY_PAGES, MAX_PAGES, Observation, PAGE_BYTES};
use crate::hub::{devices, history, project_pages, titles};
use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) const RANGE_ORDER: [Range; 4] =
    [Range::Yesterday, Range::Week, Range::Last7, Range::Last30];

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Range {
    Yesterday,
    Week,
    #[default]
    Last7,
    Last30,
}

impl Range {
    pub(crate) const ALL: [Self; 4] = RANGE_ORDER;

    pub(super) fn window(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        let (start, end) = match self {
            Self::Yesterday => (1, 1),
            Self::Week => (u64::from(today.weekday().num_days_from_monday()), 0),
            Self::Last7 => (6, 0),
            Self::Last30 => (29, 0),
        };
        Some((
            today.checked_sub_days(Days::new(start))?,
            today.checked_sub_days(Days::new(end))?,
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Key {
    Named(Range),
    Date(NaiveDate),
}

impl Serialize for Key {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Named(range) => range.serialize(serializer),
            Self::Date(day) => day.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let key = match text.as_str() {
            "yesterday" => Self::Named(Range::Yesterday),
            "week" => Self::Named(Range::Week),
            "last7" => Self::Named(Range::Last7),
            "last30" => Self::Named(Range::Last30),
            text => Self::Date(
                history::parse_date(text)
                    .ok_or_else(|| serde::de::Error::custom("invalid fixed range key"))?,
            ),
        };
        Ok(key)
    }
}

pub(super) fn is_daily(index: &Index) -> bool {
    matches!(index.first_key_value(), Some((Key::Date(_), _)))
}

pub(super) fn day_keys(today: NaiveDate) -> impl Iterator<Item = NaiveDate> {
    (0..31)
        .rev()
        .filter_map(move |offset| today.checked_sub_days(Days::new(offset)))
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Sessions,
    Projects,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Row(pub Key, pub Kind, pub String, pub Value);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RangeEntry {
    pub start: String,
    pub end: String,
    pub totals: Value,
    pub sessions: usize,
    pub projects: usize,
    pub first_page: usize,
    pub page_count: usize,
}

pub(super) type Index = BTreeMap<Key, RangeEntry>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Page {
    pub observed_at: String,
    pub revision: String,
    pub page: usize,
    pub rows: Vec<Row>,
    pub session_title_sync_generation: Option<Value>,
    pub ranges: Option<Index>,
    pub total_pages: Option<usize>,
}

pub(crate) fn valid_revision(revision: &str) -> bool {
    (16..=64).contains(&revision.len())
        && revision
            .bytes()
            .all(|ch| matches!(ch, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

impl Page {
    pub fn verify(&self) -> Result<(), Fault> {
        if !valid_revision(&self.revision)
            || self.page >= MAX_DAILY_PAGES
            || self.observed_at.len() > 40
            || (self.page == 0) != (self.ranges.is_some() && self.total_pages.is_some())
            || (self.page != 0 && (self.ranges.is_some() || self.total_pages.is_some()))
        {
            return Err(Fault::Malformed);
        }
        Ok(())
    }
}

pub(super) fn admit_index(
    ranges: Index,
    pages: usize,
    observed: &Observation,
) -> Result<Index, Fault> {
    let limit = if is_daily(&ranges) {
        MAX_DAILY_PAGES
    } else {
        MAX_PAGES
    };
    check_index(ranges, pages, observed.day, observed.projects, limit)
}

pub(super) fn check_index(
    mut ranges: Index,
    pages: usize,
    today: NaiveDate,
    projects: bool,
    max_pages: usize,
) -> Result<Index, Fault> {
    if ranges.is_empty() || pages > max_pages {
        return Err(Fault::Malformed);
    }
    let daily = is_daily(&ranges);
    if daily {
        if ranges.len() != 31 || !ranges.keys().copied().eq(day_keys(today).map(Key::Date)) {
            return Err(Fault::Malformed);
        }
    } else if ranges.keys().any(|key| matches!(key, Key::Date(_))) {
        return Err(Fault::Malformed);
    }
    let mut next = 0_usize;
    for (&key, entry) in &mut ranges {
        let valid_window = match key {
            Key::Named(range) => matches_day(range, entry, today),
            Key::Date(date) => {
                history::parse_date(&entry.start) == Some(date)
                    && history::parse_date(&entry.end) == Some(date)
            }
        };
        if entry.first_page != next
            || (entry.page_count == 0) != (entry.sessions == 0 && entry.projects == 0)
            || (!projects && entry.projects != 0)
            || !valid_window
        {
            return Err(Fault::Malformed);
        }
        next = next
            .checked_add(entry.page_count)
            .filter(|used| *used <= pages)
            .ok_or(Fault::Malformed)?;
        entry.totals = safe_totals(std::mem::take(&mut entry.totals))?;
    }
    if next != pages {
        return Err(Fault::Malformed);
    }
    Ok(ranges)
}

fn matches_day(kind: Range, entry: &RangeEntry, today: NaiveDate) -> bool {
    let (Some(start), Some(end)) = (
        history::parse_date(&entry.start),
        history::parse_date(&entry.end),
    ) else {
        return false;
    };
    let size = (end - start).num_days() + 1;
    match kind {
        Range::Yesterday => size == 1 && today.checked_sub_days(Days::new(1)) == Some(end),
        Range::Week => end == today && (1..=7).contains(&size),
        Range::Last7 => end == today && size == 7,
        Range::Last30 => end == today && size == 30,
    }
}

pub(super) fn admit_rows(
    mut rows: Vec<Row>,
    expected: Option<Key>,
    projects: bool,
    preserve_titles: bool,
) -> Result<(Vec<Row>, usize), Fault> {
    if rows.is_empty() != expected.is_none() {
        return Err(Fault::Malformed);
    }
    let bytes = serde_json::to_vec(&rows)
        .map_err(|_| Fault::Malformed)?
        .len();
    if bytes > PAGE_BYTES {
        return Err(Fault::TooLarge);
    }
    for Row(range, kind, key, value) in &mut rows {
        if Some(*range) != expected || !safe_text(key, 1024) {
            return Err(Fault::Malformed);
        }
        match kind {
            Kind::Sessions => {
                *value = safe_session(key, std::mem::take(value), projects, preserve_titles)?
            }
            Kind::Projects if projects => {
                let row = (key.clone(), std::mem::take(value));
                if !project_pages::safe_project_row(&row) {
                    return Err(Fault::Malformed);
                }
                *value = row.1;
            }
            Kind::Projects => return Err(Fault::Malformed),
        }
    }
    Ok((rows, bytes))
}

fn safe_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn safe_project_text(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.is_empty() || (safe_text(text, 1024) && !text.contains(['/', '\\']))
    })
}

fn numeric_map(value: &Value, cost: bool, nested: bool) -> bool {
    value.as_object().is_some_and(|map| {
        map.iter().all(|(key, value)| {
            safe_text(key, 256)
                && if nested {
                    numeric_map(value, cost, false)
                } else if cost {
                    devices::cost(value).is_some()
                } else {
                    devices::count(value).is_some()
                }
        })
    })
}

fn safe_totals(mut value: Value) -> Result<Value, Fault> {
    let map = value.as_object_mut().ok_or(Fault::Malformed)?;
    if !map
        .get("totalTokens")
        .is_some_and(|value| devices::count(value).is_some())
    {
        return Err(Fault::Malformed);
    }
    map.retain(|name, value| match name.as_str() {
        "totalTokens" | "cacheReadTokens" | "cacheWriteTokens" | "outputTokens"
        | "unclassifiedTokens" | "timedTokens" | "timedOutputTokens" | "timedDurationMs"
        | "unpricedTokens" => devices::count(value).is_some(),
        "costUsd" => devices::cost(value).is_some(),
        "clients"
        | "clientCacheReads"
        | "clientCacheWrites"
        | "clientOutputs"
        | "clientUnclassifiedTokens"
        | "clientUnpricedTokens"
        | "models"
        | "modelCacheReads"
        | "modelCacheWrites"
        | "modelOutputs"
        | "modelUnclassifiedTokens"
        | "modelUnpricedTokens" => numeric_map(value, false, false),
        "clientCosts" | "modelCosts" => numeric_map(value, true, false),
        "clientModels" | "clientModelUnpricedTokens" => numeric_map(value, false, true),
        "clientModelCosts" => numeric_map(value, true, true),
        "capabilities" => value.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, value)| {
                matches!(key.as_str(), "tokenComponents" | "throughput") && value.is_boolean()
            })
        }),
        _ => false,
    });
    Ok(value)
}

/// The sessions a device sends along with its totals, the latest first while there is room, and
/// how many are left out. Their titles only come with the pages, which know whether they may.
pub(in crate::hub) fn inline_sessions(
    source: &Value,
    projects: bool,
    room: &mut usize,
) -> (Map<String, Value>, u64) {
    let rows = source.as_object().into_iter().flatten();
    let rows = rows.filter_map(|(key, row)| {
        let mut safe = safe_session(key, row.clone(), projects, false).ok()?;
        let activity = &row["liveActivity"];
        if let (Some("running" | "waiting" | "idle" | "unknown"), Some(at)) = (
            activity["state"].as_str(),
            devices::time(&activity["observedAt"]),
        ) {
            safe["liveActivity"] = json!({"state": activity["state"], "observedAt": at});
        }
        Some((key.clone(), safe))
    });
    super::latest_within(rows.collect(), room)
}

fn safe_session(
    key: &str,
    row: Value,
    projects: bool,
    preserve_title: bool,
) -> Result<Value, Fault> {
    let Value::Object(source) = row else {
        return Err(Fault::Malformed);
    };
    let client = source
        .get("client")
        .and_then(Value::as_str)
        .filter(|value| safe_text(value, 128))
        .ok_or(Fault::Malformed)?;
    let id = source
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|value| safe_text(value, 896))
        .ok_or(Fault::Malformed)?;
    if key.len() != client.len() + id.len() + 1
        || key
            .strip_prefix(client)
            .and_then(|rest| rest.strip_prefix(':'))
            != Some(id)
        || !source
            .get("totalTokens")
            .is_some_and(|value| devices::count(value).is_some())
    {
        return Err(Fault::Malformed);
    }
    let mut safe = Map::new();
    for (field, value) in source {
        if field == "title" {
            if preserve_title && let Some(title) = titles::canonical_title(&value) {
                safe.insert(field, title.into());
            }
            continue;
        }
        let keep = match field.as_str() {
            "client" | "sessionId" => true,
            "totalTokens" | "messageCount" | "inputTokens" | "outputTokens" | "cacheReadTokens"
            | "cacheWriteTokens" | "reasoningTokens" | "timedOutputTokens" | "timedDurationMs"
            | "contextTokens" | "contextWindow" | "unpricedTokens" => {
                devices::count(&value).is_some()
            }
            "costUsd" => devices::cost(&value).is_some(),
            "startedAt" | "lastUsedAt" => value
                .as_str()
                .is_some_and(|text| text.is_empty() || devices::time(&value).is_some()),
            "latestModel" | "sessionKind" | "reasoningEffort" | "usageSource" | "usageCoverage"
            | "parentClient" | "parentSessionId" | "nativeSessionId" | "t3ThreadId"
            | "t3ParentThreadId" => value
                .as_str()
                .is_some_and(|text| text.is_empty() || safe_text(text, 1024)),
            "projectId" | "projectLabel" => projects && safe_project_text(&value),
            "models" | "providers" => numeric_map(&value, false, false),
            "modelCosts" => numeric_map(&value, true, false),
            "turnEnded" | "waitingForInput" | "archived" | "t3ParentLink" => value.is_boolean(),
            "promptCache" => {
                value.is_null()
                    || value.as_object().is_some_and(|cache| cache.len() == 2)
                        && devices::time(&value["observedAt"]).is_some()
                        && matches!(value["ttlSeconds"].as_u64(), Some(300 | 1800 | 3600))
            }
            _ => false,
        };
        if keep {
            safe.insert(field, value);
        }
    }
    Ok(safe.into())
}
