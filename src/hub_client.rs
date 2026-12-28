use crate::hub::DeviceSummary;
pub(crate) use crate::hub::fixed_ranges::read::{NamedRange, SessionReport};
use crate::hub::history::{RangeHistory, dashboard::DeviceHistories};
use crate::hub::limits::SharedLimits;
use crate::hub::projects::ProjectReport;
use crate::hub::subscriptions::Exchange;
pub(crate) use crate::hub_endpoint::Endpoint;
use crate::hub_endpoint::read_json;
use chrono::{DateTime, Utc};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Client, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, mpsc as results};
use std::thread;
use std::time::Duration;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{Instant, sleep, timeout_at};

const INITIAL_WAIT: Duration = Duration::from_secs(15);
const IDLE_WAIT: Duration = Duration::from_secs(75);
const RETRY_START: Duration = Duration::from_millis(500);
const RETRY_MAX: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_HISTORY: usize = 24 * 1024 * 1024;
const PROJECT_WAIT: Duration = Duration::from_secs(45);

pub(crate) mod names;
mod offer;
pub(crate) use offer::{Offer, PriorDays, SessionSource, Sessions};
mod projects;
pub(crate) use projects::ProjectRange;
mod sender;
pub(crate) use sender::UploadStatus;
mod sessions;
pub(crate) use sessions::{SessionReply, SessionRequest};
mod shared_settings;
mod subscriptions;
pub(crate) mod titles;
pub(crate) mod work;
pub(crate) use shared_settings::{SettingsOutcome, SettingsReply, SettingsRequest};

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

/// Why the last attempt to read the Hub ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Refused,
    Timeout,
    Dns,
    Unreachable,
    Server(Option<u16>),
    Dropped,
    Network,
}

impl Failure {
    fn of(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::Timeout;
        }
        let mut source = std::error::Error::source(error);
        while let Some(cause) = source {
            if cause.to_string().starts_with("dns error") {
                return Self::Dns;
            }
            match cause.downcast_ref::<io::Error>().map(io::Error::kind) {
                Some(io::ErrorKind::ConnectionRefused) => return Self::Refused,
                Some(io::ErrorKind::TimedOut) => return Self::Timeout,
                Some(io::ErrorKind::HostUnreachable | io::ErrorKind::NetworkUnreachable) => {
                    return Self::Unreachable;
                }
                _ => source = cause.source(),
            }
        }
        Self::Network
    }

    pub fn text(self) -> String {
        match self {
            Self::Refused => "Connection refused: hub not running or wrong port",
            Self::Timeout => "Connection timed out: may be blocked by a firewall or unreachable",
            Self::Dns => "Host not found: the URL may be wrong",
            Self::Unreachable => "Network unreachable",
            Self::Server(Some(status)) => return format!("Hub returned an error ({status})"),
            Self::Server(None) => "Hub returned an error",
            Self::Dropped => "Connection dropped, reconnecting",
            Self::Network => "Connection failed",
        }
        .to_owned()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    pub status: Status,
    pub snapshot: Option<Snapshot>,
    pub failure: Option<Failure>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub today: Option<u64>,
    pub devices: Arc<[DeviceSummary]>,
    pub(crate) published_at: Option<DateTime<Utc>>,
    pub history_revision: Arc<str>,
    device_history_revision: Option<Arc<str>>,
    device_calendar: u64,
    pub project_revision: u64,
    pub settings_revisions: [Option<u64>; 3],
    /// The version of the shared list of subscriptions. An older Hub doesn't say.
    pub(crate) subscriptions_version: Option<Arc<str>>,
    pub(crate) connection_epoch: u64,
    session_revisions: Arc<BTreeMap<String, Arc<str>>>,
    pub(crate) limits: Arc<SharedLimits>,
}

