use crate::history::History;
use crate::hub_stream::StreamUpdate;
use crate::hub_wire::{self, Published};
use crate::usage::{ModelReport, RecentModelReports, Snapshot};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio_stream::{StreamExt, wrappers::WatchStream};

mod uploads;

pub const DEFAULT_BIND: &str = "127.0.0.1:17324";
pub const SECRET_ENV: &str = "TOKEN_MONITOR_RUST_HUB_SECRET";
const MAX_SUBSCRIBERS: usize = 8;
const STALE_AFTER_MS: i64 = 10 * 60 * 1000;
const HEARTBEAT: Duration = Duration::from_secs(30);

pub struct HubSettings {
    bind: SocketAddrV4,
    secret: Vec<u8>,
}

impl HubSettings {
    pub fn new(address: &str, secret: String) -> io::Result<Self> {
        let bind: SocketAddrV4 = address.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "The Hub address must be an IPv4 address and port.",
            )
        })?;
        if !allowed_bind(*bind.ip()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Choose loopback, a private LAN address, or a Tailscale IPv4 address.",
            ));
        }
        if secret.is_empty() || secret.len() > 512 || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Set {SECRET_ENV} to a nonempty ASCII token without spaces."),
            ));
        }
        Ok(Self {
            bind,
            secret: secret.into_bytes(),
        })
    }
}

pub fn allowed_bind(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback() || ip.is_private() || (a == 100 && (64..128).contains(&b))
}

struct Observation {
    at: DateTime<Utc>,
    stale: bool,
    max_age_ms: i64,
    published: Published,
}

impl Observation {
    fn mark_stale(&mut self, stale: bool) {
        self.stale = stale;
        self.published.stats["staleAfterMs"] = self.max_age_ms.into();
        self.published.stats["devices"][0]["stale"] = stale.into();
        self.published.devices["devices"][0]["stale"] = stale.into();
    }

    fn expired(&self) -> bool {
        (Utc::now() - self.at).num_milliseconds() >= self.max_age_ms
    }
}

struct Frame {
    day: NaiveDate,
    observation: Observation,
    update: StreamUpdate,
}

#[derive(Clone, Default)]
struct LatestSnapshot {
    generation: u64,
    frame: Option<Arc<Frame>>,
    secret: Arc<[u8]>,
}

impl LatestSnapshot {
    fn current(&self) -> Option<&Arc<Frame>> {
        self.frame
            .as_ref()
            .filter(|frame| frame.day == Local::now().date_naive())
    }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.frame = None;
    }

    fn publish(&mut self, day: NaiveDate, observation: Observation) {
        if self.frame.as_ref().is_some_and(|frame| frame.day != day) {
            self.reset();
        }
        let previous = self
            .frame
            .as_ref()
            .map(|frame| (frame.update.revision, &frame.observation.published.stats));
        let update = StreamUpdate::new(&observation.published.stats, observation.at, previous);
        self.frame = Some(Arc::new(Frame {
            day,
            observation,
            update,
        }));
    }

    fn tick(&mut self, day: NaiveDate) -> bool {
        let Some(frame) = &self.frame else {
            return false;
        };
        if frame.day != day {
            self.reset();
            return true;
        }
        let previous = &frame.observation;
        if previous.stale || !previous.expired() {
            return false;
        }
        let mut observation = Observation {
            at: previous.at,
            stale: true,
            max_age_ms: previous.max_age_ms,
            published: previous.published.clone(),
        };
        observation.mark_stale(true);
        self.publish(day, observation);
        true
    }
}

async fn update_staleness(latest: watch::Sender<LatestSnapshot>) {
    let mut timer = tokio::time::interval(HEARTBEAT);
    loop {
        timer.tick().await;
        latest.send_if_modified(|state| state.tick(Local::now().date_naive()));
    }
}

#[derive(Clone)]
struct ServerState {
    latest: watch::Receiver<LatestSnapshot>,
    subscribers: Arc<Semaphore>,
    uploads: Arc<Mutex<uploads::Uploads>>,
    upload_slots: Arc<Semaphore>,
}

pub struct Hub {
    pub address: SocketAddr,
    latest: watch::Sender<LatestSnapshot>,
    uploads: Arc<Mutex<uploads::Uploads>>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
    max_age_ms: i64,
}

