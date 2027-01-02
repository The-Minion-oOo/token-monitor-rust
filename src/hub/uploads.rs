use super::fixed_ranges::{self, kept::Kept};
use super::history::{HistoryDocument, parse_date};
use super::project_pages::{self, PageQuery, PageRequest};
use super::titles;
use super::{ServerState, authorized, devices::Device, reply, unauthorized};
use axum::body::Bytes;
use axum::extract::{FromRequest, Request, State};
use axum::response::Response;
use chrono::{Local, NaiveDate, Utc};
use http::{HeaderValue, StatusCode};
use json_patch::{Patch, PatchOperation, patch_unsafe};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use uuid::Uuid;

const DEVICE_ID_LIMIT: usize = 128;
const BODY_LIMIT: usize = 2 * 1024 * 1024;
const STORE_LIMIT: usize = 16 * BODY_LIMIT;
// The stream includes each producer's projection and one aggregate.
const PROJECTION_LIMIT: usize = 6 * BODY_LIMIT;
pub(in crate::hub) const MAX_DEVICES: usize = 32;
const MAX_OPS: usize = 20_000;
const MAX_DEPTH: usize = 64;
const MAX_ARRAY_SHIFT: usize = 2_000_000;
const BODY_TIMEOUT: Duration = Duration::from_secs(15);
const SESSION_TEXT: &[&str] = &[
    "title",
    "sessionTitle",
    "session_title",
    "name",
    "preview",
    "firstUserMessage",
    "first_user_message",
    "customTitle",
    "custom_title",
    "aiTitle",
    "ai_title",
    "message",
    "messages",
    "prompt",
    "content",
    "response",
];

struct Producer {
    device: Device,
    revision: Option<Uuid>,
    snapshot: Arc<[u8]>,
    projected_bytes: usize,
    has_titles: bool,
}

#[derive(Default)]
pub(super) struct Uploads {
    entries: VecDeque<Producer>,
    bytes: usize,
    projected_bytes: usize,
    project_pages: project_pages::Store,
    fixed_ranges: fixed_ranges::Store,
    kept: Kept,
    /// The secret that all of this came with, once something has.
    secret: Option<Arc<[u8]>>,
}

pub(super) fn slots() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(4))
}

impl Uploads {
    pub(super) fn open(
        profile: Option<&std::path::Path>,
        secret: &Arc<[u8]>,
        titles: &titles::Store,
    ) -> Self {
        let (fixed_ranges, mut devices) = fixed_ranges::Store::open(profile, secret, titles);
        let (kept, others) = Kept::open(&fixed_ranges);
        devices.extend(others);
        let mut uploads = Self {
            fixed_ranges,
            kept,
            secret: Some(Arc::clone(secret)),
            ..Self::default()
        };
        uploads.restore_peers(devices);
        uploads
    }

    fn restore_peers(&mut self, mut devices: Vec<Device>) {
        devices.sort_by_key(Device::received_at);
        for device in devices {
            let projected_bytes = device.projection_size();
            if projected_bytes > PROJECTION_LIMIT {
                self.fixed_ranges.forget(device.id());
                continue;
            }
            while self.projected_bytes + projected_bytes > PROJECTION_LIMIT {
                let evicted = self.entries.pop_front().expect("nonempty upload store");
                self.subtract(&evicted);
                self.fixed_ranges.forget(evicted.device.id());
            }
            self.projected_bytes += projected_bytes;
            self.entries.push_back(Producer {
                device,
                revision: None,
                snapshot: Arc::from([]),
                projected_bytes,
                has_titles: false,
            });
        }
    }

    /// Drops what came with an earlier secret. Returns whether the secret was replaced.
    pub(super) fn follow(&mut self, secret: &Arc<[u8]>) -> bool {
        let earlier = self.secret.replace(Arc::clone(secret));
        let replaced = earlier.is_some_and(|earlier| !Arc::ptr_eq(&earlier, secret));
        if replaced {
            let mut fixed_ranges = std::mem::take(&mut self.fixed_ranges);
            fixed_ranges.rotate(secret);
            *self = Self {
                kept: fixed_ranges::kept::clear(&fixed_ranges),
                fixed_ranges,
                secret: self.secret.take(),
                ..Self::default()
            };
        }
        replaced
    }

    pub(super) fn devices(&self) -> Vec<&Device> {
        self.entries.iter().map(|item| &item.device).collect()
    }

    pub(super) fn remove(&mut self, id: &str) -> bool {
        self.project_pages.discard(id);
        self.fixed_ranges.forget(id);
        self.take(id).is_some()
    }

    pub(super) fn persist_removal(&mut self, id: &str) -> Result<(), fixed_ranges::Fault> {
        if self.kept.has(id) {
            let others = self.entries.iter().map(|entry| &entry.device);
            let others = others.filter(|device| device.id() != id);
            self.kept.write(&self.fixed_ranges, others)?;
        }
        self.fixed_ranges.remove_durable(id)
    }

    /// Before the Hub ends.
    pub(super) fn save_devices(&mut self) {
        if self.kept.changed() {
            self.write_devices();
        }
    }

    fn write_devices(&mut self) {
        let devices = self.entries.iter().map(|entry| &entry.device);
        // The next round tries again.
        let _ = self.kept.write(&self.fixed_ranges, devices);
    }

