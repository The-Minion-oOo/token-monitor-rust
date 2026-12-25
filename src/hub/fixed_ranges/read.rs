use super::{MAX_DAILY_PAGES, Observation, PAGE_BYTES, Snapshot, daily, schema};
use crate::hub::projects::ProjectReport;
use crate::hub::{devices, titles};
use chrono::{DateTime, NaiveDate, Utc};
use schema::Key;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::sync::Arc;

pub(crate) use schema::Range as NamedRange;
pub(crate) use schema::valid_revision;

// A Node Hub can derive a named view by projecting a 64-page daily upload
// into all four overlapping ranges. Only the selected range is fetched.
pub(crate) const MAX_RANGE_PAGES: usize = 64;
const MAX_INDEX_PAGES: usize = MAX_RANGE_PAGES * schema::RANGE_ORDER.len();
pub(crate) const READ_PAGE_BYTES: usize = PAGE_BYTES + 32;
pub(crate) const READ_MANIFEST_BYTES: usize = super::REQUEST_BYTES + 256;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    revision: String,
    observed_at: DateTime<Utc>,
    ranges: schema::Index,
    #[serde(default)]
    title_generation: Value,
}

#[derive(PartialEq)]
pub(crate) struct RangePages {
    revision: String,
    observed_at: DateTime<Utc>,
    entry: schema::RangeEntry,
    title_generation: Option<u64>,
}

impl Manifest {
    pub(crate) fn read(
        self,
        revision: &str,
        observed_at: DateTime<Utc>,
        today: NaiveDate,
        projects: bool,
        range: NamedRange,
    ) -> Option<RangePages> {
        if self.revision != revision
            || self.observed_at != observed_at
            || schema::is_daily(&self.ranges)
        {
            return None;
        }
        let page_count = self
            .ranges
            .values()
            .try_fold(0_usize, |count, entry| count.checked_add(entry.page_count))?;
        let mut ranges =
            schema::check_index(self.ranges, page_count, today, projects, MAX_INDEX_PAGES).ok()?;
        let entry = ranges.remove(&schema::Key::Named(range))?;
        if entry.page_count > MAX_RANGE_PAGES {
            return None;
        }
        Some(RangePages {
            revision: self.revision,
            observed_at,
            entry,
            title_generation: titles::claimed_generation(&self.title_generation)
                .filter(|&generation| generation != 0),
        })
    }
}

/// Some days of a device, put together by session and by project.
pub(crate) struct Window {
    snapshot: Snapshot,
    keys: RangeInclusive<Key>,
}

impl Manifest {
    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }

    /// The pages from `first` to `last`. A device can send named ranges instead of days, which
    /// only fit while they end on the `last` day.
    pub(crate) fn window(
        self,
        producer_day: NaiveDate,
        projects: bool,
        (first, last): (NaiveDate, NaiveDate),
        named: Option<NamedRange>,
    ) -> Option<Window> {
        if first > last || !valid_revision(&self.revision) {
            return None;
        }
        let days = schema::is_daily(&self.ranges);
        let page_count = self
            .ranges
            .values()
            .try_fold(0_usize, |count, entry| count.checked_add(entry.page_count))?;
        let limit = if days {
            MAX_DAILY_PAGES
        } else {
            MAX_INDEX_PAGES
        };
        let index =
            schema::check_index(self.ranges, page_count, producer_day, projects, limit).ok()?;
        let keys = if days {
            Key::Date(first)..=Key::Date(last)
        } else {
            let key = Key::Named(named?);
            let entry = index.get(&key)?;
            if entry.end != last.to_string() || entry.page_count > MAX_RANGE_PAGES {
                return None;
            }
            key..=key
        };
        Some(Window {
            snapshot: Snapshot {
                observed: Observation {
                    stamp: String::new(),
                    instant: self.observed_at,
                    day: producer_day,
                    projects,
                },
                revision: self.revision,
                index: Arc::new(index),
                pages: vec![Arc::default(); page_count],
                total_pages: page_count,
                title_generation: None,
                bytes: 0,
                legacy: None,
            },
            keys,
        })
    }
}