impl Snapshot {
    pub(crate) fn dashboard_history_key(&self) -> Option<DeviceHistoryKey> {
        Some(DeviceHistoryKey {
            revision: self.device_history_revision.clone()?,
            epoch: self.connection_epoch,
            calendar: self.device_calendar,
        })
    }
    pub(crate) fn session_request(
        &self,
        device: &str,
        range: NamedRange,
        titles: Option<u64>,
        nonce: u64,
    ) -> Option<SessionRequest> {
        let summary = self.devices.iter().find(|summary| summary.id == device)?;
        Some(SessionRequest {
            nonce,
            device: device.to_owned(),
            revision: self.session_revisions.get(device)?.clone(),
            observed: summary.observed_at?,
            day: summary.observation_day?,
            projects: summary.shares_projects,
            range,
            titles,
        })
    }
}

pub(crate) type HistoryReply = (Arc<str>, Result<RangeHistory, &'static str>);
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DeviceHistoryKey {
    revision: Arc<str>,
    epoch: u64,
    calendar: u64,
}
pub(crate) type DeviceHistoryReply = (DeviceHistoryKey, Result<Arc<DeviceHistories>, &'static str>);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProjectRequest(pub u64, pub ProjectRange);
pub(crate) type ProjectReply = (ProjectRequest, Result<ProjectReport, &'static str>);
type Worker<Q, R> = (mpsc::Receiver<Q>, results::Sender<R>);

struct ReadWorkers {
    build: Worker<u64, (u64, crate::hub_build::Build)>,
    refresh: Arc<Notify>,
    history: Worker<Arc<str>, HistoryReply>,
    dashboard_history: Worker<DeviceHistoryKey, DeviceHistoryReply>,
    projects: Worker<ProjectRequest, ProjectReply>,
    session_requests: watch::Receiver<Option<SessionRequest>>,
    session_replies: results::Sender<SessionReply>,
    subscriptions: mpsc::Receiver<Exchange>,
}

struct SendWorker {
    offers: watch::Receiver<Option<Arc<Offer>>>,
    status: watch::Sender<UploadStatus>,
}

pub struct Connection {
    build_requests: mpsc::Sender<u64>,
    build_replies: results::Receiver<(u64, crate::hub_build::Build)>,
    updates: watch::Receiver<State>,
    refresh: Arc<Notify>,
    removals: mpsc::Sender<String>,
    results: results::Receiver<Result<(), &'static str>>,
    history_requests: mpsc::Sender<Arc<str>>,
    history_replies: results::Receiver<HistoryReply>,
    dashboard_history_requests: mpsc::Sender<DeviceHistoryKey>,
    dashboard_history_replies: results::Receiver<DeviceHistoryReply>,
    project_requests: mpsc::Sender<ProjectRequest>,
    project_replies: results::Receiver<ProjectReply>,
    session_requests: watch::Sender<Option<SessionRequest>>,
    session_replies: results::Receiver<SessionReply>,
    settings_requests: mpsc::Sender<SettingsRequest>,
    settings_replies: results::Receiver<SettingsReply>,
    subscriptions: mpsc::Sender<Exchange>,
    usage_offers: watch::Sender<Option<Arc<Offer>>>,
    upload_status: watch::Receiver<UploadStatus>,
    socket: Option<SocketAddr>,
    hub_name: String,
    _cancel: oneshot::Sender<()>,
}

impl Connection {
    pub fn start(settings: Endpoint, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (socket, hub_name) = (settings.socket(), settings.hub_name());
        let (send, updates) = watch::channel(State {
            status: Status::Connecting,
            ..State::default()
        });
        let refresh = Arc::new(Notify::new());
        let refreshed = Arc::clone(&refresh);
        let (cancel, cancelled) = oneshot::channel();
        let (build_requests, build_commands) = mpsc::channel(1);
        let (build_respond, build_replies) = results::channel();
        let (removals, commands) = mpsc::channel(1);
        let (reply, results) = results::channel();
        let (history_requests, requested) = mpsc::channel(1);
        let (respond, history_replies) = results::channel();
        let (dashboard_history_requests, dashboard_history_commands) = mpsc::channel(1);
        let (dashboard_history_respond, dashboard_history_replies) = results::channel();
        let (project_requests, project_commands) = mpsc::channel(1);
        let (project_respond, project_replies) = results::channel();
        let (session_requests, session_commands) = watch::channel(None);
        let (session_respond, session_replies) = results::channel();
        let (settings_requests, setting_commands) = mpsc::channel(1);
        let (setting_respond, settings_replies) = results::channel();
        let (subscriptions, exchanges) = mpsc::channel(1);
        let (usage_offers, offers) = watch::channel(None);
        let (upload_respond, upload_status) = watch::channel(UploadStatus::Idle);
        thread::Builder::new()
            .name("token-monitor-hub-client".to_owned())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    report(&send, Status::Rejected, None, None, &wake);
                    return;
                };
                runtime.block_on(async {
                    let reads = ReadWorkers {
                        build: (build_commands, build_respond),
                        refresh: refreshed,
                        history: (requested, respond),
                        dashboard_history: (dashboard_history_commands, dashboard_history_respond),
                        projects: (project_commands, project_respond),
                        session_requests: session_commands,
                        session_replies: session_respond,
                        subscriptions: exchanges,
                    };
                    tokio::select! {
                        _ = cancelled => (),
                        _ = run(settings, send, wake, (commands, reply), reads, (setting_commands, setting_respond), SendWorker { offers, status: upload_respond }) => (),
                    }
                });
            })?;
        Ok(Self {
            build_requests,
            build_replies,
            updates,
            refresh,
            removals,
            results,
            history_requests,
            history_replies,
            dashboard_history_requests,
            dashboard_history_replies,
            project_requests,
            project_replies,
            session_requests,
            session_replies,
            settings_requests,
            settings_replies,
            subscriptions,
            usage_offers,
            upload_status,
            socket,
            hub_name,
            _cancel: cancel,
        })
    }

    pub fn state(&mut self) -> State {
        self.updates.borrow_and_update().clone()
    }

    /// Asks for all the numbers again now, also while waiting to reconnect.
    pub fn refresh(&self) {
        self.refresh.notify_one();
    }

    pub(crate) fn check_build(&self, epoch: u64) -> bool {
        self.build_requests.try_send(epoch).is_ok()
    }

    pub(crate) fn build_reply(&self) -> Option<(u64, crate::hub_build::Build)> {
        self.build_replies.try_recv().ok()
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

    pub(crate) fn fetch_dashboard_history(&self, key: DeviceHistoryKey) -> bool {
        self.dashboard_history_requests.try_send(key).is_ok()
    }

    pub(crate) fn dashboard_history_reply(&self) -> Option<DeviceHistoryReply> {
        self.dashboard_history_replies.try_recv().ok()
    }

    pub(crate) fn fetch_projects(&self, request: ProjectRequest) -> bool {
        self.project_requests.try_send(request).is_ok()
    }

    pub(crate) fn project_reply(&self) -> Option<ProjectReply> {
        self.project_replies.try_recv().ok()
    }

    pub(crate) fn request_sessions(&self, request: Option<SessionRequest>) {
        self.session_requests.send_replace(request);
    }

    pub(crate) fn session_reply(&self) -> Option<SessionReply> {
        self.session_replies.try_recv().ok()
    }

    pub(crate) fn request_setting(&self, request: SettingsRequest) -> bool {
        self.settings_requests.try_send(request).is_ok()
    }

    pub(crate) fn setting_reply(&self) -> Option<SettingsReply> {
        self.settings_replies.try_recv().ok()
    }

    /// Reads or saves the shared list of subscriptions.
    pub(crate) fn exchange_subscriptions(&self, exchange: Exchange) -> bool {
        self.subscriptions.try_send(exchange).is_ok()
    }

    pub(crate) fn sends_to(&self, address: SocketAddr) -> bool {
        self.socket == Some(address)
    }

    pub(crate) fn hub_name(&self) -> &str {
        &self.hub_name
    }

    pub(crate) fn offer_usage(&self, offer: Option<Offer>) {
        self.usage_offers.send_if_modified(|last| {
            let changed = last.is_some() || offer.is_some();
            *last = offer.map(Arc::new);
            changed
        });
    }

    /// Whether the last offer has not reached the Hub yet.
    pub(crate) fn upload_waits(&self) -> bool {
        let offer = self.usage_offers.borrow();
        offer.as_ref().is_some_and(|offer| !offer.is_built())
            || matches!(
                *self.upload_status.borrow(),
                UploadStatus::Sending | UploadStatus::Waiting | UploadStatus::Rejected
            )
    }

    /// Whether the Hub has taken the last offer.
    pub(crate) fn upload_arrived(&self) -> bool {
        let offer = self.usage_offers.borrow();
        offer.as_ref().is_some_and(|offer| offer.has_arrived())
    }

    pub(crate) fn upload_status(&self) -> UploadStatus {
        self.upload_status.borrow().clone()
    }
}

/// Sends the usage of this computer to one Hub and reads nothing from it.
pub(crate) struct Producer {
    offers: watch::Sender<Option<Arc<Offer>>>,
    _cancel: oneshot::Sender<()>,
}

impl Producer {
    pub(crate) fn start(endpoint: Endpoint) -> io::Result<Self> {
        let (offers, taken) = watch::channel(None);
        let (cancel, cancelled) = oneshot::channel();
        thread::Builder::new()
            .name("token-monitor-own-usage".to_owned())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let client = crate::outbound::current()
                    .hub_client(&endpoint.stream)
                    .connect_timeout(Duration::from_secs(8))
                    .build();
                let (Ok(runtime), Ok(client)) = (runtime, client) else {
                    return;
                };
                let (uploads, requests) = watch::channel(None);
                let (status, _reader) = watch::channel(UploadStatus::Idle);
                runtime.block_on(async {
                    tokio::select! {
                        _ = cancelled => (),
                        _ = offer::build(taken, uploads) => (),
                        _ = sender::run(&client, &endpoint, requests, status, &|| ()) => (),
                    }
                });
            })?;
        Ok(Self {
            offers,
            _cancel: cancel,
        })
    }

    pub(crate) fn offer(&self, offer: Option<Offer>) {
        self.offers.send_replace(offer.map(Arc::new));
    }
}

