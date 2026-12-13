use crate::hub::DeviceSummary;
use crate::hub::history::RangeHistory;
use chrono::Utc;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, mpsc as results};
use std::thread;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, timeout_at};

const INITIAL_WAIT: Duration = Duration::from_secs(15);
const IDLE_WAIT: Duration = Duration::from_secs(75);
const RETRY_START: Duration = Duration::from_millis(500);
const RETRY_MAX: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_HISTORY: usize = 24 * 1024 * 1024;

pub struct Endpoint {
    stream: Url,
    authorization: HeaderValue,
}

impl Endpoint {
    fn resource(&self, parts: &[&str]) -> Url {
        let mut url = self.stream.clone();
        url.path_segments_mut()
            .expect("a validated HTTP endpoint has a path")
            .pop()
            .pop()
            .extend(parts.iter().copied());
        url
    }

    pub fn address(address: &str) -> Result<Url, &'static str> {
        let address = address.trim();
        if address.len() > 2048 {
            return Err("The Hub address is too long.");
        }
        let mut stream = Url::parse(address).map_err(|_| "Enter the Hub HTTP or HTTPS address.")?;
        if stream.host().is_none()
            || !stream.username().is_empty()
            || stream.password().is_some()
            || stream.query().is_some()
            || stream.fragment().is_some()
            || stream.port() == Some(0)
        {
            return Err("Enter a Hub address without credentials, a query, or a fragment.");
        }
        match stream.scheme() {
            "https" => (),
            "http" if private_http(&stream) => (),
            "http" => {
                return Err("Use HTTPS or a private, loopback, or Tailscale address for HTTP.");
            }
            _ => return Err("Enter the Hub HTTP or HTTPS address."),
        }
        if stream.scheme() == "http" && stream.host_str() == Some("localhost") {
            stream
                .set_host(Some("127.0.0.1"))
                .map_err(|_| "Enter the Hub HTTP or HTTPS address.")?;
        }
        Ok(stream)
    }

    pub fn new(address: &str, secret: &str) -> Result<Self, &'static str> {
        let mut stream = Self::address(address)?;
        if secret.is_empty() || secret.len() > 512 || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("Enter the Hub secret as a token without spaces.");
        }
        stream
            .path_segments_mut()
            .map_err(|_| "Enter the Hub HTTP or HTTPS address.")?
            .pop_if_empty()
            .extend(["api", "stats", "stream"]);
        let mut authorization = HeaderValue::from_str(&format!("Bearer {secret}"))
            .map_err(|_| "Enter the Hub secret as a token without spaces.")?;
        authorization.set_sensitive(true);
        Ok(Self {
            stream,
            authorization,
        })
    }
}

fn private_http(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    host == "localhost"
        || host.parse::<Ipv4Addr>().is_ok_and(crate::hub::allowed_bind)
        || host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .and_then(|host| host.parse::<Ipv6Addr>().ok())
            .is_some_and(|ip| ip.is_loopback())
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Status {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Unauthorized,
    Rejected,
}

impl Status {
    pub fn code(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Unauthorized => "unauthorized",
            Self::Rejected => "rejected",
        }
    }

    pub fn finished(self) -> bool {
        matches!(self, Self::Unauthorized | Self::Rejected)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub status: Status,
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub today: Option<u64>,
    pub devices: Arc<[DeviceSummary]>,
    pub history_revision: Arc<str>,
}

pub(crate) type HistoryReply = (Arc<str>, Result<RangeHistory, &'static str>);

pub struct Connection {
    updates: watch::Receiver<State>,
    removals: mpsc::Sender<String>,
    results: results::Receiver<Result<(), &'static str>>,
    history_requests: mpsc::Sender<Arc<str>>,
    history_replies: results::Receiver<HistoryReply>,
    _cancel: oneshot::Sender<()>,
}

impl Connection {
    pub fn start(settings: Endpoint, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (send, updates) = watch::channel(State {
            status: Status::Connecting,
            snapshot: None,
        });
        let (cancel, cancelled) = oneshot::channel();
        let (removals, commands) = mpsc::channel(1);
        let (reply, results) = results::channel();
        let (history_requests, requested) = mpsc::channel(1);
        let (respond, history_replies) = results::channel();
        thread::Builder::new()
            .name("token-monitor-hub-client".to_owned())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    report(&send, Status::Rejected, None, &wake);
                    return;
                };
                runtime.block_on(async {
                    tokio::select! {
                        _ = cancelled => (),
                        _ = run(settings, send, wake, (commands, reply), (requested, respond)) => (),
                    }
                });
            })?;
        Ok(Self {
            updates,
            removals,
            results,
            history_requests,
            history_replies,
            _cancel: cancel,
        })
    }

    pub fn state(&mut self) -> State {
        self.updates.borrow_and_update().clone()
    }

    pub fn remove(&self, id: String) -> bool {
        self.removals.try_send(id).is_ok()
    }

    pub fn removal_result(&self) -> Option<Result<(), &'static str>> {
        self.results.try_recv().ok()
    }

    pub(crate) fn fetch_history(&self, revision: Arc<str>) -> bool {
        self.history_requests.try_send(revision).is_ok()
    }

    pub(crate) fn history_reply(&self) -> Option<HistoryReply> {
        self.history_replies.try_recv().ok()
    }
}