    pub(super) fn project_revisions(&self) -> Value {
        let revisions: Map<String, Value> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let device = &entry.device;
                self.project_pages
                    .readable_revision(device.id(), device.project_claim())
                    .map(|revision| (device.id().to_owned(), revision.into()))
            })
            .collect();
        revisions.into()
    }

    pub(super) fn project_pages(
        &self,
        id: &str,
        query: PageQuery,
    ) -> Result<Value, project_pages::Fault> {
        let claim = self
            .entries
            .iter()
            .find(|entry| entry.device.id() == id)
            .and_then(|entry| entry.device.project_claim());
        self.project_pages.get(id, claim, query)
    }

    pub(super) fn accept_project_page(
        &mut self,
        id: &str,
        page: PageRequest,
    ) -> Result<(bool, bool), project_pages::Fault> {
        let claim = self
            .entries
            .iter()
            .find(|entry| entry.device.id() == id)
            .and_then(|entry| entry.device.project_claim());
        self.project_pages.accept(id, claim, page, Instant::now())
    }

    fn take(&mut self, id: &str) -> Option<Producer> {
        let index = self
            .entries
            .iter()
            .position(|item| item.device.id() == id)?;
        let entry = self.entries.remove(index)?;
        self.subtract(&entry);
        Some(entry)
    }

    fn subtract(&mut self, entry: &Producer) {
        self.bytes -= entry.snapshot.len();
        self.projected_bytes -= entry.projected_bytes;
    }

    fn baseline(&self, device: &str, revision: Uuid) -> Result<Arc<[u8]>, Fault> {
        self.entries
            .iter()
            .find(|item| item.device.id() == device && item.revision == Some(revision))
            .map(|item| Arc::clone(&item.snapshot))
            .ok_or(Fault::Baseline)
    }

    pub(super) fn fixed_ranges(&self) -> &fixed_ranges::Store {
        &self.fixed_ranges
    }

    pub(super) fn fixed_producer(
        &mut self,
        id: &str,
    ) -> Option<(&Device, &mut fixed_ranges::Store)> {
        let producer = self.entries.iter().find(|entry| entry.device.id() == id)?;
        Some((&producer.device, &mut self.fixed_ranges))
    }

    pub(super) fn retry_range_flush(&mut self) -> Result<(), fixed_ranges::Fault> {
        if self.kept.due() {
            self.write_devices();
        }
        self.fixed_ranges.retry_flush()
    }

    pub(super) fn range_maintenance_needed(&self) -> bool {
        self.fixed_ranges.maintenance_needed() || self.kept.due()
    }

    pub(super) fn invalidate_titles(&mut self, id: &str) -> Result<(), fixed_ranges::Fault> {
        let result = self.fixed_ranges.revoke_and_flush(id);
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.device.id() == id)
        else {
            return result;
        };
        entry.revision = None;
        if !entry.has_titles {
            return result;
        }
        let snapshot = serde_json::from_slice::<Value>(&entry.snapshot)
            .ok()
            .and_then(|mut data| {
                redact(&mut data, false, false);
                serde_json::to_vec(&data).ok()
            });
        if let Some(snapshot) = snapshot {
            self.bytes = self.bytes - entry.snapshot.len() + snapshot.len();
            entry.snapshot = snapshot.into();
            entry.has_titles = false;
        } else {
            self.remove(id);
        }
        result
    }

    fn commit(&mut self, mut prepared: Prepared, titles: &titles::Store) -> Result<Value, Fault> {
        if let Some(revision) = prepared.against {
            self.baseline(prepared.device.id(), revision)?;
        }
        let prior = self
            .entries
            .iter()
            .find(|item| item.device.id() == prepared.device.id());
        let retained_calendar = prepared.device.carry_usage(prior.map(|item| &item.device));
        prepared.device.received(Utc::now());
        let hide_projects = !prepared.device.projects_enabled();
        let keep_titles = prepared.has_title_candidates
            && titles.permits(prepared.device.id(), prepared.title_generation);
        if (hide_projects && !prepared.projects_redacted)
            || (prepared.has_title_candidates && !keep_titles)
        {
            let mut raw: Value =
                serde_json::from_slice(&prepared.snapshot).map_err(|_| Fault::BadRequest)?;
            if redact(&mut raw, hide_projects, keep_titles) {
                prepared.snapshot = serde_json::to_vec(&raw).map_err(|_| Fault::BadRequest)?;
            }
        }
        let takes_back = self.kept.has_more_than(&prepared.device);
        let projected_bytes = prepared.device.projection_size();
        if projected_bytes > PROJECTION_LIMIT {
            return Err(Fault::BodyTooLarge);
        }
        let id = prepared.device.id();
        let mut count = self.entries.len() + usize::from(prior.is_none());
        let mut bytes =
            self.bytes - prior.map_or(0, |entry| entry.snapshot.len()) + prepared.snapshot.len();
        let mut projected =
            self.projected_bytes - prior.map_or(0, |entry| entry.projected_bytes) + projected_bytes;
        let mut entries = self.entries.iter().filter(|entry| entry.device.id() != id);
        let mut evictions = Vec::new();
        while count > MAX_DEVICES || bytes > STORE_LIMIT || projected > PROJECTION_LIMIT {
            let entry = entries.next().expect("nonempty upload store");
            evictions.push(entry.device.id());
            count -= 1;
            bytes -= entry.snapshot.len();
            projected -= entry.projected_bytes;
        }
        self.fixed_ranges
            .update_producer(&prepared.device, prepared.without_pages, &evictions)
            .map_err(|_| Fault::StorageUnavailable)?;
        let evicted_count = evictions.len();
        self.take(id);
        for _ in 0..evicted_count {
            let evicted = self.entries.pop_front().expect("nonempty upload store");
            self.subtract(&evicted);
            self.project_pages.discard(evicted.device.id());
        }
        let revision = prepared.negotiate.then(Uuid::new_v4);
        let mut ack = json!({"ok": true, "deviceId": prepared.device.id()});
        if retained_calendar {
            ack["historyCalendarRetained"] = true.into();
        }
        let id = prepared.device.id();
        let claim = prepared.device.project_claim();
        self.project_pages.retain_claim(id, claim);
        acknowledge_projects(&mut ack, &self.project_pages, id, claim);
        if let Some(revision) = revision {
            ack["upload"] = json!({"version": 1, "revision": revision.to_string()});
        }
        self.bytes += prepared.snapshot.len();
        self.projected_bytes += projected_bytes;
        self.kept.change(&self.fixed_ranges, id);
        self.entries.push_back(Producer {
            device: prepared.device,
            revision,
            snapshot: prepared.snapshot.into(),
            projected_bytes,
            has_titles: keep_titles,
        });
        if takes_back {
            self.write_devices();
        }
        Ok(ack)
    }

    fn recover_compact(&mut self, compact: Compact) -> Result<(Value, bool), Fault> {
        let entry = self
            .entries
            .iter_mut()
            .find(|item| {
                item.device.id() == compact.device && item.revision == Some(compact.against)
            })
            .ok_or(Fault::Baseline)?;
        if !self
            .fixed_ranges
            .has_published_day(&compact.device, &compact.stamp, compact.day)
        {
            return Err(Fault::FixedRangeConflict);
        }
        let mut ack = json!({"ok":true, "deviceId":compact.device});
        acknowledge_projects(
            &mut ack,
            &self.project_pages,
            &compact.device,
            entry.device.project_claim(),
        );
        let Some(history) = compact.history else {
            return Ok((ack, false));
        };
        let history = entry.device.complete_history(history);
        let Some(projected) = entry.device.recovery_projection_size(&history) else {
            return Ok((ack, false));
        };
        let bytes = self.projected_bytes - entry.projected_bytes + projected;
        if bytes > PROJECTION_LIMIT {
            return Err(Fault::BodyTooLarge);
        }
        let mut updated = entry.device.clone();
        let changed = updated.restore_history(history);
        if changed {
            self.fixed_ranges
                .refresh_device(&updated)
                .map_err(|_| Fault::StorageUnavailable)?;
            entry.device = updated;
        }
        entry.projected_bytes = projected;
        self.projected_bytes = bytes;
        Ok((ack, changed))
    }
}

