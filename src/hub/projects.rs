use super::devices::{cost, count};
#[cfg(desktop)]
use super::devices::{expired, time};
use super::project_pages::valid_revision;
#[cfg(desktop)]
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;

const PERIODS: [&str; 3] = ["today", "month", "allTime"];

#[derive(Clone, Default)]
pub(super) struct ProjectInfo {
    enabled: Option<bool>,
    omitted: bool,
    incomplete: bool,
    revision: Option<String>,
    omitted_periods: [u64; 3],
}

impl ProjectInfo {
    pub(super) fn read(raw: &Value) -> Self {
        Self {
            enabled: raw["projectsEnabled"].as_bool(),
            omitted: raw["allTimeProjectsOmitted"] == true,
            incomplete: raw["allTimeProjectsIncomplete"] == true,
            revision: raw["allTimeProjectsRevision"]
                .as_str()
                .filter(|revision| valid_revision(revision))
                .map(str::to_owned),
            omitted_periods: PERIODS
                .map(|key| count(&raw["periodProjectsOmitted"][key]).unwrap_or(0)),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.enabled != Some(false)
    }

    pub(super) fn preserve_disabled(&mut self, previous: &Self) {
        if self.enabled.is_none() && !previous.enabled() {
            self.enabled = Some(false);
        }
    }

    pub(super) fn withhold(&mut self, idx: usize) {
        self.omitted_periods[idx] = self.omitted_periods[idx]
            .saturating_add(1)
            .min(i64::MAX as u64);
        if idx == 2 {
            self.incomplete = true;
        }
    }

    pub(super) fn check_overlap(&mut self, periods: &[Option<Map<String, Value>>; 3]) {
        if self.omitted
            && periods[2]
                .as_ref()
                .and_then(|fields| fields.get("projects"))
                .and_then(Value::as_object)
                .is_some_and(|rows| !rows.is_empty())
        {
            self.incomplete = true;
        }
    }

    pub(super) fn claim(&self) -> Option<&str> {
        if self.enabled() && self.omitted {
            self.revision.as_deref()
        } else {
            None
        }
    }

    pub(super) fn write(&self, wire: &mut Value) {
        if let Some(enabled) = self.enabled {
            wire["projectsEnabled"] = enabled.into();
        }
        if self.enabled() && self.omitted {
            wire["allTimeProjectsOmitted"] = true.into();
            if let Some(revision) = &self.revision {
                wire["allTimeProjectsRevision"] = revision.as_str().into();
            }
        }
        if self.enabled() && self.incomplete {
            wire["allTimeProjectsIncomplete"] = true.into();
        }
        if self.enabled() {
            for (&key, count) in PERIODS.iter().zip(self.omitted_periods) {
                if count > 0 {
                    wire["periodProjectsOmitted"][key] = count.into();
                }
            }
        }
    }

    pub(super) fn omissions(&self, idx: usize, tokens: u64) -> u64 {
        self.omitted_periods[idx].max(u64::from(!self.enabled() && tokens > 0))
    }

    pub(super) fn incomplete_all_time(&self, tokens: u64) -> bool {
        self.omissions(2, tokens) > 0 || (self.enabled() && (self.incomplete || self.omitted))
    }
}

#[derive(Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Project {
    pub label: String,
    pub tokens: u64,
    pub cost_usd: f64,
    pub unpriced_tokens: u64,
    pub clients: BTreeMap<String, u64>,
    pub models: BTreeMap<String, u64>,
}

/// A model as other devices see it. A name that looks like a path stays here.
#[cfg(desktop)]
pub(crate) fn shared_model(model: &str) -> String {
    crate::scanner_report::canonical_model_label(model).into_owned()
}

