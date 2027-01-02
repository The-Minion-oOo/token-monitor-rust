use super::{ServerState, authorized, devices::Device, reply, titles, unauthorized};
use crate::scanner_report::Tool;
use axum::body::to_bytes;
use axum::extract::{Query, Request, State};
use axum::response::Response;
use chrono::{DateTime, NaiveDate, Utc};
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(super) mod daily;
pub(super) mod kept;
#[cfg(desktop)]
pub(crate) mod outbound;
mod persistence;
#[cfg(desktop)]
pub(crate) mod read;
pub(super) mod schema;
use schema::{Index, Key, Kind, Page, RangeEntry, Row};

const MAX_PAGES: usize = 32;
const MAX_DAILY_PAGES: usize = 64;
const MAX_STAGED: usize = 4;
const MAX_RETIRED: usize = 32;
const PAGE_BYTES: usize = 512 * 1024;
const STORE_BYTES: usize = 32 * 1024 * 1024;
const PUBLISHED_BYTES: usize = 2 * STORE_BYTES;
const REQUEST_BYTES: usize = 2 * 1024 * 1024;
const LEASE: Duration = Duration::from_secs(300);
/// The sessions of today and this month that one device sends beside its totals, and also those
/// that all devices show together. A phone reads 2 MiB at most, with each session in it twice.
/// The pages have all.
pub(crate) const INLINE_BYTES: usize = 384 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Observation {
    pub stamp: String,
    pub instant: DateTime<Utc>,
    pub day: NaiveDate,
    pub projects: bool,
}

/// The rows that fit in `room`, the latest first, and how many don't.
pub(crate) fn latest_within(
    mut rows: Vec<(String, Value)>,
    room: &mut usize,
) -> (serde_json::Map<String, Value>, u64) {
    rows.sort_by_cached_key(|(key, row)| {
        let used = super::devices::time(&row["lastUsedAt"]);
        (
            std::cmp::Reverse((used, row["totalTokens"].as_u64())),
            key.clone(),
        )
    });
    let total = rows.len();
    let fitting = rows.into_iter().map_while(|(key, row)| {
        *room = room.checked_sub(key.len() + row.to_string().len() + 4)?;
        Some((key, row))
    });
    let kept: serde_json::Map<_, _> = fitting.collect();
    let omitted = total - kept.len();
    (kept, omitted as u64)
}

