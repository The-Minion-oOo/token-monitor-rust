use super::{ServerState, authorized, reply, unauthorized};
use axum::body::Bytes;
use axum::extract::{FromRequest, Query, Request, State};
use axum::response::Response;
use chrono::{Local, Utc};
use http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

const MAX_PAGES: usize = 32;
const MAX_PENDING: usize = 4;
const PAGE_BYTES: usize = 512 * 1024;
const STORE_BYTES: usize = 32 * 1024 * 1024;
const LEASE: Duration = Duration::from_secs(300);
const BODY_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) type Row = (String, Value);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageRequest {
    revision: String,
    page: usize,
    page_count: usize,
    rows: Option<Vec<Row>>,
    base_revision: Option<String>,
    changes: Option<Vec<Row>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageQuery {
    device_id: Option<String>,
    page: Option<String>,
    revision: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    BadPage,
    Conflict,
    Missing,
    TooLarge,
}

impl Fault {
    fn response(self) -> Response {
        let (status, error) = match self {
            Self::BadPage => (StatusCode::BAD_REQUEST, "project_page_rejected"),
            Self::Conflict => (StatusCode::CONFLICT, "project_page_rejected"),
            Self::Missing => (StatusCode::NOT_FOUND, "project_page_unavailable"),
            Self::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
        };
        reply(status, json!({"error":error}))
    }
}

pub(crate) fn valid_revision(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn safe_text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub(super) fn safe_project_row((key, value): &Row) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    safe_text(key, 1024)
        && !key.contains(['/', '\\'])
        && fields.iter().all(|(field, value)| match field.as_str() {
            "label" => value
                .as_str()
                .is_some_and(|label| safe_text(label, 1024) && !label.contains(['/', '\\'])),
            "tokens" | "totalTokens" | "unpricedTokens" => super::devices::count(value).is_some(),
            "costUsd" | "cost" => super::devices::cost(value).is_some(),
            "clients" | "models" => value.as_object().is_some_and(|counts| {
                counts.iter().all(|(key, value)| {
                    safe_text(key, 256) && super::devices::count(value).is_some()
                })
            }),
            _ => false,
        })
}

fn json_key_index(key: &str) -> Option<u32> {
    let index = key.parse::<u32>().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

fn write_string(value: &str, result: &mut String) {
    result.push_str(&serde_json::to_string(value).expect("JSON string serializes"));
}

fn write_js_json(value: &Value, result: &mut String) {
    match value {
        Value::Null => result.push_str("null"),
        Value::Bool(value) => result.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => {
            let number = value.as_f64().expect("finite JSON number");
            result.push_str(ryu_js::Buffer::new().format_finite(number));
        }
        Value::String(value) => write_string(value, result),
        Value::Array(values) => {
            result.push('[');
            for (index, item) in values.iter().enumerate() {
                if index != 0 {
                    result.push(',');
                }
                write_js_json(item, result);
            }
            result.push(']');
        }
        Value::Object(values) => {
            result.push('{');
            // JavaScript enumerates array-index keys ahead of its insertion-ordered keys.
            let mut entries: Vec<_> = values.iter().collect();
            entries.sort_by_key(|(key, _)| json_key_index(key).unwrap_or(u32::MAX));
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index != 0 {
                    result.push(',');
                }
                write_string(key, result);
                result.push(':');
                write_js_json(value, result);
            }
            result.push('}');
        }
    }
}

fn write_rows<'a>(rows: impl IntoIterator<Item = &'a Row>) -> String {
    let mut result = String::from("[");
    for (index, row) in rows.into_iter().enumerate() {
        if index != 0 {
            result.push(',');
        }
        write_row(row, &mut result);
    }
    result.push(']');
    result
}

fn write_row((key, value): &Row, result: &mut String) {
    result.push('[');
    write_string(key, result);
    result.push(',');
    write_js_json(value, result);
    result.push(']');
}

pub(crate) fn revision<'a>(rows: impl IntoIterator<Item = &'a Row>) -> String {
    let mut digest = Sha256::new();
    let mut buffer = String::new();
    digest.update(b"[");
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            digest.update(b",");
        }
        write_row(row, &mut buffer);
        digest.update(buffer.as_bytes());
        buffer.clear();
    }
    digest.update(b"]");
    format!("{:x}", digest.finalize())
}

struct Snapshot {
    revision: String,
    page_count: usize,
    pages: Vec<Vec<Row>>,
    bytes: usize,
}

struct Pending {
    snapshot: Snapshot,
    last_update: Instant,
}

#[derive(Default)]
pub(super) struct Store {
    published: BTreeMap<String, Snapshot>,
    pending: BTreeMap<String, Pending>,
}

impl Store {
    pub(super) fn discard(&mut self, id: &str) {
        self.published.remove(id);
        self.pending.remove(id);
    }

    pub(super) fn retain_claim(&mut self, id: &str, claim: Option<&str>) {
        if let Some(claim) = claim {
            if self
                .pending
                .get(id)
                .is_some_and(|staged| staged.snapshot.revision != claim)
            {
                self.pending.remove(id);
            }
        } else {
            self.discard(id);
        }
    }

