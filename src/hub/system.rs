//! How busy the devices are, for as long as each of them says so. This is neither saved nor part
//! of what else the Hub tells, and it has no names of programs.

use super::{ServerState, authorized, reply, unauthorized};
use crate::system_monitor::Reading;
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::response::Response;
use http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BODY_BYTES: usize = 4096;
const BODY_TIMEOUT: Duration = Duration::from_secs(15);
const FRESH: Duration = Duration::from_secs(45);
/// Devices send less often once nobody asked for this long.
const WATCHED: Duration = Duration::from_secs(15);
const MOST_DEVICES: usize = 128;

#[derive(Default)]
struct Rows {
    /// What the devices sent belongs to the secret they sent it with.
    secret: Arc<[u8]>,
    rows: Vec<(String, Value, Instant)>,
    asked: Option<Instant>,
}

#[derive(Clone, Default)]
pub(super) struct Readings(Arc<Mutex<Rows>>);

impl Rows {
    fn follow(&mut self, secret: &Arc<[u8]>) {
        if *secret != self.secret {
            *self = Self {
                secret: Arc::clone(secret),
                ..Self::default()
            };
        }
    }

    /// Keeps a reading if it makes sense. The device that was heard last is the last one.
    fn put(&mut self, row: &Value, now: Instant) -> bool {
        let Some((device, reading)) = Reading::parse(row) else {
            return false;
        };
        // Nothing else that was sent along is passed on.
        let Some(row) = reading.shared(&device) else {
            return false;
        };
        self.rows.retain(|(known, _, _)| *known != device);
        if self.rows.len() >= MOST_DEVICES {
            self.rows.remove(0);
        }
        self.rows.push((device, row, now));
        true
    }

    fn watched(&self, now: Instant) -> bool {
        self.asked.is_some_and(|asked| now - asked < WATCHED)
    }

    fn list(&mut self, now: Instant) -> Vec<Value> {
        self.asked = Some(now);
        self.rows.retain(|(_, _, at)| now - *at < FRESH);
        let rows = self.rows.iter().map(|(_, row, at)| {
            let mut row = row.clone();
            row["ageMs"] = json!((now - *at).as_millis() as u64);
            row
        });
        rows.collect()
    }
}

pub(super) async fn get(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let secret = Arc::clone(&state.latest.borrow().secret);
    if !authorized(&headers, &secret) {
        return unauthorized();
    }
    let mut rows = state.systems.0.lock().expect("Readings");
    rows.follow(&secret);
    let devices = rows.list(Instant::now());
    reply(StatusCode::OK, json!({"devices": devices}))
}

pub(super) async fn put(State(state): State<ServerState>, request: Request) -> Response {
    if !authorized(request.headers(), &state.latest.borrow().secret) {
        return unauthorized();
    }
    let headers = request.headers().clone();
    let body = to_bytes(request.into_body(), BODY_BYTES);
    let body = match tokio::time::timeout(BODY_TIMEOUT, body).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => {
            let error = json!({"error": "payload_too_large"});
            return reply(StatusCode::PAYLOAD_TOO_LARGE, error);
        }
        Err(_) => {
            let error = json!({"error": "request_timeout"});
            return reply(StatusCode::REQUEST_TIMEOUT, error);
        }
    };
    // The secret may be another one by the time all of it arrived.
    let secret = Arc::clone(&state.latest.borrow().secret);
    if !authorized(&headers, &secret) {
        return unauthorized();
    }
    let row = serde_json::from_slice(&body).unwrap_or_default();
    let now = Instant::now();
    let mut rows = state.systems.0.lock().expect("Readings");
    rows.follow(&secret);
    if rows.put(&row, now) {
        let watched = rows.watched(now);
        reply(StatusCode::OK, json!({"ok": true, "watched": watched}))
    } else {
        reply(StatusCode::BAD_REQUEST, json!({"error": "invalid_reading"}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(device: &str) -> Value {
        json!({"deviceId": device, "cpu": 5, "ram": 1, "total": 2, "processes": ["secret.exe"]})
    }

    #[test]
    fn a_reading_is_there_for_45_seconds() {
        let mut rows = Rows::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(rows.put(&row("a"), at(0)) && !rows.watched(at(0)));
        assert!(!rows.put(&json!({"deviceId": "b"}), at(0)));
        assert!(rows.put(&row("b"), at(10)));
        let list = rows.list(at(20));
        let ages: Vec<_> = list.iter().map(|row| row["ageMs"].as_u64()).collect();
        assert_eq!(ages, [Some(20_000), Some(10_000)]);
        assert!(list[0].get("processes").is_none() && list[0]["gpu"].is_null());
        assert!(rows.watched(at(34)) && !rows.watched(at(35)));
        assert!(rows.put(&row("a"), at(30)));
        let names = |rows: &mut Rows, seconds| -> Vec<String> {
            let list = rows.list(at(seconds)).into_iter();
            list.map(|row| row["deviceId"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(names(&mut rows, 40), ["b", "a"]);
        assert_eq!(names(&mut rows, 60), ["a"]);
        // Another secret starts over.
        rows.follow(&Arc::from(*b"another"));
        assert!(names(&mut rows, 60).is_empty());
    }

    #[test]
    fn only_so_many_devices_are_kept() {
        let mut rows = Rows::default();
        let now = Instant::now();
        for device in 0..MOST_DEVICES + 2 {
            assert!(rows.put(&row(&device.to_string()), now));
        }
        let list = rows.list(now);
        assert_eq!(list.len(), MOST_DEVICES);
        assert_eq!(list[0]["deviceId"], "2");
    }
}