fn report(
    send: &watch::Sender<State>,
    status: Status,
    snapshot: Option<Snapshot>,
    failure: Option<Failure>,
    wake: &impl Fn(),
) {
    let state = State {
        status,
        snapshot,
        failure,
    };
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
    removal: Worker<String, Result<(), &'static str>>,
    reads: ReadWorkers,
    shared: Worker<SettingsRequest, SettingsReply>,
    outbound: SendWorker,
) {
    let Ok(client) = crate::outbound::current()
        .hub_client(&settings.stream)
        .connect_timeout(Duration::from_secs(8))
        .read_timeout(IDLE_WAIT)
        .build()
    else {
        report(&send, Status::Rejected, None, None, &wake);
        return;
    };
    let (uploads, requests) = watch::channel(None);
    tokio::select! {
        _ = connect(&client, &settings, &send, &reads.refresh, &wake) => (),
        _ = remove_devices(&client, &settings, removal.0, removal.1, &wake) => (),
        _ = receive_reports(reads.build, &wake, async |epoch| {
            (epoch, check_build(&client, &settings).await.unwrap_or_else(crate::hub_build::Build::unavailable))
        }) => (),
        _ = receive_reports(reads.history, &wake, async |revision| {
            let result = get_json(&client, &settings, settings.resource(&["history"]), MAX_HISTORY).await;
            (revision, result)
        }) => (),
        _ = receive_reports(reads.dashboard_history, &wake, async |key: DeviceHistoryKey| {
            let result = dashboard_history(&client, &settings, &key).await;
            (key, result)
        }) => (),
        _ = receive_reports(reads.projects, &wake, async |request: ProjectRequest| {
            let result = tokio::time::timeout(PROJECT_WAIT, projects::load(&client, &settings, request.1))
                .await.unwrap_or(Err("The Hub project request timed out."));
            (request, result)
        }) => (),
        _ = sessions::receive(&client, &settings, reads.session_requests, reads.session_replies, &wake) => (),
        _ = subscriptions::run(&client, &settings, reads.subscriptions, &wake) => (),
        _ = receive_reports(shared, &wake, async |request| shared_settings::fetch(&client, &settings, request).await) => (),
        _ = offer::build(outbound.offers, uploads) => (),
        _ = sender::run(&client, &settings, requests, outbound.status, &wake) => (),
    }
}