impl Window {
    /// The pages to read.
    pub(crate) fn pages(&self) -> Vec<usize> {
        let entries = self.snapshot.index.range(self.keys.clone());
        entries
            .flat_map(|(_, entry)| entry.first_page..entry.first_page + entry.page_count)
            .collect()
    }

    /// Adds a page without the titles in it.
    pub(crate) fn include(&mut self, number: usize, page: Page) -> Option<()> {
        let key = self.snapshot.range_for_page(number);
        let projects = self.snapshot.observed.projects;
        let (rows, _) = schema::admit_rows(page.rows, key, projects, false).ok()?;
        *self.snapshot.pages.get_mut(number)? = rows.into();
        Some(())
    }

    /// The sessions, the projects and the tokens of the days.
    pub(crate) fn finish(self) -> Option<(BTreeMap<String, Value>, ProjectReport, u64)> {
        for (_, entry) in self.snapshot.index.range(self.keys.clone()) {
            self.snapshot.check_entry(entry).ok()?;
        }
        let (totals, sessions, projects) = daily::merge_range(&self.snapshot, self.keys).ok()?;
        let tokens = totals.get("totalTokens").map_or(Some(0), devices::count)?;
        Some((sessions, projects, tokens))
    }
}

#[derive(Deserialize)]
pub(crate) struct Page {
    rows: Vec<schema::Row>,
}

#[derive(Default)]
pub(crate) struct SessionPages {
    sessions: BTreeMap<String, SessionRow>,
    projects: BTreeSet<String>,
}

pub(crate) struct SessionRow {
    pub tool: String,
    pub model: Option<String>,
    pub title: Option<String>,
    pub last_used: Option<DateTime<Utc>>,
    pub tokens: u64,
}

pub(crate) struct SessionReport {
    pub start: String,
    pub end: String,
    pub total: u64,
    pub rows: Vec<SessionRow>,
    pub title_generation: Option<u64>,
}

impl RangePages {
    pub(crate) fn pages(&self) -> std::ops::Range<usize> {
        self.entry.first_page..self.entry.first_page + self.entry.page_count
    }

    pub(crate) fn keep_titles(&self, requested: Option<u64>) -> bool {
        requested.is_some() && self.title_generation == requested
    }

    pub(crate) fn finish(self, rows: SessionPages) -> Option<SessionReport> {
        if rows.sessions.len() != self.entry.sessions || rows.projects.len() != self.entry.projects
        {
            return None;
        }
        let mut rows: Vec<_> = rows.sessions.into_values().collect();
        rows.sort_by_key(|row| std::cmp::Reverse(row.last_used));
        Some(SessionReport {
            start: self.entry.start,
            end: self.entry.end,
            total: devices::count(&self.entry.totals["totalTokens"])?,
            rows,
            title_generation: self.title_generation,
        })
    }
}

impl SessionPages {
    pub(crate) fn include(
        &mut self,
        page: Page,
        range: NamedRange,
        projects: bool,
        keep_titles: bool,
    ) -> Option<()> {
        let (rows, _) = schema::admit_rows(
            page.rows,
            Some(schema::Key::Named(range)),
            projects,
            keep_titles,
        )
        .ok()?;
        for schema::Row(_, kind, key, value) in rows {
            match kind {
                schema::Kind::Sessions => {
                    if self
                        .sessions
                        .insert(key, SessionRow::from_value(&value)?)
                        .is_some()
                    {
                        return None;
                    }
                }
                schema::Kind::Projects => {
                    if !self.projects.insert(key) {
                        return None;
                    }
                }
            }
        }
        Some(())
    }
}

impl SessionRow {
    fn from_value(item: &Value) -> Option<Self> {
        Some(Self {
            tool: item["client"].as_str()?.to_owned(),
            model: item["latestModel"]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            title: item["title"].as_str().map(str::to_owned),
            last_used: devices::time(&item["lastUsedAt"]),
            tokens: devices::count(&item["totalTokens"])?,
        })
    }
}