fn acknowledge_projects(
    ack: &mut Value,
    project_pages: &project_pages::Store,
    id: &str,
    claim: Option<&str>,
) {
    if claim.is_some() {
        ack["allTimeProjectPages"] = 1.into();
        ack["allTimeProjectsRevision"] = json!(project_pages.readable_revision(id, claim));
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Snapshot { negotiate: bool },
    Delta,
    Compact,
}

#[derive(Debug)]
enum Fault {
    Unauthorized,
    Busy,
    Timeout,
    BodyTooLarge,
    BadRequest,
    DeviceRequired,
    BadDelta,
    Baseline,
    FixedRangeConflict,
    StorageUnavailable,
}

impl Fault {
    fn response(self) -> Response {
        let (status, error) = match self {
            Self::Unauthorized => return unauthorized(),
            Self::Busy => (StatusCode::SERVICE_UNAVAILABLE, "upload_busy"),
            Self::Timeout => (StatusCode::REQUEST_TIMEOUT, "upload_timeout"),
            Self::BodyTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
            Self::BadRequest => (StatusCode::BAD_REQUEST, "bad_request"),
            Self::DeviceRequired => (StatusCode::BAD_REQUEST, "deviceId_required"),
            Self::BadDelta => (StatusCode::BAD_REQUEST, "invalid_upload_delta"),
            Self::Baseline => (StatusCode::CONFLICT, "upload_baseline_mismatch"),
            Self::FixedRangeConflict => (StatusCode::CONFLICT, "fixed_range_revision_mismatch"),
            Self::StorageUnavailable => (
                StatusCode::SERVICE_UNAVAILABLE,
                "fixed_range_storage_unavailable",
            ),
        };
        reply(status, json!({"error": error}))
    }
}

struct Prepared {
    device: Device,
    snapshot: Vec<u8>,
    against: Option<Uuid>,
    negotiate: bool,
    /// Whether the producer says that it has no pages of sessions.
    without_pages: bool,
    projects_redacted: bool,
    title_generation: Option<u64>,
    has_title_candidates: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delta {
    device_id: String,
    base_revision: String,
    patch: Patch,
}

struct Compact {
    device: String,
    against: Uuid,
    stamp: String,
    day: NaiveDate,
    history: Option<HistoryDocument>,
}

struct ReplyOptions {
    minimal: bool,
    fixed_ranges: bool,
    report_revision: bool,
}

pub(super) async fn full(State(state): State<ServerState>, request: Request) -> Response {
    let negotiate =
        request.headers().get("x-token-monitor-upload") == Some(&HeaderValue::from_static("1"));
    handle(state, request, Kind::Snapshot { negotiate }).await
}

pub(super) async fn delta(State(state): State<ServerState>, request: Request) -> Response {
    handle(state, request, Kind::Delta).await
}

pub(super) async fn compact(State(state): State<ServerState>, request: Request) -> Response {
    handle(state, request, Kind::Compact).await
}

async fn handle(state: ServerState, request: Request, kind: Kind) -> Response {
    match receive(state, request, kind).await {
        Ok(ack) => reply(StatusCode::OK, ack),
        Err(error) => error.response(),
    }
}

async fn receive(state: ServerState, request: Request, kind: Kind) -> Result<Value, Fault> {
    let minimal = request
        .headers()
        .get("x-token-monitor-response")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("minimal"));
    // Javis's app sends no header before it knows its sessions, and the pages stay then.
    let fixed_ranges = request.headers().get("x-token-monitor-fixed-ranges");
    let fixed_ranges_enabled = fixed_ranges == Some(&HeaderValue::from_static("1"));
    let without_pages = fixed_ranges == Some(&HeaderValue::from_static("0"));
    let (credential, prepare_titles) = {
        let latest = state.latest.borrow();
        if !authorized(request.headers(), &latest.secret) {
            return Err(Fault::Unauthorized);
        }
        (Arc::clone(&latest.secret), latest.titles.enabled())
    };
    let permit = state
        .upload_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| Fault::Busy)?;
    let body = tokio::time::timeout(BODY_TIMEOUT, Bytes::from_request(request, &state))
        .await
        .map_err(|_| Fault::Timeout)?
        .map_err(|error| {
            if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
                Fault::BodyTooLarge
            } else {
                Fault::BadRequest
            }
        })?;

    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let options = ReplyOptions {
            minimal,
            fixed_ranges: fixed_ranges_enabled,
            report_revision: matches!(kind, Kind::Compact),
        };
        if matches!(kind, Kind::Compact) {
            let recovered = prepare_compact(&body, &state.uploads)?;
            commit_reply(&state, &credential, options, |uploads, _| {
                uploads.recover_compact(recovered)
            })
        } else {
            let mut prepared = prepare(kind, &body, &state.uploads, prepare_titles)?;
            prepared.without_pages = without_pages;
            commit_reply(&state, &credential, options, |uploads, titles| {
                uploads.commit(prepared, titles).map(|ack| (ack, true))
            })
        }
    })
    .await
    .map_err(|_| Fault::Busy)?
}

