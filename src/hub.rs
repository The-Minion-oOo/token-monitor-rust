use crate::history::History;
use crate::hub_wire::{self, Published};
use crate::usage::Snapshot;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router, routing::get};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::sync::{Semaphore, oneshot, watch};
use tokio_stream::{StreamExt, wrappers::WatchStream};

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

fn allowed_bind(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback() || ip.is_private() || (a == 100 && (64..128).contains(&b))
}

#[derive(Clone)]
struct Frame {
    day: NaiveDate,
    observed: DateTime<Utc>,
    stale: bool,
    published: Published,
    event: String,
}

impl Frame {
    fn set_stale(&mut self, stale: bool) {
        self.stale = stale;
        self.published.stats["staleAfterMs"] = STALE_AFTER_MS.into();
        self.published.stats["devices"][0]["stale"] = stale.into();
        self.published.devices["devices"][0]["stale"] = stale.into();
        self.event = json!({"type": "stats", "stats": &self.published.stats, "at": self.observed})
            .to_string();
    }
}

fn expired(observed: DateTime<Utc>) -> bool {
    (Utc::now() - observed).num_milliseconds() >= STALE_AFTER_MS
}

#[derive(Clone, Default)]
struct LatestSnapshot {
    generation: u64,
    frame: Option<Arc<Frame>>,
}

impl LatestSnapshot {
    fn current(&self) -> Option<&Arc<Frame>> {
        self.frame
            .as_ref()
            .filter(|frame| frame.day == Local::now().date_naive())
    }
}

async fn update_staleness(latest: watch::Sender<LatestSnapshot>) {
    let mut timer = tokio::time::interval(HEARTBEAT);
    loop {
        timer.tick().await;
        latest.send_if_modified(|state| {
            let Some(frame) = state.frame.as_mut() else {
                return false;
            };
            if frame.stale || !expired(frame.observed) {
                return false;
            }
            Arc::make_mut(frame).set_stale(true);
            true
        });
    }
}

#[derive(Clone)]
struct ServerState {
    secret: Arc<[u8]>,
    latest: watch::Receiver<LatestSnapshot>,
    subscribers: Arc<Semaphore>,
}

pub struct Hub {
    pub address: SocketAddr,
    latest: watch::Sender<LatestSnapshot>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Hub {
    pub fn start(settings: HubSettings) -> io::Result<Self> {
        let listener = TcpListener::bind(settings.bind)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (latest, receiver) = watch::channel(LatestSnapshot::default());
        let aging = latest.clone();
        let (shutdown, stopping) = oneshot::channel();
        let router = routes(ServerState {
            secret: settings.secret.into(),
            latest: receiver,
            subscribers: Arc::new(Semaphore::new(MAX_SUBSCRIBERS)),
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
            shutdown: Some(shutdown),
            worker: Some(worker),
        })
    }

    pub fn publish(
        &self,
        snapshot: &Snapshot,
        observed: DateTime<Utc>,
        history: Option<&History>,
        stale: bool,
    ) {
        if snapshot.day != Local::now().date_naive() {
            return;
        }
        let mut frame = Frame {
            day: snapshot.day,
            observed,
            stale,
            published: hub_wire::snapshot(snapshot, history, observed),
            event: String::new(),
        };
        frame.set_stale(stale || expired(observed));
        self.latest
            .send_modify(|latest| latest.frame = Some(Arc::new(frame)));
    }

    pub fn reset(&self) {
        self.latest.send_modify(|latest| {
            latest.generation = latest.generation.wrapping_add(1);
            latest.frame = None;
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
    if !authorized(&headers, &state.secret) {
        return unauthorized();
    }
    let Some(frame) = state.latest.borrow().current().cloned() else {
        return unavailable();
    };
    let body = match uri.path() {
        "/api/stats" => &frame.published.stats,
        "/api/devices" => &frame.published.devices,
        "/api/history" => &frame.published.history,
        "/api/subscriptions" => &frame.published.subscriptions,
        _ => return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
    };
    no_store(Json(body).into_response())
}

async fn stream(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state.secret) {
        return unauthorized();
    }
    let generation = {
        let latest = state.latest.borrow();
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
    let mut first = true;
    // Only the newest published snapshot is retained for a slow receiver. A
    // calendar reset ends existing streams until verified usage is available.
    let events = WatchStream::new(state.latest)
        .take_while(move |latest| latest.generation == generation && latest.current().is_some())
        .filter_map(move |latest| {
            let _permit = &permit;
            let frame = latest.frame?;
            let name = if std::mem::take(&mut first) {
                "snapshot"
            } else {
                "stats"
            };
            Some(Ok::<_, Infallible>(
                Event::default().event(name).data(&frame.event),
            ))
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

    fn read_event(stream: &mut BufReader<TcpStream>, name: &str) {
        loop {
            let mut line = String::new();
            assert_ne!(stream.read_line(&mut line).unwrap(), 0);
            if line.trim_end() == format!("event: {name}") {
                return;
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
        hub.publish(&snapshot, Utc::now(), None, false);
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
        read_event(&mut stream, "snapshot");
        hub.publish(&snapshot, Utc::now(), None, false);
        read_event(&mut stream, "stats");
        hub.reset();
        hub.publish(&snapshot, Utc::now(), None, false);
        let mut remaining = String::new();
        stream.read_to_string(&mut remaining).unwrap();
        assert!(!remaining.contains("event: stats"));
        let mut reconnected = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        read_event(&mut reconnected, "snapshot");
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
        hub.publish(&snapshot, observed, None, true);
        for path in ["/api/stats", "/api/devices"] {
            assert!(response(&hub, "GET", path, &auth).contains("\"stale\":true"));
        }
        assert_eq!(hub.latest.borrow().current().unwrap().observed, observed);
        hub.publish(&snapshot, Utc::now(), None, false);
        assert!(response(&hub, "GET", "/api/stats", &auth).contains("\"stale\":false"));
        hub.latest.send_modify(|latest| {
            Arc::make_mut(latest.frame.as_mut().unwrap()).day = snapshot.day.pred_opt().unwrap();
        });
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        assert!(response(&hub, "GET", "/api/stats/stream", &auth).starts_with("HTTP/1.1 503"));
    }
}