async fn delete_device(client: &Client, endpoint: &Endpoint, id: &str) -> bool {
    let request = client
        .delete(endpoint.resource(&["devices", id]))
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .timeout(INITIAL_WAIT);
    let response = request.send().await;
    response.is_ok_and(|response| response.status() == StatusCode::OK)
}

async fn remove_devices(
    client: &Client,
    endpoint: &Endpoint,
    mut commands: mpsc::Receiver<String>,
    replies: results::Sender<Result<(), &'static str>>,
    wake: &impl Fn(),
) {
    while let Some(id) = commands.recv().await {
        let removed = delete_device(client, endpoint, &id).await;
        let result = removed.then_some(());
        let result = result.ok_or("The Hub did not remove the device.");
        if replies.send(result).is_err() {
            return;
        }
        wake();
    }
}

async fn receive_reports<Q, R>(
    (mut requests, replies): Worker<Q, R>,
    wake: &impl Fn(),
    fetch: impl AsyncFn(Q) -> R,
) {
    while let Some(request) = requests.recv().await {
        if replies.send(fetch(request).await).is_err() {
            return;
        }
        wake();
    }
}

async fn check_build(client: &Client, endpoint: &Endpoint) -> Option<crate::hub_build::Build> {
    let mut response = client
        .get(endpoint.resource(&["health"]))
        .header(ACCEPT, "application/json")
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: serde_json::Value = read_json(&mut response, 8 * 1024).await.ok()?;
    Some(crate::hub_build::read(&payload))
}