fn commit_reply(
    state: &ServerState,
    credential: &Arc<[u8]>,
    options: ReplyOptions,
    commit: impl FnOnce(&mut Uploads, &titles::Store) -> Result<(Value, bool), Fault>,
) -> Result<Value, Fault> {
    // Rotations and commits run one after the other. The identity check also
    // rejects A → B → A during a buffered request.
    let mut result = Err(Fault::Unauthorized);
    state.change(|latest, uploads| {
        if !Arc::ptr_eq(&latest.secret, credential) {
            return false;
        }
        let (mut ack, refresh) = match commit(uploads, &latest.titles) {
            Ok(committed) => committed,
            Err(error) => {
                result = Err(error);
                return false;
            }
        };
        if options.fixed_ranges {
            ack["fixedRanges"] = 1.into();
            ack["dailySessionRanges"] = 1.into();
            // The titles of the pages are added to the sessions beside the totals.
            ack["liveSessionTitles"] = 1.into();
            let revision = ack["deviceId"]
                .as_str()
                .and_then(|id| uploads.fixed_ranges.revision(id));
            // Ordinary acknowledgments ask the legacy producer to replay missing pages.
            if options.report_revision || revision.is_none() {
                ack["fixedRangeRevision"] = json!(revision);
            }
        }
        let changed = refresh
            && if options.minimal {
                latest.take_upload(uploads)
            } else {
                latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
            };
        if !options.minimal
            && let Some(frame) = latest.current()
        {
            ack["stats"] = frame.published.stats.clone();
        }
        result = Ok(ack);
        changed
    });
    // The window can replace the secret while a commit runs.
    if !Arc::ptr_eq(&state.latest.borrow().secret, credential) {
        return Err(Fault::Unauthorized);
    }
    result
}

fn prepare_compact(body: &[u8], uploads: &Mutex<Uploads>) -> Result<Compact, Fault> {
    let (data, device, against) = reconstruct_delta(body, uploads)?;
    if serde_json::to_vec(&data)
        .map_err(|_| Fault::BadDelta)?
        .len()
        > BODY_LIMIT
    {
        return Err(Fault::BodyTooLarge);
    }
    let stamp = data["updatedAt"]
        .as_str()
        .filter(|stamp| stamp.len() <= 40)
        .ok_or(Fault::FixedRangeConflict)?
        .to_owned();
    let day = data["periodWindows"]["today"]["key"]
        .as_str()
        .and_then(parse_date)
        .ok_or(Fault::FixedRangeConflict)?;
    let history = HistoryDocument::recovery(&data["history"]);
    Ok(Compact {
        device,
        against,
        stamp,
        day,
        history,
    })
}