impl Hub {
    pub fn start(settings: HubSettings) -> io::Result<Self> {
        let listener = TcpListener::bind(settings.bind)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (latest, receiver) = watch::channel(LatestSnapshot {
            secret: settings.secret.into(),
            ..LatestSnapshot::default()
        });
        let aging = latest.clone();
        let (shutdown, stopping) = oneshot::channel();
        let uploads = Arc::new(Mutex::new(uploads::Uploads::default()));
        let router = routes(ServerState {
            latest: receiver,
            subscribers: Arc::new(Semaphore::new(MAX_SUBSCRIBERS)),
            uploads: Arc::clone(&uploads),
            upload_slots: uploads::slots(),
        });
        let worker = thread::Builder::new()
            .name("token-monitor-hub".into())
            .spawn(move || {
                runtime.block_on(async move {
                    if let Ok(listener) = tokio::net::TcpListener::from_std(listener) {
                        tokio::select! {
                            _ = axum::serve(listener, router) => {},
                            _ = stopping => {},
                            _ = update_staleness(aging) => {},
                        }
                    }
                });
            })?;
        Ok(Self {
            address,
            latest,
            uploads,
            shutdown: Some(shutdown),
            worker: Some(worker),
            max_age_ms: STALE_AFTER_MS,
        })
    }

    pub fn set_collection_interval(&mut self, interval: Duration) {
        // Give the next collection time to finish before marking a healthy source stale.
        self.max_age_ms = STALE_AFTER_MS.max(interval.as_millis() as i64 + 60_000);
    }

    pub fn publish(
        &self,
        snapshot: &Snapshot,
        observed: DateTime<Utc>,
        history: Option<&History>,
        lifetime: Option<&ModelReport>,
        recent: Option<&RecentModelReports>,
        stale: bool,
    ) {
        if snapshot.day != Local::now().date_naive() {
            return;
        }
        let mut observation = Observation {
            at: observed,
            stale,
            max_age_ms: self.max_age_ms,
            published: hub_wire::snapshot(snapshot, history, lifetime, recent, observed),
        };
        observation.mark_stale(stale || observation.expired());
        self.latest
            .send_modify(|latest| latest.publish(snapshot.day, observation));
    }

    pub fn reset(&self) {
        self.latest.send_modify(LatestSnapshot::reset);
    }

