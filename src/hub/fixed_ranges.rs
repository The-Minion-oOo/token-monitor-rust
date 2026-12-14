use super::{ServerState, authorized, reply, titles, unauthorized};
use axum::body::to_bytes;
use axum::extract::{Query, Request, State};
use axum::response::Response;
use chrono::{DateTime, Local, NaiveDate, Utc};
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) mod read;
mod schema;
use schema::{Index, Kind, Page, Range, Row};

const MAX_PAGES: usize = 32;
const MAX_STAGED: usize = 4;
const MAX_RETIRED: usize = 32;
const PAGE_BYTES: usize = 512 * 1024;
const STORE_BYTES: usize = 32 * 1024 * 1024;
const REQUEST_BYTES: usize = 2 * 1024 * 1024;
const LEASE: Duration = Duration::from_secs(300);
const READ_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Observation {
    pub stamp: String,
    pub instant: DateTime<Utc>,
    pub day: NaiveDate,
    pub projects: bool,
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
}

struct Staged {
    snapshot: Snapshot,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct Store {
    stages: BTreeMap<String, Staged>,
    current: BTreeMap<String, Snapshot>,
    retired: BTreeMap<String, (DateTime<Utc>, Vec<String>)>,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Fault {
    Malformed,
    Conflict,
    Missing,
    TooLarge,
    Busy,
}

impl Fault {
    fn response(self) -> Response {
        let (status, code) = match self {
            Self::Malformed => (StatusCode::BAD_REQUEST, "bad_fixed_range_page"),
            Self::Conflict => (StatusCode::CONFLICT, "fixed_range_revision_mismatch"),
            Self::Missing => (StatusCode::NOT_FOUND, "not_found"),
            Self::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
            Self::Busy => (StatusCode::TOO_MANY_REQUESTS, "fixed_range_busy"),
        };
        reply(status, json!({"error":code}))
    }
}

impl Store {
    pub(super) fn forget(&mut self, id: &str) {
        self.stages.remove(id);
        self.current.remove(id);
        self.retired.remove(id);
    }

    pub(super) fn retain_observation(&mut self, id: &str, observation: Option<&Observation>) {
        if self
            .stages
            .get(id)
            .is_some_and(|stage| Some(&stage.snapshot.observed) != observation)
        {
            self.stages.remove(id);
        }
        if self
            .current
            .get(id)
            .is_some_and(|published| Some(&published.observed) != observation)
            && let Some(snapshot) = self.current.remove(id)
        {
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

    pub(super) fn revoke_titles(&mut self, id: &str) {
        if let Some(stage) = self.stages.remove(id)
            && stage.snapshot.title_generation.is_some()
        {
            self.retire(id, stage.snapshot);
        }
        if self
            .current
            .get(id)
            .is_some_and(|value| value.title_generation.is_some())
            && let Some(snapshot) = self.current.remove(id)
        {
            self.retire(id, snapshot);
        }
    }

    fn retire(&mut self, id: &str, snapshot: Snapshot) {
        let entry = self
            .retired
            .entry(id.to_owned())
            .or_insert_with(|| (snapshot.observed.instant, Vec::new()));
        if snapshot.observed.instant > entry.0 {
            *entry = (snapshot.observed.instant, Vec::new());
        }
        if snapshot.observed.instant == entry.0
            && entry.1.len() < MAX_RETIRED
            && !entry.1.contains(&snapshot.revision)
        {
            entry.1.push(snapshot.revision);
        }
    }

    pub(super) fn revision(&self, id: &str) -> Option<&str> {
        Some(self.current.get(id)?.revision.as_str())
    }

    pub(super) fn revisions(&self) -> Value {
        self.current
            .iter()
            .map(|(id, snapshot)| (id.clone(), snapshot.revision.clone().into()))
            .collect::<serde_json::Map<String, Value>>()
            .into()
    }

    fn accept(
        &mut self,
        id: &str,
        observation: &Observation,
        page: Page,
        titled: Option<u64>,
        now: Instant,
    ) -> Result<bool, Fault> {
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
            return Ok(true);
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
                    },
                    true,
                )
            }
            _ => return Err(Fault::Conflict),
        };
        if page.page < candidate.pages.len() {
            candidate.check_retry(observation, page, titled)?;
            return Ok(false);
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
        let complete = candidate.pages.len() == candidate.total_pages;
        let used = self
            .stages
            .values()
            .map(|stage| stage.snapshot.bytes)
            .sum::<usize>()
            + self
                .current
                .values()
                .map(|snapshot| snapshot.bytes)
                .sum::<usize>()
            - existing.map_or(0, |stage| stage.snapshot.bytes);
        let replacing = if complete {
            self.current.get(id).map_or(0, |snapshot| snapshot.bytes)
        } else {
            0
        };
        if used + candidate.bytes - replacing > STORE_BYTES {
            return Err(Fault::Busy);
        }
        if complete {
            candidate.check_details()?;
            self.stages.remove(id);
            if let Some(previous) = self.current.insert(id.to_owned(), candidate) {
                self.retire(id, previous);
            }
        } else {
            self.stages.insert(
                id.to_owned(),
                Staged {
                    snapshot: candidate,
                    expires: now + LEASE,
                },
            );
        }
        Ok(complete)
    }

    fn get(&self, id: &str, query: &ReadQuery) -> Result<Value, Fault> {
        let snapshot = self.current.get(id).ok_or(Fault::Missing)?;
        if let Some(page) = &query.page {
            if query.revision.as_deref() != Some(&snapshot.revision) {
                return Err(Fault::Conflict);
            }
            let page_number = page
                .parse::<usize>()
                .ok()
                .filter(|number| number.to_string() == *page)
                .ok_or(Fault::Missing)?;
            let rows = snapshot.pages.get(page_number).ok_or(Fault::Missing)?;
            return Ok(json!({"rows":rows.as_ref()}));
        }
        Ok(
            json!({"revision":snapshot.revision,"observedAt":snapshot.observed.stamp,
                  "ranges":snapshot.index.as_ref(),"titleGeneration":snapshot.title_generation}),
        )
    }
}

impl Snapshot {
    fn range_for_page(&self, page: usize) -> Option<Range> {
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
        for entry in self.index.values() {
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
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let Some(id) = query.device_id.as_deref().filter(|id| !id.is_empty()) else {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"error":"deviceId_required"}),
        );
    };
    let uploads = state
        .uploads
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    match uploads.fixed_ranges().get(id, &query) {
        Ok(value) => reply(StatusCode::OK, value),
        Err(error) => error.response(),
    }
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
        state.latest.send_if_modified(|latest| {
            if !Arc::ptr_eq(&latest.secret, &credential) {
                return false;
            }
            let mut uploads = state
                .uploads
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let Some(observation) = uploads.fixed_observation(&id) else {
                response = Fault::Conflict.response();
                return false;
            };
            let titled = page
                .session_title_sync_generation
                .as_ref()
                .and_then(titles::claimed_generation)
                .filter(|generation| latest.titles.permits(&id, Some(*generation)));
            match uploads
                .fixed_ranges_mut()
                .accept(&id, &observation, page, titled, Instant::now())
            {
                Ok(complete) => {
                    response = reply(StatusCode::OK, json!({"complete":complete}));
                    complete && latest.refresh(Local::now().date_naive(), Utc::now(), &uploads)
                }
                Err(error) => {
                    response = error.response();
                    false
                }
            }
        });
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
}