pub(crate) fn normalized_label(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty()
        || value.len() > 1024
        || value.contains(['/', '\\'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Some(value.nfc().collect())
}

fn checked_sum(left: u64, right: u64) -> Option<u64> {
    left.checked_add(right)
        .filter(|sum| *sum <= i64::MAX as u64)
}

fn numbers(raw: &Value, cap: Option<u64>) -> BTreeMap<String, u64> {
    let mut remaining = cap.unwrap_or(u64::MAX);
    let mut output = BTreeMap::new();
    let mut keys: Vec<_> = raw
        .as_object()
        .into_iter()
        .flat_map(|object| object.iter())
        .collect();
    keys.sort_by_cached_key(|entry| entry.0.to_lowercase());
    for (key, value) in keys {
        let key = key.trim().to_lowercase();
        if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
            continue;
        }
        let take = count(value).unwrap_or(0).min(remaining);
        if take == 0 {
            continue;
        }
        let previous = output.get(&key).copied().unwrap_or(0);
        if let Some(sum) = checked_sum(previous, take) {
            output.insert(key, sum);
            remaining -= take;
        }
    }
    output
}

impl Project {
    fn read(key: &str, value: &Value) -> Option<Self> {
        value.as_object()?;
        let label = normalized_label(
            value["label"]
                .as_str()
                .filter(|label| !label.trim().is_empty())
                .unwrap_or(key),
        )?;
        let tokens = count(&value["tokens"]).or_else(|| count(&value["totalTokens"]))?;
        Some(Self {
            label,
            tokens,
            cost_usd: cost(&value["costUsd"])
                .or_else(|| cost(&value["cost"]))
                .unwrap_or(0.0),
            unpriced_tokens: count(&value["unpricedTokens"]).unwrap_or(0).min(tokens),
            clients: numbers(&value["clients"], None),
            models: numbers(&value["models"], Some(tokens)),
        })
    }

    fn from_session(key: &str, value: &Value) -> Option<Self> {
        let client = value["client"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let id = value["sessionId"]
            .as_str()
            .or_else(|| value["session_id"].as_str())
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        let key = key.trim().to_lowercase();
        if matches!(client.as_str(), "reasonix" | "reasonix-stats")
            || id.starts_with("reasonix:")
            || id.starts_with("reasonix-stats:")
            || key.starts_with("reasonix:")
            || key.contains("reasonix-stats:")
        {
            return None;
        }
        let label = normalized_label(
            value["projectLabel"]
                .as_str()
                .or_else(|| value["project_label"].as_str())?,
        )?;
        let tokens = count(&value["totalTokens"])?;
        let clients = value["client"]
            .as_str()
            .and_then(normalized_client)
            .map(|client| BTreeMap::from([(client, tokens)]))
            .unwrap_or_default();
        Some(Self {
            label,
            tokens,
            cost_usd: cost(&value["costUsd"]).unwrap_or(0.0),
            unpriced_tokens: count(&value["unpricedTokens"]).unwrap_or(0).min(tokens),
            clients,
            models: numbers(&value["models"], Some(tokens)),
        })
    }

    pub(crate) fn key(&self) -> String {
        shared_key(&self.label)
    }

    #[cfg(desktop)]
    pub(crate) fn of(label: &str) -> Option<Self> {
        Some(Self {
            label: normalized_label(label)?,
            ..Self::default()
        })
    }

    fn merge(&mut self, other: Self) -> Option<()> {
        let cost = self.cost_usd + other.cost_usd;
        if !cost.is_finite() {
            return None;
        }
        if other.label.encode_utf16().lt(self.label.encode_utf16()) {
            self.label = other.label;
        }
        self.tokens = checked_sum(self.tokens, other.tokens)?;
        self.cost_usd = cost;
        self.unpriced_tokens = checked_sum(self.unpriced_tokens, other.unpriced_tokens)?;
        for (target, source) in [
            (&mut self.clients, other.clients),
            (&mut self.models, other.models),
        ] {
            for (key, tokens) in source {
                let current = target.entry(key).or_default();
                *current = checked_sum(*current, tokens)?;
            }
        }
        Some(())
    }
}

/// What the spellings of one project name have in common.
pub(crate) fn shared_key(label: &str) -> String {
    label.to_lowercase().nfc().collect()
}

pub(super) fn normalized_client(raw: &str) -> Option<String> {
    let raw = raw.trim().to_lowercase();
    for id in [
        "claude",
        "codex",
        "gemini",
        "cursor",
        "antigravity",
        "hermes",
        "copilot",
        "reasonix",
    ] {
        if raw.contains(id) {
            return Some(id.to_owned());
        }
    }
    let name: String = raw
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_matches('-');
    (!name.is_empty() && name.len() <= 128).then(|| name.to_owned())
}

#[derive(Default, PartialEq, Serialize, Clone)]
pub(crate) struct ProjectReport {
    pub rows: BTreeMap<String, Project>,
    pub incomplete: bool,
}

impl ProjectReport {
    /// The projects of this computer by name, without their folders.
    #[cfg(desktop)]
    pub(crate) fn of_computer(report: &crate::projects::ProjectReport) -> Self {
        let mut projects = Self::default();
        for source in report.rows.iter().filter(|row| row.key.is_some()) {
            let Some(mut row) = Project::of(&source.name) else {
                continue;
            };
            row.tokens = source.tokens.total();
            row.cost_usd = source.cost.usd;
            row.unpriced_tokens = source.cost.unpriced.min(row.tokens);
            for (tool, tokens) in &source.tools {
                row.clients.insert(tool.id().to_owned(), tokens.total());
            }
            for (model, tokens) in source.models.values().flatten() {
                *row.models.entry(shared_model(model)).or_default() += tokens.total();
            }
            projects.add(row);
        }
        projects
    }

    pub(crate) fn add(&mut self, row: Project) {
        let key = row.key();
        match self.rows.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(row);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if entry.get_mut().merge(row).is_none() {
                    entry.remove();
                    self.incomplete = true;
                }
            }
        }
    }

    pub(crate) fn add_rows<'a>(&mut self, rows: impl IntoIterator<Item = (&'a str, &'a Value)>) {
        for (key, value) in rows {
            if let Some(row) = Project::read(key, value) {
                self.add(row);
            } else {
                self.incomplete = true;
            }
        }
    }

    pub(crate) fn add_period(&mut self, period: &Value) {
        if let Some(projects) = period.get("projects") {
            if let Some(rows) = projects.as_object() {
                self.add_rows(rows.iter().map(|(key, row)| (key.as_str(), row)));
            } else if !projects.is_null() {
                self.incomplete = true;
            }
        } else if let Some(sessions) = period["sessions"].as_object() {
            for row in sessions
                .iter()
                .filter_map(|(key, value)| Project::from_session(key, value))
            {
                self.add(row);
            }
        }
    }

    pub(crate) fn value(&self) -> Value {
        json!(self.rows)
    }
}

pub(super) fn add_to_period(fields: &mut Map<String, Value>, source: &Value) -> bool {
    let mut projects = ProjectReport::default();
    projects.add_period(source);
    if source["projects"].is_object() || source["sessions"].is_object() {
        fields.insert("projects".into(), projects.value());
    }
    projects.incomplete
}

#[cfg(desktop)]
pub(crate) fn active_period<'a>(
    device: &'a Value,
    key: &str,
    now: DateTime<Utc>,
) -> Option<&'a Value> {
    let idx = PERIODS.iter().position(|&period| period == key)?;
    let end = time(&device["periodWindows"][key]["endsAt"]);
    let observed = time(&device["updatedAt"]).or_else(|| time(&device["receivedAt"]));
    if expired(idx, end, observed, now) {
        return None;
    }
    device["periods"].get(key).or_else(|| device.get(key))
}