fn report(
    send: &watch::Sender<State>,
    status: Status,
    snapshot: Option<Snapshot>,
    wake: &impl Fn(),
) {
    let state = State { status, snapshot };
    if send.send_if_modified(|latest| {
        if *latest == state {
            return false;
        }
        *latest = state;
        true
    }) {
        wake();
    }
}

async fn run(
    settings: Endpoint,
    send: watch::Sender<State>,
    wake: impl Fn(),
    removal: (
        mpsc::Receiver<String>,
        results::Sender<Result<(), &'static str>>,
    ),
    history: (mpsc::Receiver<Arc<str>>, results::Sender<HistoryReply>),
) {
    let Ok(client) = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(IDLE_WAIT)
        .build()
    else {
        report(&send, Status::Rejected, None, &wake);
        return;
    };
    tokio::select! {
        _ = connect(&client, &settings, &send, &wake) => (),
        _ = remove_devices(&client, &settings, removal.0, removal.1, &wake) => (),
        _ = receive_history(&client, &settings, history.0, history.1, &wake) => (),
    }
}

async fn remove_devices(
    client: &Client,
    endpoint: &Endpoint,
    mut commands: mpsc::Receiver<String>,
    replies: results::Sender<Result<(), &'static str>>,
    wake: &impl Fn(),
) {
    while let Some(id) = commands.recv().await {
        let result = client
            .delete(endpoint.resource(&["devices", &id]))
            .header(AUTHORIZATION, endpoint.authorization.clone())
            .timeout(INITIAL_WAIT)
            .send()
            .await
            .ok()
            .filter(|response| response.status() == StatusCode::OK)
            .map_or(Err("The Hub did not remove the device."), |_| Ok(()));
        if replies.send(result).is_err() {
            return;
        }
        wake();
    }
}

async fn receive_history(
    client: &Client,
    endpoint: &Endpoint,
    mut requests: mpsc::Receiver<Arc<str>>,
    replies: results::Sender<HistoryReply>,
    wake: &impl Fn(),
) {
    while let Some(revision) = requests.recv().await {
        let result = load_history(client, endpoint).await;
        if replies.send((revision, result)).is_err() {
            return;
        }
        wake();
    }
}