fn prepare(
    kind: Kind,
    body: &[u8],
    uploads: &Mutex<Uploads>,
    prepare_titles: bool,
) -> Result<Prepared, Fault> {
    if body.len() > BODY_LIMIT {
        return Err(Fault::BodyTooLarge);
    }
    let (mut data, device, against, negotiate) = match kind {
        Kind::Snapshot { negotiate } => {
            let data: Value = serde_json::from_slice(body).map_err(|_| Fault::BadRequest)?;
            if !within_depth(&data, MAX_DEPTH) {
                return Err(Fault::BadRequest);
            }
            let name = device_id(&data).ok_or(Fault::DeviceRequired)?;
            if !valid_device(name) {
                return Err(Fault::BadRequest);
            }
            let device = name.to_owned();
            (data, device, None, negotiate)
        }
        Kind::Delta | Kind::Compact => {
            let (data, device, against) = reconstruct_delta(body, uploads)?;
            (data, device, Some(against), true)
        }
    };
    let rebuilt = serde_json::to_vec(&data).map_err(|_| Fault::BadRequest)?;
    if rebuilt.len() > BODY_LIMIT {
        return Err(Fault::BodyTooLarge);
    }
    let projects_redacted = data["projectsEnabled"] == false;
    let title_generation = data
        .get("sessionTitleSyncGeneration")
        .and_then(titles::claimed_generation);
    let has_title_candidates = prepare_titles && title_generation.is_some();
    let snapshot = if redact(&mut data, projects_redacted, has_title_candidates) {
        serde_json::to_vec(&data).map_err(|_| Fault::BadRequest)?
    } else {
        rebuilt
    };
    Ok(Prepared {
        device: Device::new(&device, &data, Utc::now()),
        snapshot,
        against,
        negotiate,
        without_pages: false,
        projects_redacted,
        title_generation,
        has_title_candidates,
    })
}

fn reconstruct_delta(
    body: &[u8],
    uploads: &Mutex<Uploads>,
) -> Result<(Value, String, Uuid), Fault> {
    if body.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(Fault::BadDelta);
    }
    let Delta {
        device_id: device,
        base_revision,
        patch,
    } = serde_json::from_slice(body).map_err(|_| Fault::BadDelta)?;
    if !valid_device(&device) || patch.0.len() > MAX_OPS {
        return Err(Fault::BadDelta);
    }
    let against = Uuid::parse_str(&base_revision).map_err(|_| Fault::Baseline)?;
    if against.to_string() != base_revision {
        return Err(Fault::Baseline);
    }
    let baseline = uploads
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .baseline(&device, against)?;
    let mut data: Value = serde_json::from_slice(&baseline).map_err(|_| Fault::BadDelta)?;
    apply_delta(&mut data, &patch)?;
    if device_id(&data) != Some(&device) {
        return Err(Fault::BadDelta);
    }
    Ok((data, device, against))
}

fn apply_delta(data: &mut Value, patch: &Patch) -> Result<(), Fault> {
    let mut remaining_shift = MAX_ARRAY_SHIFT;
    for operation in &patch.0 {
        let path = operation.path();
        let depth = path.tokens().count();
        let allowed_depth = MAX_DEPTH.checked_sub(depth).ok_or(Fault::BadDelta)?;
        match operation {
            PatchOperation::Add(add) if within_depth(&add.value, allowed_depth) => (),
            PatchOperation::Replace(replace) if within_depth(&replace.value, allowed_depth) => (),
            PatchOperation::Remove(_) if depth > 0 => (),
            _ => return Err(Fault::BadDelta),
        }
        if matches!(
            operation,
            PatchOperation::Add(_) | PatchOperation::Remove(_)
        ) && let Some(parent) = path.parent()
            && let Some(rows) = data.pointer(parent.as_str()).and_then(Value::as_array)
        {
            remaining_shift = remaining_shift
                .checked_sub(rows.len())
                .ok_or(Fault::BadDelta)?;
        }
        // Reconstruct on a private copy. The acknowledged snapshot is replaced
        // once, after all operations and device identity have been checked.
        patch_unsafe(data, std::slice::from_ref(operation)).map_err(|_| Fault::BadDelta)?;
    }
    Ok(())
}

fn within_depth(value: &Value, remaining: usize) -> bool {
    match value {
        Value::Object(map) => {
            remaining > 0 && map.values().all(|child| within_depth(child, remaining - 1))
        }
        Value::Array(array) => {
            remaining > 0 && array.iter().all(|child| within_depth(child, remaining - 1))
        }
        _ => true,
    }
}

fn device_id(data: &Value) -> Option<&str> {
    data.get("deviceId")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .or_else(|| data.get("id").and_then(Value::as_str))
}

pub(super) fn valid_device(id: &str) -> bool {
    !id.trim().is_empty()
        && id.len() <= DEVICE_ID_LIMIT
        && !id.chars().any(char::is_control)
        && id != super::LOCAL_DEVICE_ID
}

fn redact(data: &mut Value, hide_projects: bool, keep_titles: bool) -> bool {
    let mut stripped = drop_inline_ranges(data);
    if let Some(periods) = data.get_mut("periods") {
        stripped |= drop_inline_ranges(periods);
    }
    if hide_projects && let Some(object) = data.as_object_mut() {
        for key in [
            "allTimeProjectsOmitted",
            "allTimeProjectsIncomplete",
            "allTimeProjectsRevision",
            "periodProjectsOmitted",
        ] {
            stripped |= object.remove(key).is_some();
        }
    }
    for name in ["today", "month", "allTime"] {
        if let Some(period) = data.get_mut(name) {
            stripped |= redact_period(period, hide_projects, keep_titles);
        }
        if let Some(period) = data
            .get_mut("periods")
            .and_then(|periods| periods.get_mut(name))
        {
            stripped |= redact_period(period, hide_projects, keep_titles);
        }
    }
    stripped
}

fn drop_inline_ranges(value: &mut Value) -> bool {
    let Some(object) = value.as_object_mut() else {
        return false;
    };
    let mut removed = false;
    for name in ["nativeRanges", "nativeRangeWindows", "dailySessionPeriods"] {
        removed |= object.remove(name).is_some();
    }
    removed
}