    pub(super) fn readable_revision(&self, id: &str, claim: Option<&str>) -> Option<&str> {
        let snapshot = self.published.get(id)?;
        (Some(snapshot.revision.as_str()) == claim).then_some(snapshot.revision.as_str())
    }

    pub(super) fn get(
        &self,
        id: &str,
        claim: Option<&str>,
        query: PageQuery,
    ) -> Result<Value, Fault> {
        let snapshot = self
            .published
            .get(id)
            .filter(|snapshot| Some(snapshot.revision.as_str()) == claim)
            .ok_or(Fault::Missing)?;
        let Some(page) = query.page else {
            return Ok(json!({"revision":snapshot.revision,"pageCount":snapshot.page_count}));
        };
        if query.revision.as_deref() != Some(&snapshot.revision) {
            return Err(Fault::Conflict);
        }
        let index = page
            .parse::<usize>()
            .ok()
            .filter(|index| index.to_string() == page)
            .ok_or(Fault::Missing)?;
        let rows = snapshot.pages.get(index).ok_or(Fault::Missing)?;
        Ok(json!({"rows":rows}))
    }

    fn expand_delta(&self, id: &str, payload: &mut PageRequest) -> Result<(), Fault> {
        let Some(base) = payload.base_revision.take() else {
            return if payload.changes.is_none() {
                Ok(())
            } else {
                Err(Fault::BadPage)
            };
        };
        if payload.rows.is_some() {
            return Err(Fault::BadPage);
        }
        let prior = self
            .published
            .get(id)
            .filter(|snapshot| snapshot.revision == base)
            .and_then(|snapshot| snapshot.pages.get(payload.page))
            .ok_or(Fault::Conflict)?;
        let mut changes = BTreeMap::new();
        for (key, value) in payload.changes.take().ok_or(Fault::BadPage)? {
            if changes.insert(key, value).is_some() {
                return Err(Fault::BadPage);
            }
        }
        let rows = prior
            .iter()
            .map(|(key, prior)| {
                let value = changes.remove(key).unwrap_or_else(|| prior.clone());
                (key.clone(), value)
            })
            .collect();
        if !changes.is_empty() {
            return Err(Fault::Conflict);
        }
        payload.rows = Some(rows);
        Ok(())
    }

    pub(super) fn accept(
        &mut self,
        id: &str,
        claim: Option<&str>,
        mut payload: PageRequest,
        now: Instant,
    ) -> Result<(bool, bool), Fault> {
        if !valid_revision(&payload.revision)
            || !(1..=MAX_PAGES).contains(&payload.page_count)
            || payload.page >= payload.page_count
        {
            return Err(Fault::BadPage);
        }
        if Some(payload.revision.as_str()) != claim {
            return Err(Fault::Conflict);
        }
        self.expand_delta(id, &mut payload)?;
        let rows = payload.rows.ok_or(Fault::BadPage)?;
        if rows.is_empty()
            || !rows.iter().all(safe_project_row)
            || !rows
                .windows(2)
                .all(|pair| pair[0].0.encode_utf16().lt(pair[1].0.encode_utf16()))
        {
            return Err(Fault::BadPage);
        }
        let bytes = write_rows(&rows).len();
        if bytes > PAGE_BYTES {
            return Err(Fault::TooLarge);
        }
        if self.readable_revision(id, claim).is_some() {
            return Ok((true, false));
        }

        self.pending
            .retain(|_, stage| now.saturating_duration_since(stage.last_update) < LEASE);
        if payload.page == 0 {
            if !self.pending.contains_key(id) && self.pending.len() >= MAX_PENDING {
                return Err(Fault::Conflict);
            }
            self.pending.insert(
                id.to_owned(),
                Pending {
                    snapshot: Snapshot {
                        revision: payload.revision.clone(),
                        page_count: payload.page_count,
                        pages: Vec::new(),
                        bytes: 0,
                    },
                    last_update: now,
                },
            );
        }
        let footprint = self
            .pending
            .values()
            .map(|stage| stage.snapshot.bytes)
            .sum::<usize>();
        if footprint + bytes > STORE_BYTES {
            return Err(Fault::TooLarge);
        }
        let staged = self.pending.get_mut(id).ok_or(Fault::Conflict)?;
        let snapshot = &mut staged.snapshot;
        if snapshot.revision != payload.revision
            || snapshot.page_count != payload.page_count
            || snapshot.pages.len() != payload.page
        {
            return Err(Fault::Conflict);
        }
        if let Some((last, _)) = snapshot.pages.last().and_then(|rows| rows.last())
            && !last.encode_utf16().lt(rows[0].0.encode_utf16())
        {
            return Err(Fault::BadPage);
        }
        snapshot.pages.push(rows);
        snapshot.bytes += bytes;
        staged.last_update = now;
        if snapshot.pages.len() < snapshot.page_count {
            return Ok((false, false));
        }
        let snapshot = self.pending.remove(id).expect("staged page set").snapshot;
        let actual = revision(snapshot.pages.iter().flatten());
        if actual != snapshot.revision {
            return Err(Fault::BadPage);
        }
        let retained = self
            .published
            .iter()
            .filter(|(key, _)| key.as_str() != id)
            .map(|(_, snapshot)| snapshot.bytes)
            .sum::<usize>();
        if retained + snapshot.bytes > STORE_BYTES {
            return Err(Fault::TooLarge);
        }
        self.published.insert(id.to_owned(), snapshot);
        Ok((true, true))
    }
}