async fn get_json<T: DeserializeOwned>(
    client: &Client,
    endpoint: &Endpoint,
    url: Url,
    limit: usize,
) -> Result<T, &'static str> {
    let unavailable = "The Hub did not provide the report.";
    let mut response = client
        .get(url)
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "application/json")
        .timeout(INITIAL_WAIT)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| unavailable)?;
    read_json(&mut response, limit).await
}

async fn dashboard_history(
    client: &Client,
    endpoint: &Endpoint,
    key: &DeviceHistoryKey,
) -> Result<Arc<DeviceHistories>, &'static str> {
    let body: Value =
        get_json(client, endpoint, endpoint.resource(&["devices"]), MAX_FRAME).await?;
    const CHANGED: &str = "The Hub device history changed during the request.";
    if device_calendar(&body["devices"]) != key.calendar {
        return Err(CHANGED);
    }
    let observed = match body["deviceHistoryRevision"].as_str() {
        Some(value) => value.to_owned(),
        None => {
            // Older Hubs expose the revision only in stats. Check it again after
            // the inventory read rather than caching a response under a changed revision.
            let stats: Stats =
                get_json(client, endpoint, endpoint.resource(&["stats"]), MAX_FRAME).await?;
            if device_calendar(&stats.devices) != key.calendar {
                return Err(CHANGED);
            }
            stats.device_history_revision
        }
    };
    if observed != key.revision.as_ref() {
        return Err(CHANGED);
    }
    DeviceHistories::read(&body)
        .map(Arc::new)
        .ok_or("The Hub device history was invalid.")
}

fn device_calendar(devices: &Value) -> u64 {
    let mut clocks: Vec<_> = devices
        .as_array()
        .into_iter()
        .flatten()
        .map(|device| {
            let windows = &device["periodWindows"];
            (
                device["deviceId"].as_str(),
                &windows["today"]["key"],
                &windows["today"]["endsAt"],
                &windows["timeZone"],
            )
        })
        .collect();
    clocks.sort_unstable_by_key(|clock| clock.0);
    let mut hash = DefaultHasher::new();
    clocks.hash(&mut hash);
    hash.finish()
}