pub(crate) fn session_identity(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

/// What other devices know a session by. It says nothing about the session itself.
pub(crate) fn shared_session_id(device: &str, tool: Tool, identity: &[u8; 32]) -> String {
    let mut digest = Sha256::new();
    digest.update(b"token-monitor-rust/shared-session\0");
    digest.update(device.as_bytes());
    digest.update(b"\0");
    digest.update(tool.id().as_bytes());
    digest.update(b"\0");
    digest.update(identity);
    format!("{:x}", digest.finalize())
}

/// Says how many sessions of a period are only in the pages.
pub(crate) fn say_omitted(device: &mut Value, period: &str, count: u64) {
    if count > 0 {
        device["sessionDetailsOmitted"][period] = count.into();
    } else if let Some(fields) = device.as_object_mut()
        && let Some(omitted) = fields.get_mut("sessionDetailsOmitted")
        && let Some(periods) = omitted.as_object_mut()
    {
        periods.remove(period);
        if periods.is_empty() {
            fields.remove("sessionDetailsOmitted");
        }
    }
}

#[derive(Clone)]
struct Snapshot {
    observed: Observation,
    revision: String,
    index: Arc<Index>,
    pages: Vec<Arc<[Row]>>,
    total_pages: usize,
    title_generation: Option<u64>,
    bytes: usize,
    legacy: Option<View>,
}

#[derive(Clone)]
struct View {
    /// The titles of the sessions of this month.
    titles: Arc<BTreeMap<String, Value>>,
    index: Arc<Index>,
    pages: Vec<Arc<[Row]>>,
    bytes: usize,
    omitted_sessions: [usize; 2],
}

enum Admission {
    Ready(bool),
    Named(Snapshot),
    Daily(Snapshot),
}

#[derive(Clone)]
struct Staged {
    snapshot: Snapshot,
    expires: Instant,
}

type Retired = BTreeMap<String, (DateTime<Utc>, Vec<String>)>;

#[derive(Clone, Default)]
pub(super) struct Store {
    stages: BTreeMap<String, Staged>,
    current: BTreeMap<String, Snapshot>,
    retired: Retired,
    retained: BTreeMap<String, Arc<Value>>,
    /// The titles of pages that were replaced, until the next ones are here.
    titles: BTreeMap<String, Arc<BTreeMap<String, Value>>>,
    storage: Option<Arc<persistence::Storage>>,
    dirty: bool,
    unreadable: bool,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Fault {
    Malformed,
    Conflict,
    Missing,
    TooLarge,
    Busy,
    Unavailable,
}

impl Fault {
    fn response(self) -> Response {
        let (status, code) = match self {
            Self::Malformed => (StatusCode::BAD_REQUEST, "bad_fixed_range_page"),
            Self::Conflict => (StatusCode::CONFLICT, "fixed_range_revision_mismatch"),
            Self::Missing => (StatusCode::NOT_FOUND, "not_found"),
            Self::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
            Self::Busy => (StatusCode::TOO_MANY_REQUESTS, "fixed_range_busy"),
            Self::Unavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "fixed_range_storage_unavailable",
            ),
        };
        reply(status, json!({"error":code}))
    }
}

impl Store {
    pub(super) fn forget(&mut self, id: &str) {
        self.stages.remove(id);
        self.current.remove(id);
        self.retired.remove(id);
        self.retained.remove(id);
        self.titles.remove(id);
    }

    fn changes_observation(&self, id: &str, observation: Option<&Observation>) -> bool {
        self.current
            .get(id)
            .is_some_and(|published| Some(&published.observed) != observation)
    }

    fn retain_observation(
        &mut self,
        id: &str,
        observation: Option<&Observation>,
        shares_titles: bool,
    ) {
        if !shares_titles {
            self.titles.remove(id);
        }
        if self
            .stages
            .get(id)
            .is_some_and(|stage| Some(&stage.snapshot.observed) != observation)
        {
            self.stages.remove(id);
        }
        if self.changes_observation(id, observation)
            && let Some(snapshot) = self.current.remove(id)
        {
            self.retained.remove(id);
            if shares_titles
                && snapshot.title_generation.is_some()
                && let Some(view) = &snapshot.legacy
            {
                self.titles.insert(id.to_owned(), Arc::clone(&view.titles));
            }
            self.retire(id, snapshot);
        }
        if let Some(observation) = observation
            && self
                .retired
                .get(id)
                .is_some_and(|(latest, _)| observation.instant > *latest)
        {
            self.retired.remove(id);
        }
    }

    pub(super) fn revoke_titles(&mut self, id: &str) -> bool {
        let kept = self.titles.remove(id).is_some();
        let revoked_stage = if let Some(stage) = self.stages.remove(id)
            && stage.snapshot.title_generation.is_some()
        {
            self.retire(id, stage.snapshot);
            true
        } else {
            kept
        };
        if self
            .current
            .get(id)
            .is_some_and(|value| value.title_generation.is_some())
            && let Some(mut snapshot) = self.current.remove(id)
        {
            if snapshot.legacy.is_some() {
                daily::strip_titles(&mut snapshot.pages);
                snapshot.title_generation = None;
                if let Ok(view) = daily::prepare(&snapshot) {
                    snapshot.legacy = Some(view);
                    let old =
                        std::mem::replace(&mut snapshot.revision, uuid::Uuid::new_v4().to_string());
                    self.retire_revision(id, snapshot.observed.instant, old);
                    self.current.insert(id.to_owned(), snapshot);
                    return true;
                }
            }
            self.retained.remove(id);
            self.retire(id, snapshot);
            return true;
        }
        revoked_stage
    }

    fn retire(&mut self, id: &str, snapshot: Snapshot) {
        self.retire_revision(id, snapshot.observed.instant, snapshot.revision);
    }

    fn retire_revision(&mut self, id: &str, instant: DateTime<Utc>, revision: String) {
        if !self.retired.contains_key(id)
            && self.retired.len() >= 2 * super::uploads::MAX_DEVICES
            && let Some((oldest, _)) = self
                .retired
                .iter()
                .filter(|(id, _)| !self.current.contains_key(*id))
                .min_by_key(|(_, (date, _))| date)
        {
            let oldest = oldest.clone();
            self.retired.remove(&oldest);
        }
        let entry = self
            .retired
            .entry(id.to_owned())
            .or_insert_with(|| (instant, Vec::new()));
        if instant > entry.0 {
            *entry = (instant, Vec::new());
        }
        if instant == entry.0 && entry.1.len() < MAX_RETIRED && !entry.1.contains(&revision) {
            entry.1.push(revision);
        }
    }

    pub(super) fn revision(&self, id: &str) -> Option<&str> {
        Some(self.current.get(id)?.revision.as_str())
    }

    pub(super) fn has_published_day(&self, id: &str, stamp: &str, day: NaiveDate) -> bool {
        self.current.get(id).is_some_and(|snapshot| {
            snapshot.observed.stamp == stamp && snapshot.index.contains_key(&Key::Date(day))
        })
    }

    pub(super) fn revisions(&self) -> Value {
        self.current
            .iter()
            .map(|(id, snapshot)| (id.clone(), snapshot.revision.clone().into()))
            .collect::<serde_json::Map<String, Value>>()
            .into()
    }

    /// Adds the titles of the sessions, and says how many sessions are only in the pages.
    pub(super) fn decorate_devices(&self, devices: &mut Value) {
        for device in devices.as_array_mut().into_iter().flatten() {
            let Some(id) = device["deviceId"].as_str() else {
                continue;
            };
            let view = self.current.get(id).and_then(|pages| pages.legacy.as_ref());
            let kept = self
                .titles
                .get(id)
                .filter(|_| !self.current.contains_key(id));
            let titles = view.map(|view| &view.titles).or(kept);
            for (index, period) in ["today", "month"].into_iter().enumerate() {
                let fields = device["periods"].get_mut(period);
                let Some(fields) = fields.and_then(Value::as_object_mut) else {
                    continue;
                };
                let rows = fields.get_mut("sessions").and_then(Value::as_object_mut);
                let inline = rows.as_ref().map_or(0, |rows| rows.len());
                for (key, row) in rows.into_iter().flatten() {
                    if let Some(title) = titles.and_then(|titles| titles.get(key)) {
                        row["title"] = title.clone();
                    }
                }
                if let Some(view) = view {
                    let count = view.omitted_sessions[index].saturating_sub(inline);
                    say_omitted(device, period, count as u64);
                }
            }
        }
    }

    fn stage(
        &mut self,
        id: &str,
        observation: &Observation,
        page: Page,
        titled: Option<u64>,
        now: Instant,
    ) -> Result<Admission, Fault> {
        if self.unreadable {
            return Err(Fault::Unavailable);
        }
        page.verify()?;
        if observation.stamp != page.observed_at {
            return Err(Fault::Conflict);
        }
        if let Some(published) = self
            .current
            .get(id)
            .filter(|stored| stored.revision == page.revision)
        {
            published.check_retry(observation, page, titled)?;
            return Ok(Admission::Ready(true));
        }
        if self.retired.get(id).is_some_and(|(latest, revisions)| {
            *latest > observation.instant
                || (*latest == observation.instant
                    && (revisions.len() >= MAX_RETIRED || revisions.contains(&page.revision)))
        }) {
            return Err(Fault::Conflict);
        }

        self.stages.retain(|_, stage| stage.expires > now);
        let existing = self.stages.get(id);
        let (mut candidate, starting) = match (page.page, existing) {
            (_, Some(stage)) if stage.snapshot.revision == page.revision => {
                (stage.snapshot.clone(), false)
            }
            (0, _) => {
                if existing.is_none() && self.stages.len() >= MAX_STAGED {
                    return Err(Fault::Busy);
                }
                let total = page.total_pages.ok_or(Fault::Malformed)?;
                let ranges = schema::admit_index(
                    page.ranges.as_ref().ok_or(Fault::Malformed)?.clone(),
                    total,
                    observation,
                )?;
                let bytes = serde_json::to_vec(&ranges)
                    .map_err(|_| Fault::Malformed)?
                    .len();
                (
                    Snapshot {
                        observed: observation.clone(),
                        revision: page.revision.clone(),
                        index: Arc::new(ranges),
                        pages: Vec::new(),
                        total_pages: total,
                        title_generation: titled,
                        bytes,
                        legacy: None,
                    },
                    true,
                )
            }
            _ => return Err(Fault::Conflict),
        };
        if page.page < candidate.pages.len() {
            candidate.check_retry(observation, page, titled)?;
            return Ok(Admission::Ready(false));
        }
        if !starting {
            candidate.check_metadata(observation, &page, titled)?;
        }
        if page.page > candidate.pages.len() {
            return Err(Fault::Conflict);
        }
        let range = candidate.range_for_page(page.page);
        let (rows, bytes) =
            schema::admit_rows(page.rows, range, observation.projects, titled.is_some())?;
        if candidate.total_pages != 0 {
            candidate.pages.push(rows.into());
        }
        candidate.bytes += bytes;
        if candidate.bytes > STORE_BYTES {
            return Err(Fault::TooLarge);
        }
        let complete = candidate.pages.len() == candidate.total_pages;
        let daily = schema::is_daily(&candidate.index);
        if complete && !daily {
            candidate.check_details()?;
            return Ok(Admission::Named(candidate));
        }
        let used = self.staged_bytes() - existing.map_or(0, |stage| stage.snapshot.bytes);
        if used + candidate.bytes > STORE_BYTES {
            return Err(Fault::Busy);
        }
        let pending = complete.then(|| candidate.clone());
        self.stages.insert(
            id.to_owned(),
            Staged {
                snapshot: candidate,
                expires: now + LEASE,
            },
        );
        Ok(pending.map_or(Admission::Ready(false), Admission::Daily))
    }

    fn publish(
        &mut self,
        id: &str,
        snapshot: Snapshot,
        device: Option<&Device>,
    ) -> Result<(), Fault> {
        let size = snapshot.storage_bytes();
        if size > STORE_BYTES {
            return Err(Fault::TooLarge);
        }
        let other =
            self.published_bytes() - self.current.get(id).map_or(0, Snapshot::storage_bytes);
        if other + size > PUBLISHED_BYTES {
            return Err(Fault::Busy);
        }
        let record = self
            .storage
            .is_some()
            .then(|| {
                device
                    .map(Device::retained_record)
                    .map(Arc::new)
                    .ok_or(Fault::Unavailable)
            })
            .transpose()?;
        self.edit(|next| {
            if let Some(record) = record {
                next.retained.insert(id.to_owned(), record);
            }
            next.stages.remove(id);
            next.titles.remove(id);
            if let Some(previous) = next.current.insert(id.to_owned(), snapshot) {
                next.retire(id, previous);
            }
        })
    }

    fn staged_bytes(&self) -> usize {
        self.stages
            .values()
            .map(|stage| stage.snapshot.storage_bytes())
            .sum()
    }

    fn published_bytes(&self) -> usize {
        self.current.values().map(Snapshot::storage_bytes).sum()
    }

    fn publish_daily(
        &mut self,
        id: &str,
        mut snapshot: Snapshot,
        legacy: Result<View, Fault>,
        now: Instant,
        device: Option<&Device>,
    ) -> Result<(), Fault> {
        if !self.stages.get(id).is_some_and(|stage| {
            stage.expires > now && Arc::ptr_eq(&stage.snapshot.index, &snapshot.index)
        }) {
            return Err(Fault::Conflict);
        }
        self.stages.remove(id);
        snapshot.legacy = Some(legacy?);
        self.publish(id, snapshot, device)
    }

    #[cfg(test)]
    fn accept(
        &mut self,
        id: &str,
        observation: &Observation,
        page: Page,
        titled: Option<u64>,
        now: Instant,
    ) -> Result<bool, Fault> {
        match self.stage(id, observation, page, titled, now)? {
            Admission::Ready(done) => Ok(done),
            Admission::Named(snapshot) => {
                self.publish(id, snapshot, None)?;
                Ok(true)
            }
            Admission::Daily(snapshot) => {
                let legacy = daily::prepare(&snapshot);
                self.publish_daily(id, snapshot, legacy, now, None)?;
                Ok(true)
            }
        }
    }

    fn get(&self, id: &str, query: &ReadQuery) -> Result<Value, Fault> {
        if self.unreadable {
            return Err(Fault::Unavailable);
        }
        let snapshot = self.current.get(id).ok_or(Fault::Missing)?;
        let legacy = snapshot
            .legacy
            .as_ref()
            .filter(|_| query.daily.as_deref() != Some("1"));
        let (index, pages) = legacy.map_or((&snapshot.index, &snapshot.pages), |view| {
            (&view.index, &view.pages)
        });
        if let Some(page) = &query.page {
            if query.revision.as_deref() != Some(&snapshot.revision) {
                return Err(Fault::Conflict);
            }
            let page_number = page
                .parse::<usize>()
                .ok()
                .filter(|number| number.to_string() == *page)
                .ok_or(Fault::Missing)?;
            let rows = pages.get(page_number).ok_or(Fault::Missing)?;
            return Ok(json!({"rows":rows.as_ref()}));
        }
        Ok(
            json!({"revision":snapshot.revision,"observedAt":snapshot.observed.stamp,
                  "ranges":index.as_ref(),"titleGeneration":snapshot.title_generation}),
        )
    }
}

impl Snapshot {
    fn storage_bytes(&self) -> usize {
        self.bytes + self.legacy.as_ref().map_or(0, |view| view.bytes)
    }

    fn range_for_page(&self, page: usize) -> Option<Key> {
        self.index
            .iter()
            .find(|(_, entry)| {
                (entry.first_page..entry.first_page + entry.page_count).contains(&page)
            })
            .map(|(kind, _)| *kind)
    }

    fn check_metadata(
        &self,
        observed: &Observation,
        request: &Page,
        titled: Option<u64>,
    ) -> Result<(), Fault> {
        if &self.observed != observed
            || self.title_generation != titled
            || self.revision != request.revision
            || (self.total_pages > 0 && request.page >= self.total_pages)
        {
            return Err(Fault::Conflict);
        }
        if request.page == 0 {
            let total = request.total_pages.ok_or(Fault::Malformed)?;
            let index = schema::admit_index(
                request.ranges.as_ref().ok_or(Fault::Malformed)?.clone(),
                total,
                observed,
            )?;
            if total != self.total_pages || &index != self.index.as_ref() {
                return Err(Fault::Conflict);
            }
        }
        Ok(())
    }

    fn check_retry(
        &self,
        observed: &Observation,
        request: Page,
        titled: Option<u64>,
    ) -> Result<(), Fault> {
        self.check_metadata(observed, &request, titled)?;
        let source = if request.page == 0 && self.total_pages == 0 {
            &[][..]
        } else {
            self.pages
                .get(request.page)
                .map(AsRef::as_ref)
                .ok_or(Fault::Conflict)?
        };
        let (rows, _) = schema::admit_rows(
            request.rows,
            self.range_for_page(request.page),
            observed.projects,
            titled.is_some(),
        )?;
        if source != rows {
            return Err(Fault::Conflict);
        }
        Ok(())
    }

    fn check_details(&self) -> Result<(), Fault> {
        self.index
            .values()
            .try_for_each(|entry| self.check_entry(entry))
    }

    fn check_entry(&self, entry: &RangeEntry) -> Result<(), Fault> {
        let mut sessions = BTreeSet::new();
        let mut projects = BTreeSet::new();
        for Row(_, kind, key, _) in self.pages
            [entry.first_page..entry.first_page + entry.page_count]
            .iter()
            .flat_map(|page| page.iter())
        {
            let keys = match kind {
                Kind::Sessions => &mut sessions,
                Kind::Projects => &mut projects,
            };
            if !keys.insert(key) {
                return Err(Fault::Malformed);
            }
        }
        if sessions.len() != entry.sessions || projects.len() != entry.projects {
            return Err(Fault::Malformed);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReadQuery {
    device_id: Option<String>,
    revision: Option<String>,
    page: Option<String>,
    daily: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WriteQuery {
    device_id: Option<String>,
}

pub(super) async fn get(
    State(state): State<ServerState>,
    Query(query): Query<ReadQuery>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &state.latest.borrow().secret) {
        return unauthorized();
    }
    let Some(id) = query.device_id.clone().filter(|id| !id.is_empty()) else {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"deviceId_required"}),
        );
    };
    state
        .read_uploads(headers, move |uploads| {
            match uploads.fixed_ranges().get(&id, &query) {
                Ok(value) => reply(StatusCode::OK, value),
                Err(error) => error.response(),
            }
        })
        .await
}

pub(super) async fn put(
    State(state): State<ServerState>,
    Query(query): Query<WriteQuery>,
    request: Request,
) -> Response {
    let credential = {
        let latest = state.latest.borrow();
        if !authorized(request.headers(), &latest.secret) {
            return unauthorized();
        }
        Arc::clone(&latest.secret)
    };
    let Some(id) = query
        .device_id
        .filter(|id| super::uploads::valid_device(id))
    else {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"deviceId_required"}),
        );
    };
    let Ok(permit) = state.upload_slots.clone().try_acquire_owned() else {
        return Fault::Busy.response();
    };
    let Ok(body) =
        tokio::time::timeout(READ_TIMEOUT, to_bytes(request.into_body(), REQUEST_BYTES)).await
    else {
        return reply(StatusCode::REQUEST_TIMEOUT, json!({"error":"body_timeout"}));
    };
    let Ok(body) = body else {
        return Fault::TooLarge.response();
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let Ok(page) = serde_json::from_slice::<Page>(&body) else {
            return Fault::Malformed.response();
        };
        let mut response = unauthorized();
        let mut pending = None;
        state.change(|latest, uploads| {
            if !Arc::ptr_eq(&latest.secret, &credential) {
                return false;
            }
            let Some((device, ranges)) = uploads.fixed_producer(&id) else {
                response = Fault::Conflict.response();
                return false;
            };
            let Some(observation) = device.fixed_observation() else {
                response = Fault::Conflict.response();
                return false;
            };
            let titled = page
                .session_title_sync_generation
                .as_ref()
                .and_then(titles::claimed_generation)
                .filter(|generation| latest.titles.permits(&id, Some(*generation)));
            match ranges.stage(&id, &observation, page, titled, Instant::now()) {
                Ok(Admission::Ready(complete)) => {
                    response = reply(StatusCode::OK, json!({"complete":complete}));
                    complete && latest.take_upload(uploads)
                }
                Ok(Admission::Named(snapshot)) => match ranges.publish(&id, snapshot, Some(device))
                {
                    Ok(()) => {
                        response = reply(StatusCode::OK, json!({"complete":true}));
                        latest.take_upload(uploads)
                    }
                    Err(error) => {
                        response = error.response();
                        false
                    }
                },
                Ok(Admission::Daily(snapshot)) => {
                    pending = Some(snapshot);
                    false
                }
                Err(error) => {
                    response = error.response();
                    false
                }
            }
        });
        if let Some(snapshot) = pending {
            let projection = daily::prepare(&snapshot);
            state.change(|latest, uploads| {
                if !Arc::ptr_eq(&latest.secret, &credential) {
                    return false;
                }
                let Some((device, ranges)) = uploads.fixed_producer(&id) else {
                    response = Fault::Conflict.response();
                    return false;
                };
                if device.fixed_observation().as_ref() != Some(&snapshot.observed)
                    || snapshot
                        .title_generation
                        .is_some_and(|generation| !latest.titles.permits(&id, Some(generation)))
                {
                    response = Fault::Conflict.response();
                    return false;
                }
                match ranges.publish_daily(&id, snapshot, projection, Instant::now(), Some(device))
                {
                    Ok(()) => {
                        response = reply(StatusCode::OK, json!({"complete":true}));
                        latest.take_upload(uploads)
                    }
                    Err(error) => {
                        response = error.response();
                        false
                    }
                }
            });
        }
        response
    })
    .await
    .unwrap_or_else(|_| Fault::Busy.response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::history;

    const DEVICE: &str = "fixture";
    const REVISION: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";

    fn observation() -> Observation {
        Observation {
            stamp: "2026-12-14T15:00:00Z".into(),
            instant: DateTime::parse_from_rfc3339("2026-12-14T15:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            day: history::parse_date("2026-12-14").unwrap(),
            projects: true,
        }
    }

    fn page(number: usize, session: &str) -> Page {
        let mut value = json!({"observedAt": observation().stamp, "revision":REVISION, "page":number,
            "rows":[["last7","sessions",format!("codex:{session}"),
                {"client":"codex","sessionId":session,"totalTokens":7,"title":"Generated title","preview":"Generated private preview"}]]});
        if number == 0 {
            value["ranges"] = json!({"last7":{
                "start":"2026-12-08","end":"2026-12-14","totals":{"totalTokens":14},
                "sessions":2,"projects":0,"firstPage":0,"pageCount":2
            }});
            value["totalPages"] = 2.into();
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn accepts_only_complete_pages_and_checks_retries() {
        let mut store = Store::default();
        let observation = observation();
        let now = Instant::now();
        assert!(
            !store
                .accept(DEVICE, &observation, page(0, "one"), None, now)
                .unwrap()
        );
        assert_eq!(store.revision(DEVICE), None);
        assert!(
            !store
                .accept(DEVICE, &observation, page(0, "one"), None, now)
                .unwrap()
        );
        assert_eq!(
            store.accept(DEVICE, &observation, page(0, "changed"), None, now),
            Err(Fault::Conflict)
        );
        assert_eq!(
            store.accept(DEVICE, &observation, page(1, "one"), None, now),
            Err(Fault::Malformed)
        );
        assert!(
            store
                .accept(DEVICE, &observation, page(1, "two"), None, now)
                .unwrap()
        );
        assert_eq!(store.revision(DEVICE), Some(REVISION));
        assert!(
            store
                .accept(DEVICE, &observation, page(1, "two"), None, now)
                .unwrap()
        );
        let output = store
            .get(
                DEVICE,
                &ReadQuery {
                    device_id: None,
                    revision: Some(REVISION.into()),
                    page: Some("0".into()),
                    daily: None,
                },
            )
            .unwrap();
        assert_eq!(output["rows"][0][3]["totalTokens"], 7);
        assert!(output["rows"][0][3].get("title").is_none());
        assert!(output["rows"][0][3].get("preview").is_none());
    }

    #[test]
    fn expired_or_revoked_stages_cannot_publish() {
        let mut store = Store::default();
        let observation = observation();
        let now = Instant::now();
        assert!(
            !store
                .accept(DEVICE, &observation, page(0, "one"), Some(1), now)
                .unwrap()
        );
        assert_eq!(
            store.accept(DEVICE, &observation, page(1, "two"), Some(1), now + LEASE),
            Err(Fault::Conflict)
        );
        assert!(
            !store
                .accept(DEVICE, &observation, page(0, "one"), Some(1), now + LEASE)
                .unwrap()
        );
        store.revoke_titles(DEVICE);
        assert_eq!(
            store.accept(DEVICE, &observation, page(0, "one"), None, now + LEASE),
            Err(Fault::Conflict)
        );
        assert_eq!(store.revision(DEVICE), None);
    }

    #[test]
    fn staging_has_a_separate_budget_from_complete_publications() {
        let mut store = Store::default();
        let observed = observation();
        let now = Instant::now();
        assert!(matches!(
            store.stage(DEVICE, &observed, page(0, "one"), None, now),
            Ok(Admission::Ready(false))
        ));
        let Admission::Named(mut finished) = store
            .stage(DEVICE, &observed, page(1, "two"), None, now)
            .unwrap()
        else {
            panic!("the final page must complete the range");
        };
        finished.bytes = STORE_BYTES + 1;
        assert_eq!(
            store.publish(DEVICE, finished.clone(), None),
            Err(Fault::TooLarge)
        );
        finished.bytes = STORE_BYTES;
        store.publish(DEVICE, finished.clone(), None).unwrap();
        store
            .publish("other-device", finished.clone(), None)
            .unwrap();
        assert_eq!(store.published_bytes(), PUBLISHED_BYTES);
        assert_eq!(
            store.publish("third-device", finished, None),
            Err(Fault::Busy)
        );
        assert!(matches!(
            store.stage("third-device", &observed, page(0, "one"), None, now),
            Ok(Admission::Ready(false))
        ));
    }
}