fn redact_period(period: &mut Value, hide_projects: bool, keep_titles: bool) -> bool {
    let mut stripped = false;
    if hide_projects && let Some(object) = period.as_object_mut() {
        stripped |= object.remove("projects").is_some();
    }
    let mut session = |value: &mut Value| {
        if let Some(row) = value.as_object_mut() {
            let title = keep_titles
                .then(|| row.get("title").and_then(titles::canonical_title))
                .flatten();
            for key in SESSION_TEXT {
                stripped |= row.remove(*key).is_some();
            }
            if let Some(title) = title {
                row.insert("title".into(), title.into());
            }
            if hide_projects {
                for key in ["projectLabel", "project_label", "projectId", "project_id"] {
                    stripped |= row.remove(key).is_some();
                }
            }
        }
    };
    match period.get_mut("sessions") {
        Some(Value::Object(rows)) => rows.values_mut().for_each(&mut session),
        Some(Value::Array(rows)) => rows.iter_mut().for_each(session),
        _ => (),
    }
    stripped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::LatestSnapshot;
    use axum::body::Body;
    use http::header::AUTHORIZATION;
    use std::io;
    use tokio::sync::{mpsc, watch};
    use tokio_stream::wrappers::ReceiverStream;

    fn ingest(store: &Mutex<Uploads>, kind: Kind, payload: Value) -> Result<Value, Fault> {
        let prepared = prepare(kind, &serde_json::to_vec(&payload).unwrap(), store, false)?;
        store
            .lock()
            .unwrap()
            .commit(prepared, &titles::Store::default())
    }

    fn revision(ack: &Value) -> &Value {
        &ack["upload"]["revision"]
    }

    fn snapshot(store: &Mutex<Uploads>, name: &str) -> Value {
        let guard = store.lock().unwrap();
        let row = guard
            .entries
            .iter()
            .find(|row| row.device.id() == name)
            .unwrap();
        serde_json::from_slice(&row.snapshot).unwrap()
    }

    fn server() -> (watch::Sender<LatestSnapshot>, ServerState) {
        let (sender, _) = watch::channel(LatestSnapshot {
            secret: Arc::from(&b"fixture-A"[..]),
            ..LatestSnapshot::default()
        });
        (
            sender.clone(),
            ServerState {
                latest: sender,
                subscribers: Arc::new(Semaphore::new(1)),
                uploads: Arc::new(Mutex::new(Uploads::default())),
                upload_slots: slots(),
                systems: Default::default(),
                #[cfg(desktop)]
                phones: Default::default(),
            },
        )
    }

    #[test]
    fn inline_ranges_are_excluded_from_full_and_delta_baselines() {
        let store = Mutex::new(Uploads::default());
        let uploaded = ingest(&store, Kind::Snapshot { negotiate:true }, json!({
            "deviceId":"fixture",
            "today":{"totalTokens":7},
            "nativeRanges":{"last7":{"sessions":{"demo":{"title":"Generated private title"}}}},
            "periods":{"dailySessionPeriods":{"2026-12-14":{"sessions":{"demo":{"preview":"Generated private preview"}}}}}
        })).unwrap();
        let accepted = snapshot(&store, "fixture");
        assert!(accepted.get("nativeRanges").is_none());
        assert!(accepted["periods"].get("dailySessionPeriods").is_none());

        ingest(
            &store,
            Kind::Delta,
            json!({
                "deviceId":"fixture",
                "baseRevision": revision(&uploaded),
                "patch":[{"op":"add","path":"/dailySessionPeriods","value":{
                    "2026-12-14":{"sessions":{"demo":{"title":"Generated private delta title"}}}
                }}]
            }),
        )
        .unwrap();
        assert!(
            snapshot(&store, "fixture")
                .get("dailySessionPeriods")
                .is_none()
        );
    }

    #[test]
    fn title_permission_is_checked_again_at_commit_and_revocation_retires_the_baseline() {
        let root = tempfile::tempdir().unwrap();
        let save_policy = |enabled, generation| {
            let policy = json!({"version":1,"devices":{"fixture":{"enabled":enabled,"generation":generation}}});
            std::fs::write(root.path().join(titles::FILE), policy.to_string()).unwrap();
            titles::Store::open(Some(root.path()), true)
        };
        let allowed = save_policy(true, 1);
        let store = Mutex::new(Uploads::default());
        let upload = json!({
            "deviceId":"fixture",
            "updatedAt": Utc::now().to_rfc3339(),
            "sessionTitleSyncGeneration":1,
            "today":{"totalTokens":7,"sessions":{"demo":{
                "title":"   Generated   title   ",
                "sessionTitle":"Compatibility title must be discarded",
                "message":"Fixture message must be discarded",
                "totalTokens":7
            }}}
        });
        let source = serde_json::to_vec(&upload).unwrap();
        let kind = Kind::Snapshot { negotiate: true };
        let valid = prepare(kind, &source, &store, true).unwrap();
        let late = prepare(kind, &source, &store, true).unwrap();
        let acknowledged = store.lock().unwrap().commit(valid, &allowed).unwrap();
        let admitted = snapshot(&store, "fixture");
        assert_eq!(
            admitted["today"]["sessions"]["demo"]["title"],
            "Generated title"
        );
        assert!(
            admitted["today"]["sessions"]["demo"]
                .get("message")
                .is_none()
        );
        assert!(
            admitted["today"]["sessions"]["demo"]
                .get("sessionTitle")
                .is_none()
        );

        let delta = json!({"deviceId":"fixture","baseRevision":revision(&acknowledged),
                          "patch":[{"op":"replace","path":"/today/sessions/demo/title","value":"Earlier title"}]});
        let delta = prepare(
            Kind::Delta,
            &serde_json::to_vec(&delta).unwrap(),
            &store,
            true,
        )
        .unwrap();

        let revoked = save_policy(false, 2);
        store.lock().unwrap().invalidate_titles("fixture").unwrap();
        let retained = snapshot(&store, "fixture");
        assert!(retained["today"]["sessions"]["demo"].get("title").is_none());
        assert_eq!(retained["today"]["sessions"]["demo"]["totalTokens"], 7);
        assert!(matches!(
            store.lock().unwrap().commit(delta, &revoked),
            Err(Fault::Baseline)
        ));

        store.lock().unwrap().commit(late, &revoked).unwrap();
        let stale = snapshot(&store, "fixture");
        assert!(stale["today"]["sessions"]["demo"].get("title").is_none());
    }

    #[tokio::test]
    async fn review_a_ordinary_uploads_keep_working_when_retained_ranges_cannot_be_read() {
        for stored in [
            b"{".as_slice(),
            br#"{"version":999,"ranges":[]}"#.as_slice(),
        ] {
            let root = tempfile::tempdir().unwrap();
            let database = root.path().join("hub-fixed-ranges.json");
            std::fs::write(&database, stored).unwrap();
            let (latest, state) = server();
            {
                let latest = latest.borrow();
                *state.uploads.lock().unwrap() = Uploads::open(
                    Some(&root.path().join("settings.json")),
                    &latest.secret,
                    &latest.titles,
                );
            }
            for (name, total) in [("first", 42), ("second", 51)] {
                let body = json!({"deviceId":name, "today":{"totalTokens":total}});
                let mut request = Request::new(Body::from(body.to_string()));
                request
                    .headers_mut()
                    .insert(AUTHORIZATION, HeaderValue::from_static("Bearer fixture-A"));
                let accepted = receive(state.clone(), request, Kind::Snapshot { negotiate: true })
                    .await
                    .unwrap();
                assert_eq!(accepted["deviceId"], name);
                assert_eq!(
                    snapshot(&state.uploads, name)["today"]["totalTokens"],
                    total
                );
            }
            // It stays under another name.
            let kept = root.path().join("hub-fixed-ranges.unreadable-1.json");
            assert_eq!(std::fs::read(kept).unwrap(), stored);
        }
    }

    #[tokio::test]
    async fn body_limit_follows_authentication_and_rotation_rejects_an_inflight_upload() {
        let kind = Kind::Snapshot { negotiate: true };
        let (latest, state) = server();
        let oversized = || Body::from(vec![b'x'; BODY_LIMIT + 1]);
        let request = Request::new(oversized());
        assert!(matches!(
            receive(state.clone(), request, kind).await,
            Err(Fault::Unauthorized)
        ));
        let mut request = Request::new(oversized());
        request
            .headers_mut()
            .insert(AUTHORIZATION, HeaderValue::from_static("Bearer fixture-A"));
        assert!(matches!(
            receive(state.clone(), request, kind).await,
            Err(Fault::BodyTooLarge)
        ));

        let (send, body) = mpsc::channel::<io::Result<Bytes>>(1);
        let mut request = Request::new(Body::from_stream(ReceiverStream::new(body)));
        request
            .headers_mut()
            .insert(AUTHORIZATION, HeaderValue::from_static("Bearer fixture-A"));
        let upload = tokio::spawn(receive(state.clone(), request, kind));
        tokio::time::timeout(Duration::from_secs(1), async {
            while state.upload_slots.available_permits() == 4 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        latest.send_modify(|current| current.secret = Arc::from(&b"fixture-B"[..]));
        latest.send_modify(|current| current.secret = Arc::from(&b"fixture-A"[..]));
        send.send(Ok(Bytes::from_static(
            br#"{"deviceId":"one","today":{"totalTokens":100}}"#,
        )))
        .await
        .unwrap();
        drop(send);
        assert!(matches!(upload.await.unwrap(), Err(Fault::Unauthorized)));
        assert!(state.uploads.lock().unwrap().entries.is_empty());
    }

    #[test]
    fn revisions_bind_to_one_device_and_invalid_changes_leave_the_snapshot_intact() {
        let store = Mutex::new(Uploads::default());
        let first = ingest(&store, Kind::Snapshot { negotiate: true }, json!({
            "deviceId": "one",
            "today": {"totalTokens": 100, "sessions": {"x": {"title": "first title", "totalTokens": 7}}},
            "periods": {"month": {"sessions": {"y": {"preview": "second title", "totalTokens": 4}}}},
            "history": {"empty": 1, "values": [1, 2]},
        })).unwrap();
        let before = snapshot(&store, "one");
        assert_eq!(before["today"]["sessions"]["x"], json!({"totalTokens": 7}));
        assert_eq!(
            before["periods"]["month"]["sessions"]["y"],
            json!({"totalTokens": 4})
        );

        let delta = |device, patch| json!({ "deviceId": device, "baseRevision": revision(&first), "patch": patch });
        assert!(matches!(
            ingest(&store, Kind::Delta, json!(["one", revision(&first), []])),
            Err(Fault::BadDelta)
        ));
        assert!(matches!(
            ingest(
                &store,
                Kind::Delta,
                json!({"deviceId":"one", "baseRevision":"", "patch":[]})
            ),
            Err(Fault::Baseline)
        ));
        assert!(matches!(
            ingest(&store, Kind::Delta, delta("another", json!([]))),
            Err(Fault::Baseline)
        ));
        for invalid in [
            json!([{"op": "replace", "path": "/today/totalTokens", "value": 0}, {"op": "remove", "path": "/missing"}]),
            json!([{"op": "replace", "path": "/deviceId", "value": "another"}]),
            json!([{"op": "remove", "path": ""}, {"op": "add", "path": "", "value": before}]),
        ] {
            assert!(matches!(
                ingest(&store, Kind::Delta, delta("one", invalid)),
                Err(Fault::BadDelta)
            ));
            assert_eq!(snapshot(&store, "one"), before);
        }

        let update = delta(
            "one",
            json!([
                {"op": "replace", "path": "/today/totalTokens", "value": 0},
                {"op": "replace", "path": "/history/empty", "value": null},
                {"op": "remove", "path": "/history/values/0"},
                {"op": "add", "path": "/today/sessions/x/title", "value": "new title"},
            ]),
        );
        let second = ingest(&store, Kind::Delta, update.clone()).unwrap();
        assert_ne!(revision(&first), revision(&second));
        assert!(matches!(
            ingest(&store, Kind::Delta, update),
            Err(Fault::Baseline)
        ));
        let actual = snapshot(&store, "one");
        assert_eq!(actual["today"]["totalTokens"], 0);
        assert_eq!(actual["history"], json!({"empty":null,"values":[2]}));
        assert_eq!(actual["today"]["sessions"]["x"], json!({"totalTokens": 7}));
    }

    #[test]
    fn eviction_legacy_writes_and_concurrent_commits_require_a_fresh_base() {
        let store = Mutex::new(Uploads::default());
        let first = ingest(
            &store,
            Kind::Snapshot { negotiate: true },
            json!({"id":"one","count":1}),
        )
        .unwrap();
        let payload = serde_json::to_vec(&json!({
            "deviceId":"one", "baseRevision": revision(&first),
            "patch":[{"op":"replace","path":"/count","value":2}]
        }))
        .unwrap();
        let a = prepare(Kind::Delta, &payload, &store, false).unwrap();
        let b = prepare(Kind::Delta, &payload, &store, false).unwrap();
        let second = store
            .lock()
            .unwrap()
            .commit(a, &titles::Store::default())
            .unwrap();
        assert!(matches!(
            store.lock().unwrap().commit(b, &titles::Store::default()),
            Err(Fault::Baseline)
        ));
        assert_eq!(snapshot(&store, "one")["count"], 2);

        let legacy = ingest(
            &store,
            Kind::Snapshot { negotiate: false },
            json!({"id":"one","count":3}),
        )
        .unwrap();
        assert_eq!(legacy, json!({"ok":true,"deviceId":"one"}));
        assert!(matches!(
            ingest(
                &store,
                Kind::Delta,
                json!({
                    "deviceId":"one", "baseRevision": revision(&second), "patch": []
                })
            ),
            Err(Fault::Baseline)
        ));
        for id in 0..MAX_DEVICES {
            ingest(
                &store,
                Kind::Snapshot { negotiate: true },
                json!({"id": format!("new-{id}")}),
            )
            .unwrap();
        }
        let state = store.lock().unwrap();
        assert_eq!(state.entries.len(), MAX_DEVICES);
        assert!(state.entries.iter().all(|row| row.device.id() != "one"));
    }

    #[test]
    fn oversized_reconstruction_and_excessive_nesting_preserve_the_baseline() {
        let store = Mutex::new(Uploads::default());
        let first = ingest(
            &store,
            Kind::Snapshot { negotiate: true },
            json!({
                "deviceId":"one", "pad": "x".repeat(BODY_LIMIT / 2), "node": 1,
            }),
        )
        .unwrap();
        let patch =
            |patch| json!({"deviceId":"one", "baseRevision":revision(&first), "patch":patch});
        assert!(matches!(
            ingest(
                &store,
                Kind::Delta,
                patch(json!([
                    {"op":"add","path":"/other","value":"y".repeat(BODY_LIMIT / 2)}
                ]))
            ),
            Err(Fault::BodyTooLarge)
        ));
        let too_deep = (0..MAX_DEPTH).fold(json!(0), |value, _| json!([value]));
        assert!(matches!(
            ingest(
                &store,
                Kind::Delta,
                patch(json!([
                    {"op":"replace","path":"/node","value":too_deep}
                ]))
            ),
            Err(Fault::BadDelta)
        ));
        assert!(
            ingest(
                &store,
                Kind::Delta,
                patch(json!([
                    {"op":"replace","path":"/node","value":2}
                ]))
            )
            .is_ok()
        );
        assert_eq!(snapshot(&store, "one")["node"], 2);
    }

    #[test]
    fn reenable_by_delta_does_not_restore_hidden_projects() {
        let store = Mutex::new(Uploads::default());
        let accepted = ingest(&store, Kind::Snapshot { negotiate: true }, json!({
            "deviceId":"device",
            "projectsEnabled":false,
            "today":{"totalTokens":15,"projects":{"private":{"label":"Private","tokens":15}},
                "sessions":{"one":{"client":"codex","totalTokens":15,"projectLabel":"Private","projectId":"private"}}},
        })).unwrap();
        let prior = snapshot(&store, "device");
        assert!(!prior.to_string().contains("Private"));
        let change = json!({"deviceId":"device","baseRevision":revision(&accepted),"patch":[
            {"op":"replace","path":"/projectsEnabled","value":true}
        ]});
        ingest(&store, Kind::Delta, change).unwrap();
        let active = snapshot(&store, "device");
        assert_eq!(active["projectsEnabled"], true);
        assert_eq!(active["today"]["totalTokens"], 15);
        assert!(!active.to_string().contains("Private"));
    }
}