async fn connect(
    client: &Client,
    settings: &Endpoint,
    send: &watch::Sender<State>,
    refresh: &Notify,
    wake: &impl Fn(),
) {
    let mut retry = RETRY_START;
    let mut last = None;
    let mut epoch = 0_u64;
    loop {
        epoch = epoch.wrapping_add(1);
        let stream = read_stream(client, settings, |mut snapshot| {
            snapshot.connection_epoch = epoch;
            last = Some(snapshot.clone());
            retry = RETRY_START;
            report(send, Status::Connected, Some(snapshot), None, wake);
        });
        // A new stream starts with all the numbers, and the last ones stay until then.
        let failure = tokio::select! {
            failure = stream => failure,
            () = refresh.notified() => continue,
        };
        if failure.is_none() {
            report(send, Status::Unauthorized, None, None, wake);
            return;
        }
        report(send, Status::Reconnecting, last.clone(), failure, wake);
        tokio::select! {
            () = sleep(retry) => retry = (retry * 2).min(RETRY_MAX),
            () = refresh.notified() => retry = RETRY_START,
        }
    }
}

/// Returns `None` when the Hub rejects the secret.
async fn read_stream(
    client: &Client,
    endpoint: &Endpoint,
    mut update: impl FnMut(Snapshot),
) -> Option<Failure> {
    let deadline = Instant::now() + INITIAL_WAIT;
    let request = client
        .get(endpoint.stream.clone())
        .header(AUTHORIZATION, endpoint.authorization.clone())
        .header(ACCEPT, "text/event-stream");
    let mut response = match timeout_at(deadline, request.send()).await {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => return Some(Failure::of(&error)),
        Err(_) => return Some(Failure::Timeout),
    };
    let status = response.status();
    // A Hub answers a wrong secret with 401. A proxy or firewall can answer 403.
    if status == StatusCode::UNAUTHORIZED {
        return None;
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
    // A proxy can answer with its own page or a redirect while the Hub restarts.
    // Redirects are never followed, so the secret stays with the saved address.
    if status != StatusCode::OK {
        return Some(Failure::Server(Some(status.as_u16())));
    }
    if !event_stream {
        return Some(Failure::Server(None));
    }

    let mut events = Events::default();
    let mut ready = false;
    loop {
        let chunk = if ready {
            response.chunk().await
        } else {
            let Ok(chunk) = timeout_at(deadline, response.chunk()).await else {
                return Some(Failure::Timeout);
            };
            chunk
        };
        let Ok(Some(chunk)) = chunk else {
            return Some(Failure::Dropped);
        };
        if events
            .push(&chunk, |snapshot| {
                ready = true;
                update(snapshot);
            })
            .is_err()
        {
            return Some(Failure::Server(None));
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
    updated_at: Value,
    #[serde(default)]
    history_revision: String,
    #[serde(default)]
    device_history_revision: String,
    #[serde(default)]
    history_preview: Value,
    #[serde(default)]
    all_time_project_revisions: Value,
    #[serde(default)]
    sync_settings_revisions: Value,
    #[serde(default)]
    subscriptions_updated_at: Value,
    #[serde(default)]
    fixed_range_revisions: Value,
    #[serde(default)]
    limits: Value,
}

impl Stats {
    fn session_revisions(&self, devices: &[DeviceSummary]) -> BTreeMap<String, Arc<str>> {
        devices
            .iter()
            .filter_map(|device| {
                let revision = self.fixed_range_revisions[&device.id].as_str()?;
                crate::hub::fixed_ranges::read::valid_revision(revision)
                    .then(|| (device.id.clone(), revision.into()))
            })
            .collect()
    }

    fn project_revision(&self) -> u64 {
        let mut hash = DefaultHasher::new();
        let now = Utc::now();
        self.all_time_project_revisions.hash(&mut hash);
        for device in self.devices.as_array().into_iter().flatten() {
            for key in [
                "deviceId",
                "projectsEnabled",
                "allTimeProjectsOmitted",
                "allTimeProjectsIncomplete",
                "allTimeProjectsRevision",
                "periodProjectsOmitted",
                "periodWindows",
            ] {
                device[key].hash(&mut hash);
            }
            for key in ["today", "month", "allTime"] {
                let period = crate::hub::projects::active_period(device, key, now);
                period.is_some().hash(&mut hash);
                if let Some(period) = period {
                    period["totalTokens"].hash(&mut hash);
                    period
                        .get("projects")
                        .unwrap_or(&period["sessions"])
                        .hash(&mut hash);
                }
            }
        }
        hash.finish()
    }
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
                let project_revision = report.stats.project_revision();
                let settings_revisions = crate::hub::shared_settings::Kind::ALL
                    .map(|kind| report.stats.sync_settings_revisions[kind.key()].as_u64());
                let devices = DeviceSummary::read(&report.stats.devices, Utc::now());
                let device_calendar = device_calendar(&report.stats.devices);
                let session_revisions = report.stats.session_revisions(&devices).into();
                let limits = SharedLimits::read(&report.stats.limits, &report.stats.devices);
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
                    devices: devices.into(),
                    published_at: report
                        .stats
                        .updated_at
                        .as_str()
                        .and_then(|at| at.parse().ok()),
                    history_revision: history_revision.into(),
                    device_history_revision: (!report.stats.device_history_revision.is_empty()
                        && report.stats.device_history_revision.len() <= 128
                        && report
                            .stats
                            .device_history_revision
                            .bytes()
                            .all(|byte| byte.is_ascii_graphic()))
                    .then(|| report.stats.device_history_revision.into()),
                    device_calendar,
                    project_revision,
                    settings_revisions,
                    subscriptions_version: report
                        .stats
                        .subscriptions_updated_at
                        .as_str()
                        .map(Arc::from),
                    connection_epoch: 0,
                    session_revisions,
                    limits: limits.into(),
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
    fn device_clock_key_changes_on_an_updated_producer_window() {
        let first = serde_json::json!({
            "deviceId": "a",
            "periodWindows": {
                "timeZone": "UTC",
                "today": {"key": "2026-12-16", "endsAt": "2026-12-17T00:00:00Z"}
            }
        });
        let second = serde_json::json!({"deviceId": "b"});
        let devices = serde_json::json!([first.clone(), second.clone()]);
        let reversed = serde_json::json!([second, first]);
        assert_eq!(device_calendar(&devices), device_calendar(&reversed));

        let mut updated = devices.clone();
        updated[0]["periodWindows"]["today"]["key"] = "2026-12-17".into();
        assert_ne!(device_calendar(&devices), device_calendar(&updated));
        let mut updated = devices.clone();
        updated[0]["periodWindows"]["timeZone"] = "America/Chicago".into();
        assert_ne!(device_calendar(&devices), device_calendar(&updated));
    }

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
    fn a_refresh_reads_the_numbers_again_without_losing_them() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let mut open = Vec::new();
            for tokens in [100, 250] {
                let (mut socket, _) = server.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    request.extend(byte);
                }
                let stats = serde_json::json!({
                    "type": "stats",
                    "stats": {"devices": [], "periods": {"today": {"totalTokens": tokens}}},
                });
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                write!(socket, "{head}event: snapshot\ndata: {stats}\n\n").unwrap();
                open.push(socket);
            }
            open
        });
        let endpoint = Endpoint::new(&format!("http://{address}"), "test-secret").unwrap();
        let mut connection = Connection::start(endpoint, || ()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let wait = |connection: &mut Connection, epoch| {
            loop {
                let state = connection.state();
                if let Some(snapshot) = &state.snapshot {
                    assert!(state.status == Status::Connected);
                    if snapshot.connection_epoch == epoch {
                        break;
                    }
                }
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut connection, 1);
        connection.refresh();
        wait(&mut connection, 2);
        drop(worker.join().unwrap());
    }

    #[test]
    fn a_requested_build_check_keeps_the_connection_and_does_not_send_credentials() {
        use crate::hub_build::{Condition, Runtime};

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let next = || {
                let (mut socket, _) = server.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    request.extend(byte);
                    assert!(request.len() < 4096);
                }
                (
                    socket,
                    String::from_utf8(request).unwrap().to_ascii_lowercase(),
                )
            };

            let (mut stream, request) = next();
            assert!(request.starts_with("get /monitor/api/stats/stream http/1.1\r\n"));
            assert!(request.contains("\r\nauthorization: bearer test-secret\r\n"));
            stream.write_all(concat!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                "event: snapshot\ndata: {\"type\":\"stats\",\"stats\":{\"devices\":[]}}\n\n",
            ).as_bytes()).unwrap();

            let legacy = r#"{"role":"hub","runtime":"node","deployment":"standalone"}"#.to_owned();
            for (status, body) in [
                ("200 OK", legacy),
                ("200 OK", " ".repeat(8193)),
                ("200 OK", "{".to_owned()),
                ("302 Found", String::new()),
            ] {
                let (mut socket, request) = next();
                assert!(request.starts_with("get /monitor/api/health http/1.1\r\n"));
                assert!(!request.contains("\r\nauthorization:"));
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nLocation: /unexpected\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                ).unwrap();
            }
            stream
        });
        let endpoint = Endpoint::new(&format!("http://{address}/monitor"), "test-secret").unwrap();
        let mut connection = Connection::start(endpoint, || ()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        let epoch = loop {
            let state = connection.state();
            if state.status == Status::Connected {
                break state.snapshot.unwrap().connection_epoch;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };

        assert!(connection.build_reply().is_none());
        for (runtime, condition) in [
            (Runtime::Standalone, Condition::Legacy),
            (Runtime::Unknown, Condition::Unavailable),
            (Runtime::Unknown, Condition::Unavailable),
            (Runtime::Unknown, Condition::Unavailable),
        ] {
            assert!(connection.check_build(epoch));
            loop {
                if let Some((received, result)) = connection.build_reply() {
                    assert_eq!(
                        (received, result.runtime, result.condition),
                        (epoch, runtime, condition)
                    );
                    break;
                }
                assert!(std::time::Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        }
        let stream = worker.join().unwrap();
        assert_eq!(connection.state().status, Status::Connected);
        drop(stream);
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

    #[test]
    fn gateway_pages_are_retried_without_following_redirects_and_a_bad_secret_stops() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = elsewhere.local_addr().unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let (seen_connected, close_stream) = results::channel();
        let worker = thread::spawn(move || {
            let page =
                "Content-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nup";
            for reply in [
                format!("HTTP/1.1 302 Found\r\nLocation: http://{target}/\r\n{page}"),
                format!("HTTP/1.1 403 Forbidden\r\n{page}"),
                format!("HTTP/1.1 200 OK\r\n{page}"),
                concat!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    "event: snapshot\ndata: {\"type\":\"stats\",\"stats\":{\"devices\":[]}}\n\n",
                )
                .to_owned(),
                format!("HTTP/1.1 401 Unauthorized\r\n{page}"),
            ] {
                let (mut socket, _) = server.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    request.extend(byte);
                }
                socket.write_all(reply.as_bytes()).unwrap();
                if reply.contains("event-stream") {
                    close_stream.recv_timeout(Duration::from_secs(15)).unwrap();
                }
            }
            server
        });
        let endpoint = Endpoint::new(&format!("http://{address}"), "test-secret").unwrap();
        let (seen, statuses) = results::channel();
        let mut connection = Connection::start(endpoint, move || seen.send(()).unwrap()).unwrap();
        let mut last = Status::Connecting;
        let mut connected = false;
        let mut failures = Vec::new();
        while !last.finished() {
            statuses.recv_timeout(Duration::from_secs(15)).unwrap();
            let state = connection.state();
            last = state.status;
            if last == Status::Connected && !connected {
                connected = true;
                seen_connected.send(()).unwrap();
            }
            if let Some(failure) = state.failure.filter(|new| failures.last() != Some(new)) {
                failures.push(failure);
            }
        }
        assert_eq!(
            failures,
            [
                Failure::Server(Some(302)),
                Failure::Server(Some(403)),
                Failure::Server(None),
                Failure::Dropped,
            ]
        );
        assert_eq!(last, Status::Unauthorized);
        assert!(connected);
        let server = worker.join().unwrap();
        thread::sleep(RETRY_START * 2);
        for listener in [server, elsewhere] {
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
    }
}