    pub fn replace_secret(&self, secret: String) {
        self.latest.send_modify(|latest| {
            latest.secret = secret.into_bytes().into();
            latest.generation = latest.generation.wrapping_add(1);
            self.uploads
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clear();
        });
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn routes(state: ServerState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/ingest", post(uploads::full))
        .route("/api/ingest/delta", post(uploads::delta))
        .route("/api/stats", get(snapshot))
        .route("/api/devices", get(snapshot))
        .route("/api/history", get(snapshot))
        .route("/api/subscriptions", get(snapshot))
        .route("/api/stats/stream", get(stream))
        .with_state(state)
}

fn authorized(headers: &HeaderMap, secret: &[u8]) -> bool {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next().and_then(|header| header.to_str().ok());
    if values.next().is_some() {
        return false;
    }
    value
        .and_then(|value| value.split_once(' '))
        .is_some_and(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer") && bool::from(token.as_bytes().ct_eq(secret))
        })
}

fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn reply(status: StatusCode, body: Value) -> Response {
    no_store((status, Json(body)).into_response())
}

fn unauthorized() -> Response {
    let mut response = reply(StatusCode::UNAUTHORIZED, json!({"error": "unauthorized"}));
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

fn unavailable() -> Response {
    reply(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error": "collecting_usage"}),
    )
}

async fn health(State(state): State<ServerState>) -> Response {
    reply(
        StatusCode::OK,
        json!({
            "ok": true,
            "role": "hub",
            "runtime": "rust-hub",
            "version": 1,
            "secretRequired": true,
            "deviceCount": usize::from(state.latest.borrow().current().is_some()),
            "now": Utc::now(),
        }),
    )
}

async fn snapshot(State(state): State<ServerState>, headers: HeaderMap, uri: Uri) -> Response {
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let Some(frame) = latest.current().cloned() else {
        return unavailable();
    };
    drop(latest);
    let published = &frame.observation.published;
    let body = match uri.path() {
        "/api/stats" => &published.stats,
        "/api/devices" => &published.devices,
        "/api/history" => &published.history,
        "/api/subscriptions" => &published.subscriptions,
        _ => return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
    };
    no_store(Json(body).into_response())
}

async fn stream(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let generation = {
        let latest = state.latest.borrow();
        if !authorized(&headers, &latest.secret) {
            return unauthorized();
        }
        if latest.current().is_none() {
            return unavailable();
        }
        latest.generation
    };
    let Ok(permit) = state.subscribers.try_acquire_owned() else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "too_many_streams"}),
        );
    };
    let v4 = headers.get("x-token-monitor-stream") == Some(&HeaderValue::from_static("4"));
    let mut previous_revision = None;
    // Only the newest published snapshot is retained for a slow receiver. A
    // calendar reset and pairing-secret rotation both end existing streams.
    let events = WatchStream::new(state.latest)
        .take_while(move |latest| latest.generation == generation && latest.current().is_some())
        .filter_map(move |latest| {
            let _permit = &permit;
            let frame = latest.frame?;
            let (name, data) = frame.update.event(v4, previous_revision);
            previous_revision = Some(frame.update.revision);
            Some(Ok::<_, Infallible>(Event::default().event(name).data(data)))
        });
    no_store(
        Sse::new(events)
            .keep_alive(KeepAlive::new().interval(HEARTBEAT).text("hb"))
            .into_response(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Tokens, Tool};
    use chrono::TimeDelta;
    use std::collections::BTreeMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;

    const SECRET: &str = "test-hub-token";

    fn request(hub: &Hub, method: &str, path: &str, auth: &str) -> TcpStream {
        let mut socket = TcpStream::connect(hub.address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(
            socket,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{auth}\r\n"
        )
        .unwrap();
        socket
    }

    fn response(hub: &Hub, method: &str, path: &str, auth: &str) -> String {
        let mut text = String::new();
        request(hub, method, path, auth)
            .read_to_string(&mut text)
            .unwrap();
        text
    }

    fn read_event(stream: &mut BufReader<TcpStream>, name: &str) -> Value {
        loop {
            let mut line = String::new();
            assert_ne!(stream.read_line(&mut line).unwrap(), 0);
            if let Some(actual) = line.trim_end().strip_prefix("event: ") {
                assert_eq!(actual, name);
                line.clear();
                assert_ne!(stream.read_line(&mut line).unwrap(), 0);
                return serde_json::from_str(line.strip_prefix("data: ").unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn hub_requires_a_private_bind_and_a_secret() {
        assert!(HubSettings::new("0.0.0.0:17324", SECRET.into()).is_err());
        assert!(HubSettings::new("1.1.1.1:17324", SECRET.into()).is_err());
        assert!(HubSettings::new(DEFAULT_BIND, "a b".into()).is_err());
        assert!(HubSettings::new("100.64.1.5:17324", SECRET.into()).is_ok());
    }

    #[test]
    fn authenticated_snapshot_is_read_only_and_stream_recovers() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let health = response(&hub, "GET", "/api/health", "");
        assert!(health.starts_with("HTTP/1.1 200") && health.contains("\"role\":\"hub\""));
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        for path in [
            "/api/stats",
            "/api/devices",
            "/api/history",
            "/api/subscriptions",
            "/api/stats/stream",
        ] {
            assert!(response(&hub, "GET", path, "").starts_with("HTTP/1.1 401"));
            assert!(
                response(&hub, "GET", path, "Authorization: Bearer wrong\r\n")
                    .starts_with("HTTP/1.1 401")
            );
        }
        assert!(response(&hub, "POST", "/api/stats", &auth).starts_with("HTTP/1.1 405"));
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 200"));
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        assert!(
            read_event(&mut stream, "snapshot")
                .get("revision")
                .is_none()
        );
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        read_event(&mut stream, "stats");
        hub.reset();
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        let mut remaining = String::new();
        stream.read_to_string(&mut remaining).unwrap();
        assert!(!remaining.contains("event: stats"));
        let mut reconnected = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        read_event(&mut reconnected, "snapshot");
    }

    #[test]
    fn rotation_closes_old_streams_and_keeps_the_snapshot_for_new_pairings() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        read_event(&mut stream, "snapshot");

        let replacement = "new-test-secret";
        hub.replace_secret(replacement.into());
        let mut remaining = String::new();
        stream.read_to_string(&mut remaining).unwrap();
        assert!(!remaining.contains("event:"));
        for path in ["/api/stats", "/api/stats/stream"] {
            assert!(response(&hub, "GET", path, &auth).starts_with("HTTP/1.1 401"));
        }
        let new_auth = format!("Authorization: Bearer {replacement}\r\n");
        assert!(response(&hub, "GET", "/api/stats", &new_auth).starts_with("HTTP/1.1 200"));
        let mut current = BufReader::new(request(&hub, "GET", "/api/stats/stream", &new_auth));
        read_event(&mut current, "snapshot");
    }

    #[test]
    fn v4_reconnects_with_current_usage_and_clock_updates_follow_the_same_chain() {
        let auth = format!("Authorization: Bearer {SECRET}\r\nX-Token-Monitor-Stream: 4\r\n");
        let settings = || HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let hub = Hub::start(settings()).unwrap();
        let observed = Utc::now();
        let mut snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 46,
            tools: BTreeMap::from([(
                Tool::Codex,
                Tokens {
                    input: 46,
                    ..Tokens::default()
                },
            )]),
            sessions: vec![],
        };
        let connect = |hub: &Hub| BufReader::new(request(hub, "GET", "/api/stats/stream", &auth));
        hub.publish(&snapshot, observed, None, None, None, false);
        let mut stream = connect(&hub);
        let first = read_event(&mut stream, "snapshot");
        assert_eq!(first["stats"]["periods"]["today"]["totalTokens"], 46);
        hub.publish(
            &snapshot,
            observed + TimeDelta::seconds(1),
            None,
            None,
            None,
            false,
        );
        let clocks = read_event(&mut stream, "freshness");
        assert_eq!(clocks["baseRevision"], first["revision"]);
        assert_eq!(clocks["stats"]["devices"][0]["deviceId"], "rust-desktop");
        assert!(clocks["stats"].get("periods").is_none());

        snapshot.total = 100;
        snapshot.tools.get_mut(&Tool::Codex).unwrap().input = 100;
        hub.publish(
            &snapshot,
            observed + TimeDelta::seconds(2),
            None,
            None,
            None,
            false,
        );
        let delta = read_event(&mut stream, "delta");
        assert_eq!(delta["baseRevision"], clocks["revision"]);
        assert_eq!(
            delta["revision"].as_u64().unwrap(),
            clocks["revision"].as_u64().unwrap() + 1
        );
        assert!(delta["patch"].as_array().unwrap().contains(&json!({
            "op": "replace", "path": "/periods/today/totalTokens", "value": 100
        })));
        drop(stream);

        snapshot.total = 150;
        snapshot.tools.get_mut(&Tool::Codex).unwrap().input = 150;
        hub.publish(
            &snapshot,
            observed + TimeDelta::seconds(3),
            None,
            None,
            None,
            false,
        );
        let mut stream = connect(&hub);
        let recovered = read_event(&mut stream, "snapshot");
        assert_eq!(recovered["stats"]["periods"]["today"]["totalTokens"], 150);
        assert_eq!(
            recovered["revision"].as_u64().unwrap(),
            delta["revision"].as_u64().unwrap() + 1
        );
        drop(hub);
        let mut remaining = String::new();
        stream.read_to_string(&mut remaining).unwrap();
        assert!(!remaining.contains("event:"));

        let restarted = Hub::start(settings()).unwrap();
        restarted.publish(&snapshot, observed, None, None, None, false);
        let first_after_restart = read_event(&mut connect(&restarted), "snapshot");
        assert_eq!(first_after_restart["revision"], first["revision"]);
        assert_eq!(
            first_after_restart["stats"]["periods"]["today"]["totalTokens"],
            150
        );
    }

    #[test]
    fn serves_stale_usage_without_renaming_yesterday_to_today() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        let observed = Utc::now();
        hub.publish(&snapshot, observed, None, None, None, true);
        for path in ["/api/stats", "/api/devices"] {
            assert!(response(&hub, "GET", path, &auth).contains("\"stale\":true"));
        }
        assert_eq!(
            hub.latest.borrow().current().unwrap().observation.at,
            observed
        );
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        assert!(response(&hub, "GET", "/api/stats", &auth).contains("\"stale\":false"));
        hub.latest.send_modify(|latest| {
            assert!(latest.tick(snapshot.day.succ_opt().unwrap()));
        });
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        assert!(response(&hub, "GET", "/api/stats/stream", &auth).starts_with("HTTP/1.1 503"));
    }

    #[test]
    fn longer_collection_intervals_extend_hub_freshness() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let mut hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        let observed = Utc::now() - chrono::TimeDelta::minutes(20);
        hub.set_collection_interval(Duration::from_secs(30 * 60));
        hub.publish(&snapshot, observed, None, None, None, false);
        let stats = response(&hub, "GET", "/api/stats", &auth);
        assert!(stats.contains("\"staleAfterMs\":1860000"));
        assert!(stats.contains("\"stale\":false"));
        hub.set_collection_interval(Duration::from_secs(5 * 60));
        hub.publish(&snapshot, observed, None, None, None, false);
        let stats = response(&hub, "GET", "/api/stats", &auth);
        assert!(stats.contains("\"staleAfterMs\":600000"));
        assert!(stats.contains("\"stale\":true"));
    }
}