fn missing_device() -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error":"deviceId_required"}),
    )
}

pub(super) async fn get_pages(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(mut query): Query<PageQuery>,
) -> Response {
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let Some(id) = query.device_id.take().filter(|id| !id.is_empty()) else {
        return missing_device();
    };
    let uploads = state
        .uploads
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    match uploads.project_pages(&id, query) {
        Ok(out) => reply(StatusCode::OK, out),
        Err(fault) => fault.response(),
    }
}

pub(super) async fn put_page(
    State(state): State<ServerState>,
    Query(query): Query<PageQuery>,
    request: Request,
) -> Response {
    let credential = {
        let latest = state.latest.borrow();
        if !authorized(request.headers(), &latest.secret) {
            return unauthorized();
        }
        Arc::clone(&latest.secret)
    };
    let Some(id) = query.device_id.filter(|id| !id.is_empty()) else {
        return missing_device();
    };
    let Ok(permit) = state.upload_slots.clone().try_acquire_owned() else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"upload_busy"}),
        );
    };
    let body = match tokio::time::timeout(BODY_TIMEOUT, Bytes::from_request(request, &state)).await
    {
        Ok(Ok(body)) => body,
        Ok(Err(error)) => return reply(error.status(), json!({"error":"project_page_rejected"})),
        Err(_) => {
            return reply(
                StatusCode::REQUEST_TIMEOUT,
                json!({"error":"upload_timeout"}),
            );
        }
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let Ok(payload) = serde_json::from_slice(&body) else {
            return Fault::BadPage.response();
        };
        let mut outcome = None;
        state.latest.send_if_modified(|latest| {
            if !Arc::ptr_eq(&latest.secret, &credential) {
                return false;
            }
            let mut uploads = state
                .uploads
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            outcome = Some(uploads.accept_project_page(&id, payload));
            outcome
                .as_ref()
                .is_some_and(|value| value.as_ref().is_ok_and(|(_, changed)| *changed))
                && latest.refresh(Local::now().date_naive(), Utc::now(), &uploads)
        });
        match outcome {
            None => unauthorized(),
            Some(Ok((complete, _))) => reply(StatusCode::OK, json!({"complete":complete})),
            Some(Err(fault)) => fault.response(),
        }
    })
    .await;
    result.unwrap_or_else(|_| {
        reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"upload_busy"}),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_digest_matches_node_order_and_double_precision() {
        let rows: Vec<Row> = serde_json::from_str(
            r#"[
            ["atlas", {"label":"Atlas","tokens":22,"costUsd":0.10000000000000005,
              "clients":{"10":10,"2":2,"codex":10},"models":{"gpt":1e-7}}]
        ]"#,
        )
        .unwrap();
        assert_eq!(
            revision(&rows),
            "4c798813fccde87662f4c5ce9a3590c6c9e3e64334427c06914c1afcc460df85"
        );
    }

    #[test]
    fn a_wrong_digest_and_an_expired_stage_cannot_publish_project_pages() {
        let mut store = Store::default();
        let now = Instant::now();
        let rows = [
            ("atlas".to_owned(), json!({"label":"Atlas","tokens":10})),
            ("beta".to_owned(), json!({"label":"Beta","tokens":20})),
        ];
        let claim = revision(&rows);
        let request = |page: usize, row: Row| PageRequest {
            revision: claim.clone(),
            page,
            page_count: 2,
            rows: Some(vec![row]),
            base_revision: None,
            changes: None,
        };
        let upload =
            |store: &mut Store, request, at| store.accept("device", Some(&claim), request, at);
        assert_eq!(
            upload(&mut store, request(0, rows[0].clone()), now),
            Ok((false, false))
        );
        assert_eq!(
            upload(&mut store, request(1, rows[1].clone()), now + LEASE),
            Err(Fault::Conflict)
        );
        assert_eq!(
            upload(&mut store, request(0, rows[0].clone()), now + LEASE),
            Ok((false, false))
        );
        let wrong = ("beta".into(), json!({"label":"Beta","tokens":19}));
        assert_eq!(
            upload(&mut store, request(1, wrong), now + LEASE),
            Err(Fault::BadPage)
        );
        assert!(store.readable_revision("device", Some(&claim)).is_none());
        assert_eq!(
            upload(&mut store, request(0, rows[0].clone()), now + LEASE),
            Ok((false, false))
        );
        assert_eq!(
            upload(&mut store, request(1, rows[1].clone()), now + LEASE),
            Ok((true, true))
        );
        assert_eq!(
            store.readable_revision("device", Some(&claim)),
            Some(claim.as_str())
        );
    }
}