async fn load_history(client: &Client, endpoint: &Endpoint) -> Result<RangeHistory, &'static str> {
    let unavailable = "The Hub did not provide history.";
    let mut response = client
        .get(endpoint.resource(&["history"]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .timeout(INITIAL_WAIT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| unavailable)?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| unavailable)? {
        if body.len() + chunk.len() > MAX_HISTORY {
            return Err("The Hub history response was too large.");
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| "The Hub history response was invalid.")
}

async fn connect(
    client: &Client,
    settings: &Endpoint,
    send: &watch::Sender<State>,
    wake: &impl Fn(),
) {
    let mut retry = RETRY_START;
    let mut last = None;
    loop {
        let failure = read_stream(client, settings, |snapshot| {
            last = Some(snapshot.clone());
            retry = RETRY_START;
            report(send, Status::Connected, Some(snapshot), wake);
        })
        .await;
        if failure.finished() {
            report(send, failure, None, wake);
            return;
        }
        report(send, Status::Reconnecting, last.clone(), wake);
        sleep(retry).await;
        retry = (retry * 2).min(RETRY_MAX);
    }
}

async fn read_stream(
    client: &Client,
    endpoint: &Endpoint,
    mut update: impl FnMut(Snapshot),
) -> Status {
    let deadline = Instant::now() + INITIAL_WAIT;
    let request = client
        .get(endpoint.stream.clone())
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "text/event-stream");
    let Ok(Ok(mut response)) = timeout_at(deadline, request.send()).await else {
        return Status::Reconnecting;
    };
    let status = response.status();
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Status::Unauthorized;
    }
    if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
        return Status::Reconnecting;
    }
    let event_stream = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|header| header.to_str().ok())
        .is_some_and(|header| {
            header
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("text/event-stream")
        });
    if status != StatusCode::OK || !event_stream {
        return Status::Rejected;
    }

    let mut events = Events::default();
    let mut ready = false;
    loop {
        let chunk = if ready {
            response.chunk().await
        } else {
            let Ok(chunk) = timeout_at(deadline, response.chunk()).await else {
                return Status::Reconnecting;
            };
            chunk
        };
        let Ok(Some(chunk)) = chunk else {
            return Status::Reconnecting;
        };
        if events
            .push(&chunk, |snapshot| {
                ready = true;
                update(snapshot);
            })
            .is_err()
        {
            return Status::Reconnecting;
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    stats: Stats,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stats {
    devices: Value,
    periods: Option<Periods>,
    #[serde(default)]
    history_revision: String,
    #[serde(default)]
    history_preview: Value,
}

#[derive(Deserialize)]
struct Periods {
    today: Option<Today>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Today {
    total_tokens: Option<u64>,
}

#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
    is_stats: bool,
    after_cr: bool,
    started: bool,
    frame_size: usize,
}

impl Events {
    fn push(&mut self, mut bytes: &[u8], mut snapshot: impl FnMut(Snapshot)) -> Result<(), ()> {
        while !bytes.is_empty() {
            if std::mem::take(&mut self.after_cr) && bytes[0] == b'\n' {
                bytes = &bytes[1..];
                continue;
            }
            let newline = bytes.iter().position(|byte| matches!(byte, b'\n' | b'\r'));
            let count = newline.map_or(bytes.len(), |index| index + 1);
            self.frame_size += count;
            if self.frame_size > MAX_FRAME {
                return Err(());
            }
            let Some(newline) = newline else {
                self.line.extend_from_slice(bytes);
                break;
            };
            if self.line.is_empty() {
                self.read_line(&bytes[..newline], &mut snapshot)?;
            } else {
                let mut line = std::mem::take(&mut self.line);
                line.extend_from_slice(&bytes[..newline]);
                self.read_line(&line, &mut snapshot)?;
                line.clear();
                self.line = line;
            }
            self.after_cr = bytes[newline] == b'\r';
            bytes = &bytes[count..];
        }
        Ok(())
    }

    fn read_line(
        &mut self,
        mut line: &[u8],
        snapshot: &mut impl FnMut(Snapshot),
    ) -> Result<(), ()> {
        if !std::mem::replace(&mut self.started, true) {
            line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        }
        if line.is_empty() {
            if self.is_stats && !self.data.is_empty() {
                let report: Envelope = serde_json::from_slice(&self.data).map_err(|_| ())?;
                if report.kind != "stats" || !report.stats.devices.is_array() {
                    return Err(());
                }
                let history_revision = if report.stats.history_revision.is_empty() {
                    let mut hash = DefaultHasher::new();
                    report.stats.history_preview.hash(&mut hash);
                    report.stats.devices.hash(&mut hash);
                    format!("{:016x}", hash.finish())
                } else {
                    report.stats.history_revision
                };
                snapshot(Snapshot {
                    today: report
                        .stats
                        .periods
                        .and_then(|periods| periods.today)
                        .and_then(|today| today.total_tokens),
                    devices: DeviceSummary::read(&report.stats.devices, Utc::now()).into(),
                    history_revision: history_revision.into(),
                });
            }
            self.frame_size = 0;
            self.data.clear();
            self.is_stats = false;
            return Ok(());
        }
        let Some(colon) = line.iter().position(|&byte| byte == b':') else {
            if line == b"event" {
                self.is_stats = false;
            }
            return Ok(());
        };
        let value = &line[colon + 1..];
        let value = value.strip_prefix(b" ").unwrap_or(value);
        match &line[..colon] {
            b"event" => self.is_stats = matches!(value, b"snapshot" | b"stats"),
            b"data" => {
                self.data.extend_from_slice(value);
                self.data.push(b'\n');
            }
            _ => (),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn sends_credentials_only_to_the_explicit_hub_address() {
        for invalid in [
            "http://token-monitor.example",
            "http://203.0.113.10",
            "http://127.0.0.1:0",
            "https://user:secret@token-monitor.example",
            "https://token-monitor.example/hub?token=secret",
            "https://token-monitor.example/hub#secret",
            "file:///C:/token-monitor",
        ] {
            assert!(
                Endpoint::new(invalid, "generated-secret").is_err(),
                "{invalid}"
            );
        }
        assert!(Endpoint::new("http://127.0.0.1", "with spaces").is_err());
        assert!(Endpoint::new("http://100.64.1.5:17324", "generated-secret").is_ok());
        assert!(Endpoint::new("http://[::1]:17324", "generated-secret").is_ok());
        let loopback = Endpoint::new("http://localhost:17324", "generated-secret").unwrap();
        assert_eq!(
            loopback.stream.as_str(),
            "http://127.0.0.1:17324/api/stats/stream"
        );
        let secure =
            Endpoint::new("https://token-monitor.example/hub/", "generated-secret").unwrap();
        assert_eq!(
            secure.stream.as_str(),
            "https://token-monitor.example/hub/api/stats/stream"
        );
        assert!(secure.authorization.is_sensitive());
    }

    #[test]
    fn accepts_split_full_frames_and_distinguishes_zero_from_unavailable() {
        let data = concat!(
            "\u{feff}event: snapshot\r\n",
            "data: {\"type\":\"stats\",\r\n",
            "data: \"stats\":{\"devices\":[],\"periods\":{}}}\r\n\r\n",
            ": heartbeat\n\n",
            "event: stats\r",
            "data: {\"type\":\"stats\",\"stats\":{\"devices\":[{\"deviceId\":\"one\",\"hostname\":\"Puṇe\"}],",
            "\"periods\":{\"today\":{\"totalTokens\":0}}}}\r\r",
        );
        let mut snapshots = Vec::new();
        let mut events = Events::default();
        for byte in data.bytes() {
            events
                .push(&[byte], |snapshot| snapshots.push(snapshot))
                .unwrap();
        }
        assert_eq!(snapshots.len(), 2);
        assert_eq!(snapshots[0].today, None);
        assert!(snapshots[0].devices.is_empty());
        assert_eq!(snapshots[1].today, Some(0));
        assert_eq!(snapshots[1].devices[0].name, "Puṇe");
    }

    #[test]
    fn refuses_oversized_and_invalid_stats_frames() {
        let mut events = Events {
            frame_size: MAX_FRAME,
            ..Events::default()
        };
        assert!(events.push(b"x", |_| unreachable!()).is_err());
        let mut events = Events::default();
        assert!(
            events
                .push(b"event: stats\ndata: {}\n\n", |_| unreachable!())
                .is_err()
        );
    }

    #[test]
    fn dropping_the_connection_closes_its_live_request() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                request.extend(byte);
                assert!(request.len() < 8192);
            }
            let request = String::from_utf8(request).unwrap().to_ascii_lowercase();
            assert!(request.starts_with("get /api/stats/stream http/1.1\r\n"));
            assert!(request.contains("\r\nauthorization: bearer test-secret\r\n"));
            socket.write_all(concat!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                "event: snapshot\ndata: {\"type\":\"stats\",\"stats\":{\"devices\":[]}}\n\n",
            ).as_bytes()).unwrap();
            let done = socket.read(&mut [0]);
            assert!(
                matches!(done, Ok(0))
                    || done.is_err_and(|error| error.kind() == io::ErrorKind::ConnectionReset)
            );
        });
        let endpoint = Endpoint::new(&format!("http://{address}"), "test-secret").unwrap();
        let mut connection = Connection::start(endpoint, || ()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while connection.state().status != Status::Connected {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        drop(connection);
        worker.join().unwrap();
    }
}
