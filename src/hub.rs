#[cfg(desktop)]
use crate::history::History;
use crate::hub_stream::StreamUpdate;
#[cfg(desktop)]
use crate::hub_wire;
#[cfg(desktop)]
use crate::usage::{ModelReport, RecentModelReports, Snapshot, YearDays};
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::serve::Listener as _;
use axum::{
    Json, Router,
    routing::{delete, get, post, put},
};
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
#[cfg(desktop)]
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::sync::{Semaphore, watch};
#[cfg(desktop)]
use tokio::sync::{mpsc, oneshot};
#[cfg(desktop)]
use tokio::time::{Instant, timeout_at};
use tokio_stream::{StreamExt, wrappers::WatchStream};

#[cfg(desktop)]
mod device_report;
mod devices;
pub(crate) mod fixed_ranges;
pub(crate) mod history;
pub(crate) mod identity;
pub(crate) mod limits;
mod listener;
#[cfg(desktop)]
mod phones;
pub(crate) mod project_pages;
pub(crate) mod projects;
mod refusals;
pub(crate) mod shared_settings;
pub(crate) mod subscriptions;
mod system;
pub(crate) mod titles;
mod tracked;
mod uploads;
#[cfg(desktop)]
pub(crate) use device_report::DeviceReport;
#[cfg(desktop)]
pub(crate) use devices::{AggregatePeriod, DeviceAccounting, DeviceSummary, DeviceTool};
#[cfg(desktop)]
pub(crate) use phones::Phone;

pub const DEFAULT_BIND: &str = "127.0.0.1:17324";
pub const SECRET_ENV: &str = "TOKEN_MONITOR_RUST_HUB_SECRET";
pub(crate) const LOCAL_DEVICE_ID: &str = "rust-desktop";
const MAX_SUBSCRIBERS: usize = 32;
#[cfg(desktop)]
const STALE_AFTER_MS: i64 = 10 * 60 * 1000;
const HEARTBEAT: Duration = Duration::from_secs(30);
/// How long a reader waits for a removal, which never finishes if it fails.
const REMOVAL_WAIT: Duration = Duration::from_secs(5);
/// One update of a device arrives as several uploads. They share the totals built after this.
const UPLOAD_WAIT: Duration = Duration::from_millis(100);
/// How long quitting may take to finish what the window asked for.
#[cfg(desktop)]
const EXIT_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, PartialEq)]
pub(crate) struct Published {
    pub stats: Value,
    pub devices: Value,
    pub history: Value,
}

pub struct HubSettings {
    bind: SocketAddrV4,
    secret: Vec<u8>,
    profile: Option<PathBuf>,
    share_session_titles: bool,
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
            profile: None,
            share_session_titles: false,
        })
    }

    pub fn with_session_titles(mut self, enabled: bool) -> Self {
        self.share_session_titles = enabled;
        self
    }

    pub fn in_profile(mut self, root: &std::path::Path) -> Self {
        self.profile = Some(root.join(shared_settings::FILE));
        self
    }

    /// Opens the address. Nothing is served until a Hub takes the listener.
    pub fn listen(&self) -> io::Result<TcpListener> {
        TcpListener::bind(self.bind)
    }
}

pub fn allowed_bind(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_loopback() || ip.is_private() || (a == 100 && (64..128).contains(&b))
}

#[derive(Clone)]
struct Observation {
    at: DateTime<Utc>,
    stale: bool,
    max_age_ms: i64,
    published: Arc<Published>,
}

impl Observation {
    fn mark_stale(&mut self, stale: bool) {
        self.stale = stale;
        let local = Arc::make_mut(&mut self.published);
        local.stats["staleAfterMs"] = self.max_age_ms.into();
        local.stats["devices"][0]["stale"] = stale.into();
        local.devices["devices"][0]["stale"] = stale.into();
    }

    fn expired(&self, now: DateTime<Utc>) -> bool {
        (now - self.at).num_milliseconds() >= self.max_age_ms
    }
}

/// The versions of what the devices share. They compare these with what they hold.
struct Shared {
    settings: Value,
    /// Absent while the saved list can't be read, which tells a device nothing.
    subscriptions: Option<Value>,
}

impl Shared {
    fn is_in(&self, stats: &Value) -> bool {
        stats["syncSettingsRevisions"] == self.settings
            && stats.get("subscriptionsUpdatedAt") == self.subscriptions.as_ref()
    }

    fn write(&self, stats: &mut Value) {
        stats["syncSettingsRevisions"] = self.settings.clone();
        if let Some(version) = &self.subscriptions {
            stats["subscriptionsUpdatedAt"] = version.clone();
        }
    }
}

struct Frame {
    day: NaiveDate,
    published: Arc<Published>,
    update: StreamUpdate,
}

#[derive(Clone, Default)]
struct LatestSnapshot {
    standalone: bool,
    generation: u64,
    checked_at: Option<DateTime<Utc>>,
    /// Uploads arrived that the totals don't have yet.
    waiting: bool,
    local: Option<(NaiveDate, Observation)>,
    local_limits: limits::Local,
    /// An agent sends the usage of this computer, so the app adds none.
    local_elsewhere: bool,
    /// The device ID under which an agent on this computer sends the same usage as the app.
    computer: Option<Arc<str>>,
    frame: Option<Arc<Frame>>,
    /// The window replaces this at once. `change` never brings an earlier one back.
    secret: Arc<[u8]>,
    /// Removals that the window asked for, which `change` keeps too, and those that are done.
    removals: (u64, u64),
    shared_settings: shared_settings::Store,
    subscriptions: subscriptions::Store,
    titles: titles::Store,
}

impl LatestSnapshot {
    /// Whether the uploads still hold what the user has already removed. Their readers wait.
    fn removing(&self) -> bool {
        self.removals.0 != self.removals.1
    }

    fn current(&self) -> Option<&Arc<Frame>> {
        self.frame
            .as_ref()
            .filter(|frame| frame.day == Local::now().date_naive())
    }

    #[cfg(desktop)]
    fn reset_local(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.local = None;
        self.frame = None;
    }

    /// Whether the time alone changed what this Hub serves.
    fn outdated(&self, day: NaiveDate, now: DateTime<Utc>, uploads: &uploads::Uploads) -> bool {
        let Some((frame, checked_at)) = self.frame.as_ref().zip(self.checked_at) else {
            return true;
        };
        frame.day != day
            || self
                .local
                .as_ref()
                .is_some_and(|(_, local)| !local.stale && local.expired(now))
            || self.local_limits.aged([checked_at, now])
            || uploads
                .devices()
                .iter()
                .any(|device| device.clock_changed(checked_at, now))
    }

    /// Has the totals built soon, with the other uploads of the same moment.
    fn take_upload(&mut self, uploads: &uploads::Uploads) -> bool {
        if self.current().is_none() {
            return self.refresh(Local::now().date_naive(), Utc::now(), uploads);
        }
        self.waiting = true;
        false
    }

    fn refresh(&mut self, day: NaiveDate, now: DateTime<Utc>, uploads: &uploads::Uploads) -> bool {
        self.checked_at = Some(now);
        self.waiting = false;
        let shared = Shared {
            settings: self.shared_settings.revision_map(),
            subscriptions: self.subscriptions.version().map(Value::from),
        };
        let rolled_over = self.frame.as_ref().is_some_and(|frame| frame.day != day);
        let mut rolled_with_peer = false;
        if rolled_over {
            rolled_with_peer = self.frame.take().is_some_and(|frame| {
                frame.published.stats["devices"]
                    .as_array()
                    .is_some_and(|devices| {
                        devices.iter().any(|row| row["deviceId"] != LOCAL_DEVICE_ID)
                    })
            });
            self.generation = self.generation.wrapping_add(1);
        }
        if self.local.as_ref().is_some_and(|(date, _)| *date != day) {
            self.local = None;
        }
        if let Some((_, local)) = &mut self.local
            && !local.stale
            && local.expired(now)
        {
            local.mark_stale(true);
        }
        if let Some((_, local)) = &mut self.local
            && !shared.is_in(&local.published.stats)
        {
            shared.write(&mut Arc::make_mut(&mut local.published).stats);
        }
        let mut peers = uploads.devices();
        // An agent can reach this Hub under a name that doesn't tell the app which Hub it is. Then
        // both send, and one of them counts: the agent while it uploads, and the app otherwise.
        let own = |peer: &&devices::Device| Some(peer.id()) == self.computer.as_deref();
        let sent = peers.iter().any(|peer| own(peer) && !peer.stale(now));
        if !sent && self.local.is_some() {
            peers.retain(|peer| !own(peer));
        }
        let local_only = peers.is_empty();
        let stale = self.local.as_ref().is_some_and(|(_, local)| local.stale);
        let sources = self.local_limits.source(stale).into_iter();
        let sources: Vec<_> = sources
            .chain(peers.iter().filter_map(|peer| peer.limits(now)))
            .collect();
        let limits = limits::Combined::new(&sources, self.shared_settings.accounts(), now);
        if let Some((_, local)) = &mut self.local
            && local_only
            && !limits.is_in(&local.published.stats)
        {
            limits.write(Arc::make_mut(&mut local.published));
        }
        let local = self
            .local
            .as_ref()
            .filter(|_| !sent)
            .map(|(_, observation)| &observation.published);
        let mut published = match (local_only, local) {
            (true, Some(local)) => Arc::clone(local),
            (true, None) => {
                // Publish the removal before the local collector finishes. An
                // empty stream would leave receivers showing the old devices.
                if !rolled_with_peer {
                    if self.frame.is_none() && !self.standalone && !self.local_elsewhere {
                        return rolled_over;
                    }
                    if self.frame.as_ref().is_some_and(|frame| {
                        frame.published.stats["devices"]
                            .as_array()
                            .is_some_and(Vec::is_empty)
                            && shared.is_in(&frame.published.stats)
                    }) {
                        return false;
                    }
                }
                Arc::new(devices::combined(None, peers, now, day))
            }
            (false, local) => {
                let mut wire = devices::combined(local.map(Arc::as_ref), peers, now, day);
                wire.stats["allTimeProjectRevisions"] = uploads.project_revisions();
                let fixed = uploads.fixed_ranges().revisions();
                if fixed
                    .as_object()
                    .is_some_and(|revisions| !revisions.is_empty())
                {
                    wire.stats["fixedRangeRevisions"] = fixed;
                }
                for devices in [&mut wire.stats, &mut wire.devices] {
                    let ranges = uploads.fixed_ranges();
                    ranges.decorate_devices(&mut devices["devices"]);
                }
                devices::add_sessions(&mut wire.stats);
                devices::fit_sessions(&mut wire.devices["devices"]);
                Arc::new(wire)
            }
        };
        if !shared.is_in(&published.stats) {
            shared.write(&mut Arc::make_mut(&mut published).stats);
        }
        if !limits.is_in(&published.stats) {
            limits.write(Arc::make_mut(&mut published));
        }
        if self.frame.as_ref().is_some_and(|frame| {
            Arc::ptr_eq(&frame.published, &published) || frame.published == published
        }) {
            return false;
        }
        let previous = self
            .frame
            .as_ref()
            .map(|frame| (frame.update.revision, &frame.published.stats));
        let at = self
            .local
            .as_ref()
            .filter(|_| local_only)
            .map_or(now, |(_, local)| local.at);
        let update = StreamUpdate::new(&published.stats, at, previous);
        self.frame = Some(Arc::new(Frame {
            day,
            published,
            update,
        }));
        true
    }
}

/// Applies a change and rebuilds what it affects while readers keep the previous state.
///
/// The uploads lock puts the changes in order, so take it before reading `latest`,
/// never the other way round.
fn change(
    latest: &watch::Sender<LatestSnapshot>,
    uploads: &Mutex<uploads::Uploads>,
    apply: impl FnOnce(&mut LatestSnapshot, &mut uploads::Uploads) -> bool,
) {
    let mut uploads = uploads.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut next = latest.borrow().clone();
    // What other devices sent belongs to the secret they sent it with.
    let cleared = uploads.follow(&next.secret);
    if cleared {
        next.refresh(Local::now().date_naive(), Utc::now(), &uploads);
    }
    let waited = next.waiting;
    let notify = apply(&mut next, &mut uploads) || cleared || (waited && !next.waiting);
    latest.send_if_modified(|current| {
        next.secret = Arc::clone(&current.secret);
        next.removals.0 = current.removals.0;
        std::mem::swap(current, &mut next);
        notify
    });
}

/// The latest state, once nothing that the user removed is left in it. `None` after a while.
async fn settled(
    changes: &mut watch::Receiver<LatestSnapshot>,
) -> Option<watch::Ref<'_, LatestSnapshot>> {
    let removed = changes.wait_for(|latest| !latest.removing());
    tokio::time::timeout(REMOVAL_WAIT, removed).await.ok()?.ok()
}

async fn update_staleness(state: ServerState) {
    let mut timer = tokio::time::interval(HEARTBEAT);
    loop {
        timer.tick().await;
        let outdated = state.uploads.try_lock().map_or(true, |uploads| {
            let latest = state.latest.borrow();
            uploads.range_maintenance_needed()
                || latest.outdated(Local::now().date_naive(), Utc::now(), &uploads)
        });
        if outdated {
            let state = state.clone();
            let _ = tokio::task::spawn_blocking(move || {
                state.change(|latest, uploads| {
                    let _ = uploads.retry_range_flush();
                    let (day, now) = (Local::now().date_naive(), Utc::now());
                    latest.outdated(day, now, uploads) && latest.refresh(day, now, uploads)
                });
            })
            .await;
        }
    }
}

#[derive(Clone)]
struct ServerState {
    latest: watch::Sender<LatestSnapshot>,
    subscribers: Arc<Semaphore>,
    uploads: Arc<Mutex<uploads::Uploads>>,
    upload_slots: Arc<Semaphore>,
    systems: system::Readings,
    #[cfg(desktop)]
    phones: phones::Phones,
}

impl ServerState {
    /// Call this from a blocking thread.
    fn change(&self, apply: impl FnOnce(&mut LatestSnapshot, &mut uploads::Uploads) -> bool) {
        let mut upload = false;
        change(&self.latest, &self.uploads, |latest, uploads| {
            let waited = latest.waiting;
            let notify = apply(latest, uploads);
            upload = latest.waiting && !waited;
            notify
        });
        if upload {
            tokio::spawn(self.clone().build_waiting());
        }
    }

    async fn build_waiting(self) {
        tokio::time::sleep(UPLOAD_WAIT).await;
        let build = move || {
            change(&self.latest, &self.uploads, |latest, uploads| {
                latest.waiting && latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
            });
        };
        let _ = tokio::task::spawn_blocking(build).await;
    }

    /// Waits until the totals have every upload that was already answered.
    async fn up_to_date(&self) {
        let mut changes = self.latest.subscribe();
        let built = changes.wait_for(|latest| !latest.waiting);
        let _ = tokio::time::timeout(REMOVAL_WAIT, built).await;
    }

    /// Answers from the uploads on a blocking thread, because a change can hold them.
    async fn read_uploads(
        self,
        headers: HeaderMap,
        read: impl FnOnce(&uploads::Uploads) -> Response + Send + 'static,
    ) -> Response {
        drop(settled(&mut self.latest.subscribe()).await);
        tokio::task::spawn_blocking(move || {
            let uploads = self
                .uploads
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let latest = self.latest.borrow();
            if !authorized(&headers, &latest.secret) {
                return unauthorized();
            }
            if latest.removing() {
                return unavailable();
            }
            drop(latest);
            read(&uploads)
        })
        .await
        .unwrap_or_else(|_| unavailable())
    }
}

/// What a Hub of this process serves, for its own dashboard.
pub(crate) struct Watch(watch::Receiver<LatestSnapshot>);

impl Watch {
    /// Returns at once if `latest` has not seen the last change.
    pub(crate) async fn changed(&mut self) {
        if self.0.changed().await.is_err() {
            std::future::pending().await
        }
    }

    pub(crate) fn latest(&mut self) -> Option<Arc<Published>> {
        let latest = self.0.borrow_and_update();
        latest.current().map(|frame| frame.published.clone())
    }
}

pub(crate) struct Server {
    listener: listener::Bounded,
    #[cfg(desktop)]
    addresses: mpsc::UnboundedSender<listener::Change>,
    state: ServerState,
}

impl Server {
    pub(crate) fn open(settings: HubSettings, standalone: bool) -> io::Result<Self> {
        Self::on(settings.listen()?, settings, standalone)
    }

    fn on(listener: TcpListener, settings: HubSettings, standalone: bool) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        let (listener, _addresses) =
            listener::Bounded::new(tokio::net::TcpListener::from_std(listener)?);
        let mut initial = LatestSnapshot {
            standalone,
            secret: settings.secret.into(),
            titles: titles::Store::open(
                settings
                    .profile
                    .as_deref()
                    .and_then(std::path::Path::parent),
                settings.share_session_titles,
            ),
            subscriptions: subscriptions::Store::open(
                settings
                    .profile
                    .as_ref()
                    .map(|path| path.with_file_name(subscriptions::FILE)),
            ),
            shared_settings: shared_settings::Store::open(settings.profile.clone()),
            ..LatestSnapshot::default()
        };
        let uploads = uploads::Uploads::open(
            settings.profile.as_deref(),
            &initial.secret,
            &initial.titles,
        );
        if standalone || !uploads.devices().is_empty() {
            initial.refresh(Local::now().date_naive(), Utc::now(), &uploads);
        }
        let (latest, _) = watch::channel(initial);
        let state = ServerState {
            latest,
            subscribers: Arc::new(Semaphore::new(MAX_SUBSCRIBERS)),
            uploads: Arc::new(Mutex::new(uploads)),
            upload_slots: uploads::slots(),
            systems: system::Readings::default(),
            #[cfg(desktop)]
            phones: phones::Phones::default(),
        };
        Ok(Self {
            listener,
            #[cfg(desktop)]
            addresses: _addresses,
            state,
        })
    }

    pub(crate) fn address(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    pub(crate) fn watch(&self) -> Watch {
        Watch(self.state.latest.subscribe())
    }

    pub(crate) async fn serve(
        self,
        stopping: impl Future<Output = io::Result<()>>,
    ) -> io::Result<()> {
        let aging = self.state.clone();
        let uploads = Arc::clone(&self.state.uploads);
        let ended = tokio::select! {
            result = axum::serve(
                self.listener,
                routes(self.state).into_make_service_with_connect_info::<listener::LocalAddress>(),
            ) => result,
            result = stopping => result,
            _ = update_staleness(aging) => Ok(()),
        };
        let mut uploads = uploads.lock().unwrap_or_else(|poison| poison.into_inner());
        uploads.save_devices();
        ended
    }
}

/// The part of the local usage that a Hub shares.
#[cfg(desktop)]
pub(crate) struct LocalUsage {
    snapshot: Snapshot,
    history: Option<History>,
    lifetime: Option<ModelReport>,
    recent: Option<RecentModelReports>,
    costs: Option<Arc<YearDays>>,
    archive: Option<Arc<hub_wire::ArchiveHistory>>,
    computer: Arc<str>,
}

#[cfg(desktop)]
impl LocalUsage {
    /// Copies the totals per tool and model, not the sessions. `computer` is the device ID that an
    /// agent on this computer uses.
    pub(crate) fn new(computer: &str, usage: hub_wire::Usage<'_>) -> Self {
        let snapshot = usage.snapshot;
        Self {
            snapshot: Snapshot {
                day: snapshot.day,
                total: snapshot.total,
                tools: snapshot.tools.clone(),
                sessions: Vec::new(),
            },
            history: usage.history.cloned(),
            lifetime: usage.lifetime.cloned(),
            recent: usage.recent.map(|recent| RecentModelReports {
                today: recent.today.clone(),
                month: recent.month.clone(),
                overview: Default::default(),
                ranges: Vec::new(),
                graph_matched: recent.graph_matched,
            }),
            costs: usage.costs.cloned(),
            archive: usage.archive.cloned(),
            computer: computer.into(),
        }
    }

    fn usage(&self) -> hub_wire::Usage<'_> {
        hub_wire::Usage {
            snapshot: &self.snapshot,
            history: self.history.as_ref(),
            lifetime: self.lifetime.as_ref(),
            recent: self.recent.as_ref(),
            costs: self.costs.as_ref(),
            archive: self.archive.as_ref(),
        }
    }
}

#[cfg(desktop)]
type Change = Box<dyn FnOnce(&ServerState) + Send>;

/// Applies the changes from the window one after another, away from its thread.
#[cfg(desktop)]
async fn apply_changes(state: ServerState, mut changes: mpsc::UnboundedReceiver<Change>) {
    while let Some(change) = changes.recv().await {
        let state = state.clone();
        let _ = tokio::task::spawn_blocking(move || change(&state)).await;
    }
}

#[cfg(desktop)]
pub struct Hub {
    pub address: SocketAddr,
    /// The addresses it is open on besides that one.
    more: Vec<SocketAddr>,
    addresses: mpsc::UnboundedSender<listener::Change>,
    changes: mpsc::UnboundedSender<Change>,
    latest: watch::Sender<LatestSnapshot>,
    phones: phones::Phones,
    #[cfg(test)]
    uploads: Arc<Mutex<uploads::Uploads>>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
    max_age_ms: i64,
    /// When this app last gave its limits.
    pub(crate) limits_at: Option<std::time::Instant>,
}

#[cfg(desktop)]
impl Hub {
    pub fn start(settings: HubSettings) -> io::Result<Self> {
        Self::start_on(settings.listen()?, settings)
    }

    pub fn start_on(listener: TcpListener, settings: HubSettings) -> io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let server = {
            let _entered = runtime.enter();
            Server::on(listener, settings, false)?
        };
        let address = server.address()?;
        let addresses = server.addresses.clone();
        let latest = server.state.latest.clone();
        let phones = server.state.phones.clone();
        #[cfg(test)]
        let uploads = Arc::clone(&server.state.uploads);
        let (shutdown, stopping) = oneshot::channel();
        let (changes, queue) = mpsc::unbounded_channel();
        let applied = apply_changes(server.state.clone(), queue);
        let worker = thread::Builder::new()
            .name("token-monitor-hub".into())
            .spawn(move || {
                let applied = runtime.spawn(applied);
                let _ = runtime.block_on(server.serve(async {
                    let _ = stopping.await;
                    Ok(())
                }));
                // A removal just before quitting still has to be saved.
                let end = Instant::now() + EXIT_WAIT;
                let _ = runtime.block_on(async { timeout_at(end, applied).await });
                runtime.shutdown_timeout(end.duration_since(Instant::now()));
            })?;
        Ok(Self {
            address,
            more: Vec::new(),
            addresses,
            changes,
            latest,
            phones,
            #[cfg(test)]
            uploads,
            shutdown: Some(shutdown),
            worker: Some(worker),
            max_age_ms: STALE_AFTER_MS,
            limits_at: None,
        })
    }

    /// The addresses this Hub is open on besides [`Self::address`].
    pub(crate) fn more_addresses(&self) -> &[SocketAddr] {
        &self.more
    }

    /// The phone that read this Hub last, since it started or its secret changed.
    pub(crate) fn phone(&self) -> Option<Phone> {
        self.phones.latest()
    }

    /// Serves the same on another address too, until it is closed or the Hub stops.
    pub(crate) fn open_address(&mut self, address: SocketAddr) -> io::Result<()> {
        let listener = TcpListener::bind(address)?;
        self.more.push(listener.local_addr()?);
        let _ = self.addresses.send(listener::Change::Open(listener));
        Ok(())
    }

    /// Takes no new connections there. Those that are open go on until they end.
    pub(crate) fn close_address(&mut self, address: SocketAddr) {
        self.more.retain(|open| *open != address);
        let _ = self.addresses.send(listener::Change::Close(address));
    }

    pub fn set_collection_interval(&mut self, interval: Duration) {
        // Give the next collection time to finish before marking a healthy source stale.
        self.max_age_ms = STALE_AFTER_MS.max(interval.as_millis() as i64 + 60_000);
    }

    /// Returns at once. Usage and resets reach the readers in the order of these calls.
    pub(crate) fn publish(&self, usage: LocalUsage, observed: DateTime<Utc>, stale: bool) {
        let max_age_ms = self.max_age_ms;
        self.queue(move |state| {
            let day = usage.snapshot.day;
            if day != Local::now().date_naive() {
                return;
            }
            let mut observation = Observation {
                at: observed,
                stale,
                max_age_ms,
                published: Arc::new(hub_wire::snapshot(usage.usage(), observed)),
            };
            let now = Utc::now();
            observation.mark_stale(stale || observation.expired(now));
            state.change(|latest, uploads| {
                latest.local = Some((day, observation));
                latest.local_elsewhere = false;
                latest.computer = Some(usage.computer);
                latest.refresh(day, now, uploads)
            });
        });
    }

    /// Takes out the usage of this computer while an agent on it sends the same.
    pub(crate) fn leave_out_local(&self) {
        if self.latest.borrow().local_elsewhere {
            return;
        }
        self.queue(|state| {
            state.change(|latest, uploads| {
                latest.local = None;
                latest.local_elsewhere = true;
                latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
            });
        });
    }

    /// What every device read of its providers.
    pub(crate) fn limits(&self) -> limits::SharedLimits {
        let latest = self.latest.borrow();
        let published = latest.frame.as_ref().map(|frame| &frame.published);
        published.map_or_else(Default::default, |published| {
            let stats = &published.stats;
            limits::SharedLimits::read(&stats["limits"], &stats["devices"])
        })
    }

    /// What this app read of its providers. It has no credential and no address.
    pub(crate) fn share_limits(&self, limits: Value) {
        self.queue(move |state| {
            let limits = limits::Local::new(&limits);
            state.change(|latest, uploads| {
                latest.local_limits = limits;
                latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
            });
        });
    }

    pub fn reset(&self) {
        self.queue(|state| {
            state.change(|latest, uploads| {
                latest.reset_local();
                latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
                true
            });
        });
    }

    fn queue(&self, change: impl FnOnce(&ServerState) + Send + 'static) {
        let _ = self.changes.send(Box::new(change));
    }

    #[cfg(test)]
    pub(crate) fn publish_and_wait(
        &self,
        snapshot: &Snapshot,
        observed: DateTime<Utc>,
        stale: bool,
    ) {
        let usage = LocalUsage::new("this-computer", hub_wire::Usage::of(snapshot));
        self.publish(usage, observed, stale);
        self.settle();
    }

    /// Waits until the readers have what was published before this call.
    #[cfg(test)]
    fn settle(&self) {
        let (done, applied) = std::sync::mpsc::channel();
        self.queue(move |_| done.send(()).unwrap());
        applied.recv().unwrap();
    }

    /// The earlier secret stops working at once. What came with it goes with the next change.
    pub fn replace_secret(&self, secret: &str) {
        let secret = secret.as_bytes().into();
        self.latest.send_modify(|latest| {
            latest.secret = secret;
            latest.removals.0 += 1;
        });
        self.phones.forget();
        self.queue(|state| {
            state.change(|latest, _| {
                latest.removals.1 += 1;
                true
            });
        });
    }

    /// The uploads aren't served until this is done, so what it removes isn't either.
    fn remove(
        &self,
        apply: impl FnOnce(&mut LatestSnapshot, &mut uploads::Uploads) + Send + 'static,
    ) {
        self.latest.send_modify(|latest| latest.removals.0 += 1);
        self.queue(|state| {
            state.change(|latest, uploads| {
                latest.removals.1 += 1;
                apply(latest, uploads);
                true
            });
        });
    }

    /// Turning this off also removes the titles this Hub already holds.
    pub(crate) fn accept_session_titles(&self, enabled: bool) {
        if enabled {
            return self.queue(|state| {
                state.change(|latest, _| {
                    latest.titles.accept(true);
                    false
                });
            });
        }
        self.remove(|latest, uploads| {
            latest.titles.accept(false);
            let devices: Vec<_> = uploads
                .devices()
                .iter()
                .map(|device| device.id().to_owned())
                .collect();
            for device in devices {
                if uploads.invalidate_titles(&device).is_err() {
                    crate::output::warn("Could not remove titles from the Hub's retained ranges.");
                }
            }
            latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
        });
    }

    /// Removes the titles of one device, whose next upload has none.
    pub(crate) fn remove_titles(&self, id: &str) {
        let id = id.to_owned();
        self.remove(move |latest, uploads| {
            if !latest.titles.shares(&id) {
                return;
            }
            let retired = latest.titles.retire(&id).is_ok();
            if uploads.invalidate_titles(&id).is_err() || !retired {
                crate::output::warn("Could not remove titles from the Hub's retained ranges.");
            }
            latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
        });
    }

    pub(crate) fn devices(&self) -> Vec<DeviceSummary> {
        let frame = self.latest.borrow().current().cloned();
        frame.map_or_else(Vec::new, |frame| {
            DeviceSummary::read(&frame.published.stats["devices"], Utc::now())
        })
    }

    /// Reads or saves the shared list of subscriptions, as another device does over HTTP.
    pub(crate) fn exchange_subscriptions(
        &self,
        exchange: subscriptions::Exchange,
        answered: impl FnOnce() + Send + 'static,
    ) {
        self.queue(|state| {
            state.change(|latest, uploads| {
                latest.subscriptions.exchange(exchange)
                    && latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
            });
            answered();
        });
    }

    pub(crate) fn subscriptions_version(&self) -> Option<Arc<str>> {
        self.latest.borrow().subscriptions.version().map(Arc::from)
    }

    /// Whether the device list still shows what was just removed.
    pub(crate) fn removing(&self) -> bool {
        self.latest.borrow().removing()
    }

    /// How this computer reads from the Hub as another device does.
    pub(crate) fn endpoint(&self) -> Option<crate::hub_endpoint::Endpoint> {
        let mut address = self.address;
        if address.ip().is_unspecified() {
            address.set_ip(Ipv4Addr::LOCALHOST.into());
        }
        let secret = Arc::clone(&self.latest.borrow().secret);
        let secret = std::str::from_utf8(&secret).ok()?;
        crate::hub_endpoint::Endpoint::new(&format!("http://{address}"), secret).ok()
    }

    pub(crate) fn dashboard_inventory(&self) -> Option<Arc<Published>> {
        // Keep the last publication through local midnight. The Dashboard
        // checks each producer's accounting window independently.
        self.latest
            .borrow()
            .frame
            .as_ref()
            .map(|frame| Arc::clone(&frame.published))
    }

    /// Calls `wake` once, when the readers get something newer than what they have now.
    pub(crate) fn on_change(&self, wake: impl FnOnce() + Send + 'static) {
        let mut changes = self.latest.subscribe();
        self.queue(move |_| {
            tokio::spawn(async move {
                if changes.changed().await.is_ok() {
                    wake();
                }
            });
        });
    }

    pub(crate) fn remove_device(&self, id: &str) {
        if id != LOCAL_DEVICE_ID {
            let id = id.to_owned();
            self.remove(move |latest, uploads| {
                if latest.titles.retire(&id).is_err() {
                    crate::output::warn("Could not remove the Hub's retained device ranges.");
                    return;
                }
                if uploads.persist_removal(&id).is_err() {
                    let _ = uploads.invalidate_titles(&id);
                    crate::output::warn("Could not remove the Hub's retained device ranges.");
                    latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
                } else if uploads.remove(&id) {
                    latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
                }
            });
        }
    }
}

#[cfg(desktop)]
impl Drop for Hub {
    fn drop(&mut self) {
        // The worker ends after the changes that are already in the queue.
        self.changes = mpsc::unbounded_channel().0;
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn routes(state: ServerState) -> Router {
    let routes = Router::new()
        .route("/api/health", get(health))
        .route("/api/ingest", post(uploads::full))
        .route("/api/ingest/delta", post(uploads::delta))
        .route("/api/ingest/compact", post(uploads::compact))
        .route("/api/devices/{device}", delete(remove_device))
        .route("/api/stats", get(snapshot))
        .route("/api/devices", get(snapshot))
        .route("/api/history", get(snapshot))
        .route("/api/sync/content", get(shared_settings::capabilities))
        .route("/api/sync/titles/{device}", put(titles::put))
        .route(
            "/api/fixed-ranges",
            get(fixed_ranges::get).put(fixed_ranges::put),
        )
        .route(
            "/api/sync/settings/{kind}",
            get(shared_settings::get).put(shared_settings::put),
        )
        .route(
            "/api/all-time-projects",
            get(project_pages::get_pages).put(project_pages::put_page),
        )
        .route(
            "/api/subscriptions",
            get(subscriptions::get).put(subscriptions::outdated),
        )
        .route("/api/v2/subscriptions", put(subscriptions::put))
        .route("/api/system", get(system::get).put(system::put))
        .route("/api/stats/stream", get(stream))
        .fallback(unknown)
        .layer(axum::middleware::from_fn_with_state(
            Arc::default(),
            refusals::slow,
        ));
    #[cfg(desktop)]
    let routes = routes.layer(axum::middleware::from_fn_with_state(
        state.phones.clone(),
        phones::notice,
    ));
    let routes = routes.layer(axum::middleware::from_fn(compress));
    routes.with_state(state)
}

/// Makes larger answers smaller for a reader that can take it, as most of them are text that says
/// the same again and again.
async fn compress(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let accepted = request.headers().get_all(header::ACCEPT_ENCODING).iter();
    let mut accepted = accepted.filter_map(|value| value.to_str().ok());
    let accepted = accepted.any(|value| {
        let mut names = value.split(',').map(str::trim);
        names.any(|name| name == "gzip" || name.starts_with("gzip;") && !name.ends_with("q=0"))
    });
    let response = next.run(request).await;
    let json = response.headers().get(header::CONTENT_TYPE);
    if !accepted || json.is_none_or(|kind| !kind.as_bytes().starts_with(b"application/json")) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
        return reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        );
    };
    if body.len() < 1024 {
        return Response::from_parts(parts, body.into());
    }
    let plain = body.clone();
    let packed = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(&plain)?;
        packed.finish()
    });
    let Ok(Ok(packed)) = packed.await else {
        return Response::from_parts(parts, body.into());
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    let gzip = HeaderValue::from_static("gzip");
    parts.headers.insert(header::CONTENT_ENCODING, gzip);
    let vary = HeaderValue::from_static("accept-encoding");
    parts.headers.insert(header::VARY, vary);
    Response::from_parts(parts, packed.into())
}

fn authorized(headers: &HeaderMap, secret: &[u8]) -> bool {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        // Token Monitor takes the secret in a header of its own too.
        let mut own = headers.get_all("x-token-monitor-secret").iter();
        let given = own.next().filter(|_| own.next().is_none());
        return given.is_some_and(|given| given.as_bytes().ct_eq(secret).into());
    };
    let value = value.to_str().ok();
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

/// An address that this Hub doesn't have, which only those with the secret are told.
async fn unknown(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    if !authorized(&headers, &state.latest.borrow().secret) {
        return unauthorized();
    }
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

fn unavailable() -> Response {
    reply(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error": "collecting_usage"}),
    )
}

async fn health(
    State(state): State<ServerState>,
    ConnectInfo(called): ConnectInfo<listener::LocalAddress>,
    uri: Uri,
) -> Response {
    let latest = state.latest.borrow();
    let device_count = latest
        .current()
        .and_then(|frame| frame.published.stats["devices"].as_array())
        .map_or(0, Vec::len);
    let mut body = json!({
        "ok": true,
        "role": "hub",
        "runtime": "rust-hub",
        "hubBuild": crate::hub_build::identity(),
        "deployment": if latest.standalone { "standalone" } else { "desktop" },
        "version": 1,
        "license": env!("CARGO_PKG_LICENSE"),
        "source": env!("CARGO_PKG_REPOSITORY"),
        "secretRequired": true,
        "deviceCount": device_count,
        "now": Utc::now(),
    });
    if let Some(identity) = identity::prove(&latest.secret, &uri, called.0) {
        body["identity"] = identity;
    }
    reply(StatusCode::OK, body)
}

async fn snapshot(State(state): State<ServerState>, headers: HeaderMap, uri: Uri) -> Response {
    if !authorized(&headers, &state.latest.borrow().secret) {
        return unauthorized();
    }
    state.up_to_date().await;
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let Some(frame) = latest.current().cloned() else {
        return unavailable();
    };
    drop(latest);
    let published = &frame.published;
    let body = match uri.path() {
        "/api/stats" => &published.stats,
        // Sessions are most of this answer, and a reader of the totals needs none.
        "/api/devices" if without_sessions(&uri) => {
            let mut body = published.devices.clone();
            drop_sessions(&mut body);
            return no_store(Json(body).into_response());
        }
        "/api/devices" => &published.devices,
        "/api/history" => &published.history,
        _ => return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
    };
    no_store(Json(body).into_response())
}

fn without_sessions(uri: &Uri) -> bool {
    let query = uri.query().unwrap_or_default();
    query.split('&').any(|part| part == "sessions=0")
}

fn drop_sessions(body: &mut Value) {
    let devices = body["devices"].as_array_mut().into_iter().flatten();
    for period in devices.flat_map(|device| device["periods"].as_object_mut()) {
        for totals in period.values_mut().filter_map(Value::as_object_mut) {
            totals.remove("sessions");
        }
    }
}

async fn stream(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let (generation, secret) = {
        let latest = state.latest.borrow();
        if !authorized(&headers, &latest.secret) {
            return unauthorized();
        }
        if latest.current().is_none() {
            return unavailable();
        }
        (latest.generation, Arc::clone(&latest.secret))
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
    let events = WatchStream::new(state.latest.subscribe())
        .take_while(move |latest| {
            latest.generation == generation
                && Arc::ptr_eq(&latest.secret, &secret)
                && latest.current().is_some()
        })
        .filter_map(move |latest| {
            let _permit = &permit;
            // Other changes wake this too.
            let frame = latest
                .frame
                .filter(|frame| Some(frame.update.revision) != previous_revision)?;
            let (name, data) = frame.update.event(v4, previous_revision);
            previous_revision = Some(frame.update.revision);
            Some(Ok::<_, Infallible>(Event::default().event(name).data(data)))
        });
    let mut response = no_store(
        Sse::new(events)
            .keep_alive(KeepAlive::new().interval(HEARTBEAT).text("hb"))
            .into_response(),
    );
    // A reverse proxy such as nginx would hold the updates back otherwise.
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

async fn remove_device(
    State(state): State<ServerState>,
    Path(device): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !authorized(&headers, &state.latest.borrow().secret) {
        return unauthorized();
    }
    tokio::task::spawn_blocking(move || {
        let mut result = StatusCode::OK;
        let mut storage_unavailable = false;
        state.change(|latest, uploads| {
            if !authorized(&headers, &latest.secret) {
                result = StatusCode::UNAUTHORIZED;
                return false;
            }
            if device == LOCAL_DEVICE_ID {
                result = StatusCode::BAD_REQUEST;
                return false;
            }
            if latest.titles.retire(&device).is_err() {
                result = StatusCode::SERVICE_UNAVAILABLE;
                return false;
            }
            if uploads.persist_removal(&device).is_err() {
                storage_unavailable = true;
                result = StatusCode::SERVICE_UNAVAILABLE;
                let _ = uploads.invalidate_titles(&device);
                return latest.refresh(Local::now().date_naive(), Utc::now(), uploads);
            }
            uploads.remove(&device)
                && latest.refresh(Local::now().date_naive(), Utc::now(), uploads)
        });
        match result {
            StatusCode::UNAUTHORIZED => unauthorized(),
            StatusCode::BAD_REQUEST => reply(result, json!({"error":"local_device"})),
            StatusCode::SERVICE_UNAVAILABLE if storage_unavailable => {
                reply(result, json!({"error":"fixed_range_storage_unavailable"}))
            }
            StatusCode::SERVICE_UNAVAILABLE => {
                reply(result, json!({"error":"title_policy_unavailable"}))
            }
            _ => reply(result, json!({"ok":true,"deviceId":device})),
        }
    })
    .await
    .unwrap_or_else(|_| unavailable())
}

#[cfg(test)]
mod standalone_tests {
    use super::*;

    /// Checks ages until the snapshot is as expected. A running Hub can get there first with its own
    /// check. A hosted computer can stand still for minutes in between.
    pub(super) async fn check_ages_until(
        latest: watch::Sender<LatestSnapshot>,
        uploads: Arc<Mutex<uploads::Uploads>>,
        expected: impl FnMut(&LatestSnapshot) -> bool,
    ) {
        let mut changes = latest.subscribe();
        let state = ServerState {
            latest,
            subscribers: Arc::new(Semaphore::new(1)),
            uploads,
            upload_slots: Arc::new(Semaphore::new(1)),
            systems: system::Readings::default(),
            #[cfg(desktop)]
            phones: phones::Phones::default(),
        };
        tokio::select! {
            _ = update_staleness(state) => {},
            change = tokio::time::timeout(Duration::from_secs(600), changes.wait_for(expected)) => {
                change.unwrap().unwrap();
            }
        }
    }

    #[tokio::test]
    async fn only_wrong_secrets_wait_longer_and_longer() {
        let settings = HubSettings::new("127.0.0.1:0", "generated-hub-secret".into()).unwrap();
        let server = Server::open(settings, true).unwrap();
        let address = format!("http://{}/api/stats", server.address().unwrap());
        tokio::spawn(server.serve(std::future::pending()));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let ask = async |secret: &str| {
            let request = client.get(&address).bearer_auth(secret);
            request.send().await.unwrap().status()
        };
        for _ in 0..9 {
            assert_eq!(ask("guess").await, StatusCode::UNAUTHORIZED);
        }
        tokio::select! {
            biased;
            _ = ask("another-guess") => panic!("the next guess can start"),
            answer = ask("generated-hub-secret") => assert_eq!(answer, StatusCode::OK),
        }
    }

    #[tokio::test]
    async fn the_age_check_moves_the_hub_to_the_new_day() {
        let today = Local::now().date_naive();
        let mut latest = LatestSnapshot {
            standalone: true,
            ..LatestSnapshot::default()
        };
        assert!(latest.refresh(
            today.pred_opt().unwrap(),
            Utc::now(),
            &uploads::Uploads::default()
        ));
        let latest = watch::Sender::new(latest);
        check_ages_until(latest.clone(), Arc::default(), |latest| {
            latest
                .frame
                .as_ref()
                .is_some_and(|frame| frame.day >= today)
        })
        .await;
        // A day can start while this runs.
        let day = latest.borrow().frame.as_ref().unwrap().day;
        assert!((today..=Local::now().date_naive()).contains(&day));
    }

    #[test]
    fn the_secret_comes_as_a_bearer_or_in_its_own_header() {
        let allowed = |rows: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in rows {
                headers.append(*name, HeaderValue::from_static(value));
            }
            super::authorized(&headers, b"the secret")
        };
        let own = "x-token-monitor-secret";
        assert!(allowed(&[("authorization", "Bearer the secret")]));
        assert!(allowed(&[(own, "the secret")]));
        assert!(!allowed(&[]) && !allowed(&[(own, "")]) && !allowed(&[(own, "the secre")]));
        // Two answers to one question are none.
        assert!(!allowed(&[(own, "the secret"), (own, "the secret")]));
        assert!(!allowed(&[
            ("authorization", "Bearer wrong"),
            (own, "the secret")
        ]));
    }

    #[test]
    fn empty_standalone_frame_advances_when_the_calendar_changes() {
        let first = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let next = first.succ_opt().unwrap();
        let at = Utc::now();
        let uploads = uploads::Uploads::default();
        let mut latest = LatestSnapshot {
            standalone: true,
            ..LatestSnapshot::default()
        };
        assert!(latest.refresh(first, at, &uploads));
        assert_eq!(
            latest.frame.as_ref().unwrap().published.stats["devices"],
            json!([])
        );
        assert!(!latest.outdated(first, at, &uploads));
        assert!(latest.outdated(next, at, &uploads));
        assert!(latest.refresh(next, at, &uploads));
        let frame = latest.frame.unwrap();
        assert_eq!(frame.day, next);
        assert_eq!(frame.published.stats["devices"], json!([]));

        let mut embedded = LatestSnapshot::default();
        assert!(!embedded.refresh(first, at, &uploads));
        assert!(embedded.frame.is_none());
    }
}

#[cfg(all(test, desktop))]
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
        // A busy computer can take a while.
        socket
            .set_read_timeout(Some(Duration::from_secs(30)))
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

    #[tokio::test]
    async fn hub_health_reports_native_build_without_changing_the_protocol_version() {
        for (standalone, deployment) in [(false, "desktop"), (true, "standalone")] {
            let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
            let server = Server::open(settings, standalone).unwrap();
            let called = ConnectInfo(listener::LocalAddress(None, None));
            let reply = health(State(server.state), called, Uri::from_static("/api/health")).await;
            assert_eq!(reply.status(), StatusCode::OK);
            let body = axum::body::to_bytes(reply.into_body(), 8192).await.unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["role"], "hub");
            assert_eq!(body["runtime"], "rust-hub");
            assert_eq!(body["deployment"], deployment);
            assert_eq!(body["version"], 1);
            assert_eq!(body["secretRequired"], true);
            assert_eq!(body["hubBuild"], crate::hub_build::identity());
        }
    }

    #[test]
    fn authenticated_snapshot_is_read_only_and_stream_recovers() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let health = response(&hub, "GET", "/api/health", "");
        assert!(health.starts_with("HTTP/1.1 200") && health.contains("\"role\":\"hub\""));
        assert!(health.contains(concat!("\"source\":\"", env!("CARGO_PKG_REPOSITORY"), "\"")));
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish_and_wait(&snapshot, Utc::now(), false);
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
        hub.publish_and_wait(&snapshot, Utc::now(), false);
        read_event(&mut stream, "stats");
        hub.reset();
        hub.publish_and_wait(&snapshot, Utc::now(), false);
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
        hub.publish_and_wait(&snapshot, Utc::now(), false);
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        read_event(&mut stream, "snapshot");

        let replacement = "new-test-secret";
        hub.replace_secret(replacement);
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
        hub.publish_and_wait(&snapshot, observed, false);
        let mut stream = connect(&hub);
        let first = read_event(&mut stream, "snapshot");
        assert_eq!(first["stats"]["periods"]["today"]["totalTokens"], 46);
        hub.publish_and_wait(&snapshot, observed + TimeDelta::seconds(1), false);
        let clocks = read_event(&mut stream, "freshness");
        assert_eq!(clocks["baseRevision"], first["revision"]);
        assert_eq!(clocks["stats"]["devices"][0]["deviceId"], "rust-desktop");
        assert!(clocks["stats"].get("periods").is_none());

        snapshot.total = 100;
        snapshot.tools.get_mut(&Tool::Codex).unwrap().input = 100;
        hub.publish_and_wait(&snapshot, observed + TimeDelta::seconds(2), false);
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
        hub.publish_and_wait(&snapshot, observed + TimeDelta::seconds(3), false);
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
        restarted.publish_and_wait(&snapshot, observed, false);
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
        hub.publish_and_wait(&snapshot, observed, true);
        for path in ["/api/stats", "/api/devices"] {
            assert!(response(&hub, "GET", path, &auth).contains("\"stale\":true"));
        }
        assert_eq!(hub.latest.borrow().local.as_ref().unwrap().1.at, observed);
        hub.publish_and_wait(&snapshot, Utc::now(), false);
        assert!(response(&hub, "GET", "/api/stats", &auth).contains("\"stale\":false"));
        change(&hub.latest, &hub.uploads, |latest, _| {
            assert!(latest.refresh(
                snapshot.day.succ_opt().unwrap(),
                Utc::now(),
                &uploads::Uploads::default()
            ));
            true
        });
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        assert!(response(&hub, "GET", "/api/stats/stream", &auth).starts_with("HTTP/1.1 503"));
    }

    #[tokio::test]
    async fn the_age_check_marks_usage_that_stopped_arriving() {
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish_and_wait(&snapshot, Utc::now(), false);
        let stale = |latest: &LatestSnapshot| {
            latest.frame.as_ref().unwrap().published.stats["devices"][0]["stale"].clone()
        };
        assert_eq!(stale(&hub.latest.borrow()), false);
        // The Hub can check the ages at this moment, and would put back what it had.
        change(&hub.latest, &hub.uploads, |latest, _| {
            latest.local.as_mut().unwrap().1.at -= TimeDelta::minutes(20);
            false
        });
        super::standalone_tests::check_ages_until(
            hub.latest.clone(),
            Arc::clone(&hub.uploads),
            |latest| stale(latest) == true,
        )
        .await;
    }

    #[test]
    fn requests_are_answered_while_a_change_rebuilds_the_snapshot() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish_and_wait(&snapshot, Utc::now(), false);
        let (started, running) = std::sync::mpsc::channel();
        let (finish, finished) = std::sync::mpsc::channel();
        let (latest, uploads) = (hub.latest.clone(), Arc::clone(&hub.uploads));
        let rebuild = thread::spawn(move || {
            change(&latest, &uploads, |_, _| {
                started.send(()).unwrap();
                finished.recv_timeout(Duration::from_secs(60)).is_ok()
            });
        });
        running.recv().unwrap();
        // These two need the uploads, so they wait. The others must not wait with them.
        let waiting = [
            ("GET", "/api/all-time-projects?deviceId=peer"),
            ("DELETE", "/api/devices/peer"),
        ]
        .map(|(method, path)| request(&hub, method, path, &auth));
        for path in ["/api/health", "/api/stats"] {
            assert!(response(&hub, "GET", path, &auth).starts_with("HTTP/1.1 200"));
        }
        finish.send(()).unwrap();
        rebuild.join().unwrap();
        for mut socket in waiting {
            let mut answer = String::new();
            socket.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 "));
        }
    }

    #[test]
    fn the_window_never_waits_and_its_changes_stay_in_order() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let usage = |input| {
            let tokens = Tokens {
                input,
                ..Tokens::default()
            };
            let snapshot = Snapshot {
                day: Local::now().date_naive(),
                total: input,
                tools: BTreeMap::from([(Tool::Codex, tokens)]),
                sessions: vec![],
            };
            LocalUsage::new("this-computer", hub_wire::Usage::of(&snapshot))
        };
        let upload = hub.uploads.lock().unwrap();
        for input in 1..=20 {
            hub.publish(usage(input), Utc::now(), false);
        }
        hub.reset();
        assert!(hub.devices().is_empty());
        drop(upload);
        hub.settle();
        assert!(response(&hub, "GET", "/api/stats", &auth).starts_with("HTTP/1.1 503"));
        for input in 21..=40 {
            hub.publish(usage(input), Utc::now(), false);
        }
        hub.settle();
        let stats = response(&hub, "GET", "/api/stats", &auth);
        assert!(stats.contains("\"totalTokens\":40"), "{stats}");
    }

    fn send(hub: &Hub, method: &str, path: &str, auth: &str, body: &Value) -> String {
        send_with_timeout(hub, method, path, auth, body, Duration::from_secs(30))
    }

    fn send_with_timeout(
        hub: &Hub,
        method: &str,
        path: &str,
        auth: &str,
        body: &Value,
        timeout: Duration,
    ) -> String {
        let started = std::time::Instant::now();
        let body = body.to_string();
        let headers = format!(
            "{auth}Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        let mut socket = request(hub, method, path, &headers);
        socket.set_read_timeout(Some(timeout)).unwrap();
        socket.write_all(body.as_bytes()).unwrap();
        let mut text = String::new();
        socket.read_to_string(&mut text).unwrap_or_else(|error| {
            panic!(
                "{method} {path}: response read failed after {:?}: {error}",
                started.elapsed()
            )
        });
        text
    }

    fn json_reply(answer: &str) -> (u16, Value) {
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(body).unwrap())
    }

    #[test]
    fn usage_that_an_agent_on_this_computer_sends_is_counted_once() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let day = Local::now().date_naive();
        let usage = Snapshot {
            day,
            total: 17,
            tools: BTreeMap::from([(
                Tool::Codex,
                Tokens {
                    input: 17,
                    ..Tokens::default()
                },
            )]),
            sessions: Vec::new(),
        };
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let today = || {
            let stats = json_reply(&response(&hub, "GET", "/api/stats", &auth)).1;
            let devices = stats["devices"].as_array().unwrap();
            let ids: Vec<_> = devices.iter().map(|row| row["deviceId"].clone()).collect();
            (stats["periods"]["today"]["totalTokens"].clone(), ids)
        };
        hub.publish_and_wait(&usage, Utc::now(), false);
        assert_eq!(today(), (json!(17), vec![json!(LOCAL_DEVICE_ID)]));
        // The agent was there first. The Hub works without the usage of the app.
        hub.leave_out_local();
        hub.settle();
        assert_eq!(today().1, Vec::<Value>::new());
        let agent = json!({"deviceId":"this-computer","today":{"totalTokens":17}});
        assert!(send(&hub, "POST", "/api/ingest", &auth, &agent).contains(" 200 "));
        assert_eq!(today(), (json!(17), vec![json!("this-computer")]));
        // Then the agent stops, and the app takes over.
        hub.remove_device("this-computer");
        hub.publish_and_wait(&usage, Utc::now(), false);
        assert_eq!(today(), (json!(17), vec![json!(LOCAL_DEVICE_ID)]));

        // An agent that calls this Hub by another name sends at the same time.
        assert!(send(&hub, "POST", "/api/ingest", &auth, &agent).contains(" 200 "));
        hub.publish_and_wait(&usage, Utc::now(), false);
        assert_eq!(today(), (json!(17), vec![json!("this-computer")]));
        // The app counts again once the agent is quiet, without a moment where both or none do.
        let mut latest = hub.latest.borrow().clone();
        let uploads = hub.uploads.lock().unwrap();
        for (minutes, id) in [(9, "this-computer"), (11, LOCAL_DEVICE_ID)] {
            latest.refresh(day, Utc::now() + TimeDelta::minutes(minutes), &uploads);
            let stats = &latest.frame.as_ref().unwrap().published.stats;
            assert_eq!(stats["devices"].as_array().unwrap().len(), 1, "{minutes}");
            assert_eq!(stats["devices"][0]["deviceId"], id);
        }
        // Without usage of its own, the app leaves the last one of the agent.
        latest.reset_local();
        latest.refresh(day, Utc::now() + TimeDelta::minutes(12), &uploads);
        let stats = &latest.frame.as_ref().unwrap().published.stats;
        assert_eq!(stats["devices"][0]["deviceId"], "this-computer");
    }

    #[test]
    fn the_history_of_this_computer_counts_once_whoever_sends_it() {
        use crate::usage::core_counts;
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let day = Local::now().date_naive();
        let before = day.pred_opt().unwrap();
        let tokens = Tokens {
            input: 17,
            ..Tokens::default()
        };
        let usage = Snapshot {
            day,
            total: 17,
            tools: BTreeMap::from([(Tool::Codex, tokens)]),
            sessions: Vec::new(),
        };
        let known = History {
            untracked: Default::default(),
            through: day,
            days: [crate::history::DailyTotal::new(before, core_counts(5, 0))].into(),
        };
        let row = |date, tokens| json!({"date": date, "tokens": tokens, "perClient": {"codex": {"tokens": tokens}}});
        let end = hub_wire::period_windows(day);
        let agent = json!({
            "deviceId": "this-computer", "today": {"totalTokens": 17, "clients": {"codex": 17}},
            "periodWindows": end, "historyAvailable": true,
            "history": {"daily": [row(before, 5), row(day, 17)], "monthly": []},
        });
        let usage = hub_wire::Usage {
            history: Some(&known),
            ..hub_wire::Usage::of(&usage)
        };
        let app = hub_wire::sender_device("this-computer", usage, Utc::now(), Duration::ZERO);
        let days = |hub: &Hub| {
            let history = json_reply(&response(hub, "GET", "/api/history", &auth)).1;
            assert_eq!(history["coverage"]["missingDevices"], 0);
            assert_eq!(history["coverage"]["through"], json!(day));
            let rows = history["daily"].as_array().unwrap();
            let tokens = rows.iter().map(|row| row["tokens"].as_u64().unwrap());
            tokens.collect::<Vec<_>>()
        };
        // On another Hub, the app and the agent replace each other.
        let settings = || HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let other = Hub::start(settings()).unwrap();
        for body in [&agent, &app, &agent] {
            assert!(send(&other, "POST", "/api/ingest", &auth, body).contains(" 200 "));
            assert_eq!(days(&other), [5, 17]);
        }
        // On the app's own Hub, one of them is left out.
        let own = Hub::start(settings()).unwrap();
        let publish = || {
            let usage = LocalUsage::new("this-computer", usage);
            own.publish(usage, Utc::now(), false);
            own.settle();
        };
        publish();
        assert_eq!(days(&own), [5, 17]);
        assert!(send(&own, "POST", "/api/ingest", &auth, &agent).contains(" 200 "));
        assert_eq!(days(&own), [5, 17]);
        own.leave_out_local();
        own.settle();
        assert_eq!(days(&own), [5, 17]);
        own.remove_device("this-computer");
        publish();
        assert_eq!(days(&own), [5, 17]);
    }

    #[test]
    fn the_days_of_a_tool_that_only_the_app_tracks_stay_while_the_agent_sends() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let today = Local::now().date_naive();
        let [yesterday, tomorrow] = [today.pred_opt().unwrap(), today.succ_opt().unwrap()];
        let row = |day: NaiveDate, codex: u64, cursor: u64| {
            let mut row = json!({
                "date": day, "tokens": codex + cursor, "unpricedTokens": codex, "cost": 0.5,
                "perClient": {"codex": {"tokens": codex, "unpricedTokens": codex}},
            });
            if cursor > 0 {
                row["perClient"]["cursor"] =
                    json!({"tokens": cursor, "unpricedTokens": 0, "cost": 0.5});
            } else {
                row.as_object_mut().unwrap().remove("cost");
            }
            row
        };
        let body = |day: NaiveDate, tracked: &[&str], rows: &[Value]| {
            let last = rows.last().unwrap();
            let clients = last["perClient"].as_object().unwrap().iter();
            let clients: Value = clients
                .map(|(id, fields)| (id.clone(), fields["tokens"].clone()))
                .collect();
            json!({
                "deviceId": "this-computer", "trackedClients": tracked, "historyAvailable": true,
                "today": {"totalTokens": last["tokens"], "clients": clients},
                "periodWindows": hub_wire::period_windows(day),
                "history": {"daily": rows, "monthly": []},
            })
        };
        let app = body(
            today,
            &["codex", "cursor"],
            &[row(yesterday, 5, 100), row(today, 17, 200)],
        );
        let agent = body(
            today,
            &["codex"],
            &[row(yesterday, 5, 0), row(today, 17, 0)],
        );
        let read = || json_reply(&response(&hub, "GET", "/api/history", &auth)).1;
        let days = |history: &Value| {
            let rows = history["daily"].as_array().unwrap().iter();
            rows.map(|row| {
                (
                    row["tokens"].as_u64().unwrap(),
                    row["unpricedTokens"].as_u64().unwrap(),
                    row["cost"].as_f64(),
                )
            })
            .collect::<Vec<_>>()
        };
        for sent in [&app, &agent, &agent, &app, &agent] {
            assert!(send(&hub, "POST", "/api/ingest", &auth, sent).contains(" 200 "));
            let history = read();
            assert_eq!(days(&history), [(105, 5, Some(0.5)), (217, 17, Some(0.5))]);
            assert_eq!(history["coverage"]["through"], json!(today));
            let cursor = &history["daily"][0]["perClient"]["cursor"];
            assert_eq!(
                cursor,
                &json!({"tokens": 100, "unpricedTokens": 0, "cost": 0.5})
            );
        }
        // After midnight, the agent knows nothing of the other tool on the new day.
        let rows = [row(yesterday, 5, 0), row(today, 17, 0), row(tomorrow, 3, 0)];
        let next = body(tomorrow, &["codex"], &rows);
        for _ in 0..2 {
            assert!(send(&hub, "POST", "/api/ingest", &auth, &next).contains(" 200 "));
            let devices = json_reply(&response(&hub, "GET", "/api/devices", &auth)).1;
            let device = &devices["devices"][0];
            assert_eq!(
                days(&device["history"]),
                [(105, 5, Some(0.5)), (217, 17, Some(0.5)), (3, 3, None)]
            );
            // Its own day has the same total in both places.
            assert!(device["historyThrough"].is_null());
        }
    }

    #[test]
    fn the_limits_of_every_device_reach_the_readers() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let v4 = format!("{auth}X-Token-Monitor-Stream: 4\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let usage = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish_and_wait(&usage, Utc::now(), false);
        let read = |path: &str| json_reply(&response(&hub, "GET", path, &auth)).1;
        // A Hub without limits doesn't say that every device has none.
        assert!(read("/api/stats").get("limits").is_none());
        let limits = |used: u32, at: DateTime<Utc>| {
            json!({"updatedAt":at.to_rfc3339(), "providers":[{
                "provider":"claude", "accountKey":format!("sha256:{}", "a".repeat(64)),
                "status":"ok", "source":"oauth", "updatedAt":at.to_rfc3339(),
                "windows":[{"kind":"session","usedPercent":used}],
            }]})
        };
        let now = Utc::now();
        hub.share_limits(limits(10, now - TimeDelta::minutes(1)));
        hub.settle();
        let stats = read("/api/stats");
        let own = &stats["limits"]["providers"][0];
        assert_eq!(own["windows"][0]["usedPercent"], 10);
        assert_eq!(own["sourceDeviceId"], LOCAL_DEVICE_ID);
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &v4));
        read_event(&mut stream, "snapshot");
        hub.publish_and_wait(&usage, Utc::now(), false);
        let clocks = read_event(&mut stream, "freshness");
        let updated = &clocks["stats"]["updatedAt"];
        assert_eq!(&clocks["stats"]["limits"], &json!({"updatedAt":updated}));

        let peer = json!({"deviceId":"peer","today":{"totalTokens":17},"limits":limits(30, now)});
        assert!(send(&hub, "POST", "/api/ingest", &auth, &peer).contains(" 200 "));
        let usage_only = json!({"deviceId":"peer","today":{"totalTokens":18}});
        assert!(send(&hub, "POST", "/api/ingest", &auth, &usage_only).contains(" 200 "));
        let stats = read("/api/stats");
        let rows = stats["limits"]["providers"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["windows"][0]["usedPercent"], 30);
        assert_eq!(rows[0]["sourceDeviceId"], "peer");
        for devices in [&stats["devices"], &read("/api/devices")["devices"]] {
            let used = |id: &str| {
                let mut devices = devices.as_array().unwrap().iter();
                let device = devices.find(|device| device["deviceId"] == id).unwrap();
                device["limits"]["providers"][0]["windows"][0]["usedPercent"].clone()
            };
            assert_eq!(
                [used(LOCAL_DEVICE_ID), used("peer")],
                [json!(10), json!(30)]
            );
        }
        hub.remove_device("peer");
        hub.settle();
        let rows = read("/api/stats")["limits"]["providers"].clone();
        assert_eq!(rows[0]["sourceDeviceId"], LOCAL_DEVICE_ID);
    }

    #[test]
    fn the_devices_share_one_list_of_subscriptions() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let v4 = format!("{auth}X-Token-Monitor-Stream: 4\r\n");
        let profile = tempfile::tempdir().unwrap();
        let start = || {
            let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
            Hub::start(settings.in_profile(profile.path())).unwrap()
        };
        let (old, new) = ("/api/subscriptions", "/api/v2/subscriptions");
        let read = |hub: &Hub| json_reply(&response(hub, "GET", old, &auth));
        let write = |hub: &Hub, body: Value| json_reply(&send(hub, "PUT", new, &auth, &body));
        let hub = start();
        for (method, path) in [("GET", old), ("PUT", old), ("PUT", new)] {
            assert_eq!(json_reply(&response(&hub, method, path, "")).0, 401);
        }
        let empty = json!({"ok":true,"version":2,"updatedAt":"","subscriptions":[]});
        assert_eq!(read(&hub), (200, empty));
        let peer = json!({"deviceId":"peer","today":{"totalTokens":17}});
        assert!(send(&hub, "POST", "/api/ingest", &auth, &peer).contains(" 200 "));
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &v4));
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut head).unwrap(), 0);
        }
        // A reverse proxy passes each update on instead of collecting them.
        assert!(head.contains("x-accel-buffering: no"), "{head}");
        let first = read_event(&mut stream, "snapshot");
        assert_eq!(first["stats"]["subscriptionsUpdatedAt"], "");

        let record = json!({"id":"sub_1","provider":"Codex","amountMinor":2000,"currency":"usd",
            "startDate":"2026-01-31","unknown":true});
        let (status, written) = write(&hub, json!({"subscriptions":[record],"baseUpdatedAt":""}));
        assert_eq!((status, &written["ok"]), (200, &json!(true)));
        assert_eq!(written["subscriptions"][0]["provider"], "codex");
        assert_eq!(read(&hub).1, written);
        // The other devices hear about it, but not what is in it.
        let update = read_event(&mut stream, "stats");
        assert_eq!(update["reason"], "subscriptions");
        assert_eq!(
            update["stats"]["subscriptionsUpdatedAt"],
            written["updatedAt"]
        );
        assert!(!update.to_string().contains("sub_1"));

        // A device with an older copy can't erase what was added since.
        for base in ["", "2020-01-01T00:00:00.000Z"] {
            let (status, conflict) = write(&hub, json!({"subscriptions":[],"baseUpdatedAt":base}));
            assert_eq!((status, &conflict["error"]), (409, &json!("stale_write")));
            assert_eq!(conflict["subscriptions"], written["subscriptions"]);
            assert_eq!(conflict["updatedAt"], written["updatedAt"]);
        }
        let base = &written["updatedAt"];
        let mut foreign = record.clone();
        foreign["periods"] = json!([{"startDate":"2026-01-01","currency":"XYZ"}]);
        for refused in [
            json!({"baseUpdatedAt":base}),
            json!({"subscriptions":{},"baseUpdatedAt":base}),
            json!({"subscriptions":[foreign],"baseUpdatedAt":base}),
            json!([]),
        ] {
            assert_eq!(write(&hub, refused).0, 400);
        }
        let earlier = json!({"subscriptions":[],"baseUpdatedAt":base});
        let (status, answer) = json_reply(&send(&hub, "PUT", old, &auth, &earlier));
        assert_eq!((status, &answer["error"]), (426, &json!("client_outdated")));
        assert_eq!(read(&hub).1, written);

        drop(hub);
        let hub = start();
        assert_eq!(read(&hub).1, written);
        // Clearing the list on purpose works, and every version is later than the last.
        let mut version = written["updatedAt"].as_str().unwrap().to_owned();
        for list in [
            json!([]),
            json!([record, "nope", {"provider":""}]),
            json!([]),
        ] {
            let (status, next) = write(&hub, json!({"subscriptions":list,"baseUpdatedAt":version}));
            assert_eq!(status, 200);
            let next = next["updatedAt"].as_str().unwrap().to_owned();
            assert!(next > version);
            version = next;
        }

        drop(hub);
        let file = profile.path().join(subscriptions::FILE);
        std::fs::write(&file, "{\"version\":2").unwrap();
        let hub = start();
        assert_eq!(read(&hub).0, 500);
        assert_eq!(
            write(&hub, json!({"subscriptions":[],"baseUpdatedAt":""})).0,
            500
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), "{\"version\":2");
        assert!(send(&hub, "POST", "/api/ingest", &auth, &peer).contains(" 200 "));
        let stats = json_reply(&response(&hub, "GET", "/api/stats", &auth)).1;
        assert!(stats.get("subscriptionsUpdatedAt").is_none());
    }

    #[test]
    fn a_replaced_secret_stops_at_once_while_the_hub_is_busy() {
        let old = format!("Authorization: Bearer {SECRET}\r\n");
        let new = "Authorization: Bearer new-test-secret\r\n";
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let peer = |id: &str| json!({"deviceId":id,"today":{"totalTokens":17}});
        assert!(send(&hub, "POST", "/api/ingest", &old, &peer("before")).contains(" 200 "));
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &old));
        read_event(&mut stream, "snapshot");

        // A change that started with the earlier secret must not bring it back.
        let (started, running) = std::sync::mpsc::channel();
        let (finish, finished) = std::sync::mpsc::channel::<()>();
        hub.queue(move |state| {
            state.change(|_, _| {
                started.send(()).unwrap();
                finished.recv().is_ok()
            });
        });
        running.recv().unwrap();
        hub.replace_secret("new-test-secret");
        let mut rest = String::new();
        stream.read_to_string(&mut rest).unwrap();
        assert!(!rest.contains("event:"));
        assert!(response(&hub, "GET", "/api/stats", &old).starts_with("HTTP/1.1 401"));
        assert!(response(&hub, "GET", "/api/stats", new).starts_with("HTTP/1.1 200"));
        finish.send(()).unwrap();
        // This upload can come before the queued change, which must keep it.
        assert!(send(&hub, "POST", "/api/ingest", new, &peer("after")).contains(" 200 "));
        hub.settle();
        assert!(response(&hub, "GET", "/api/stats", &old).starts_with("HTTP/1.1 401"));
        let devices = response(&hub, "GET", "/api/devices", new);
        assert!(devices.contains("after") && !devices.contains("before"));
    }

    #[test]
    fn removed_titles_and_devices_are_not_served_while_the_hub_is_busy() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let profile = tempfile::tempdir().unwrap();
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let settings = settings
            .in_profile(profile.path())
            .with_session_titles(true);
        let hub = Hub::start(settings).unwrap();
        let accepted = |method: &str, path: &str, body: &Value| {
            // Setup flushes files before replying. Keep the short deadline for the removal reads.
            let answer =
                send_with_timeout(&hub, method, path, &auth, body, Duration::from_secs(60));
            assert!(
                answer.starts_with("HTTP/1.1 200"),
                "{method} {path}: {answer}"
            );
        };
        let now = Utc::now();
        let stamp = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let last = now.date_naive();
        let first = last - chrono::Days::new(6);
        let revision = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        accepted(
            "PUT",
            "/api/sync/titles/peer",
            &json!({"enabled":true,"owner":"00000000-0000-4000-8000-000000000001","claim":true}),
        );
        accepted(
            "POST",
            "/api/ingest",
            &json!({"deviceId":"peer","updatedAt":stamp,"periodWindows":{"today":{"key":last}},
                "today":{"totalTokens":7}}),
        );
        accepted(
            "PUT",
            "/api/fixed-ranges?deviceId=peer",
            &json!({"observedAt":stamp,"revision":revision,"page":0,"totalPages":1,
                "sessionTitleSyncGeneration":1,
                "ranges":{"last7":{"start":first,"end":last,"totals":{"totalTokens":7},
                    "sessions":1,"projects":0,"firstPage":0,"pageCount":1}},
                "rows":[["last7","sessions","codex:one",{"client":"codex","sessionId":"one",
                    "totalTokens":7,"title":"Generated title"}]]}),
        );
        let pages = format!("/api/fixed-ranges?deviceId=peer&revision={revision}&page=0");
        let served = response(&hub, "GET", &pages, &auth);
        assert!(served.contains("Generated title"), "{served}");

        let stop_titles: fn(&Hub) = |hub| hub.accept_session_titles(false);
        for (removed, remove) in [
            ("Generated title", stop_titles),
            ("totalTokens", |hub| hub.remove_device("peer")),
        ] {
            let uploads = hub.uploads.lock().unwrap();
            remove(&hub);
            let mut waiting = request(&hub, "GET", &pages, &auth);
            thread::sleep(Duration::from_millis(50));
            assert!(hub.removing());
            drop(uploads);
            let mut answer = String::new();
            waiting.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 ") && !answer.contains(removed));
            hub.settle();
            assert!(!hub.removing());
        }
    }

    #[test]
    fn live_sessions_have_their_titles_only_while_the_device_shares_them() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let profile = tempfile::tempdir().unwrap();
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let settings = settings.in_profile(profile.path());
        let hub = Hub::start(settings.with_session_titles(true)).unwrap();
        let accepted = |method: &str, path: &str, body: &Value| {
            let answer = send(&hub, method, path, &auth, body);
            assert!(answer.starts_with("HTTP/1.1 200"), "{path}: {answer}");
        };
        accepted(
            "PUT",
            "/api/sync/titles/peer",
            &json!({"enabled":true,"owner":"00000000-0000-4000-8000-000000000001","claim":true}),
        );
        let now = Utc::now();
        let today = now.date_naive();
        let stamp = |step: i64| {
            let at = now + TimeDelta::milliseconds(step);
            at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        };
        let upload = |step: i64, ends: i64, titles: bool| {
            let row = json!({"client":"codex","sessionId":"one","totalTokens":7,
                "title":"Never from here"});
            let body = json!({"deviceId":"peer","updatedAt":stamp(step),"sessionTitlesShared":titles,
                "periodWindows":{"today":{"key":today,"endsAt":now + TimeDelta::hours(ends)}},
                "periods":{"today":{"totalTokens":7,"sessions":{"codex:one":row}}}});
            accepted("POST", "/api/ingest", &body);
        };
        let pages = |step: i64, revision: u32| {
            let days = (0..31).rev().map(|back| {
                let day = today - chrono::Days::new(back);
                let used = u64::from(back == 0);
                let entry = json!({"start":day,"end":day,"totals":{"totalTokens":7 * used},
                    "sessions":used,"projects":0,"firstPage":0,"pageCount":used});
                (day.to_string(), entry)
            });
            let days: serde_json::Map<_, _> = days.collect();
            let body = json!({"observedAt":stamp(step),"page":0,"totalPages":1,
                "revision":format!("{revision:08}-aaaa-4aaa-8aaa-aaaaaaaaaaaa"),
                "sessionTitleSyncGeneration":1,"ranges":days,
                "rows":[[today,"sessions","codex:one",{"client":"codex","sessionId":"one",
                    "totalTokens":7,"title":"Generated title"}]]});
            accepted("PUT", "/api/fixed-ranges?deviceId=peer", &body);
        };
        let device = || {
            let (_, stats) = json_reply(&response(&hub, "GET", "/api/stats", &auth));
            assert!(!stats.to_string().contains("Never from here"));
            let peers = stats["devices"].as_array().unwrap();
            let peer = peers
                .iter()
                .find(|peer| peer["deviceId"] == "peer")
                .unwrap();
            assert!(peer.get("sessionDetailsOmitted").is_none(), "{peer}");
            peer.clone()
        };
        let titled = || {
            let row = &device()["periods"]["today"]["sessions"]["codex:one"];
            assert_eq!(row["totalTokens"], 7);
            row["title"] == "Generated title"
        };

        upload(0, 1, true);
        assert!(!titled());
        pages(0, 1);
        assert!(titled());
        // The next upload comes before its pages.
        upload(1, 1, true);
        assert!(titled());
        upload(2, 1, true);
        assert!(titled());
        upload(3, 1, false);
        assert!(!titled());
        upload(4, 1, true);
        assert!(!titled());
        pages(4, 2);
        assert!(titled());
        upload(5, 1, true);
        hub.accept_session_titles(false);
        hub.settle();
        assert!(!titled());

        // A day that has ended isn't there at all, and its pages don't bring it back.
        upload(6, -1, false);
        assert!(device()["periods"].get("today").is_none());
    }

    #[test]
    fn devices_are_there_after_a_restart_and_only_with_what_they_share() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let profile = tempfile::tempdir().unwrap();
        let start = |secret: &str| {
            let settings = HubSettings::new("127.0.0.1:0", secret.into()).unwrap();
            Hub::start(settings.in_profile(profile.path())).unwrap()
        };
        let file = profile.path().join("hub-devices.json");
        let written = || std::fs::read_to_string(&file).unwrap_or_default();
        let now = Utc::now();
        let today = Local::now().date_naive();
        let upload = |hub: &Hub, id: &str, sessions: bool| {
            let mut body = json!({"deviceId":id,"updatedAt":now,"syncUploadIntervalMs":600_000,
                "clientStatus":{"codex":"active","C:/private":"active"},
                "clientHealth":{"version":1,"clients":{"codex":{"data":"C:/private/log"}}},
                "periodWindows":{"today":{"key":today,"endsAt":now + TimeDelta::hours(1)}},
                "periods":{"today":{"totalTokens":7,
                    "modelThroughput":{"gpt-5.6-sol":{"timedTokens":5,"timedDurationMs":9}},
                    "sessions":{"codex:one":{"client":"codex","sessionId":"one","totalTokens":7}}}},
                "history":{"daily":[{"date":today,"tokens":7}]}});
            if !sessions {
                body["periods"]["today"]
                    .as_object_mut()
                    .unwrap()
                    .remove("sessions");
            }
            let answer = send(hub, "POST", "/api/ingest", &auth, &body);
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        };
        let stats = |hub: &Hub| json_reply(&response(hub, "GET", "/api/stats", &auth)).1;

        let hub = start(SECRET);
        upload(&hub, "one", true);
        upload(&hub, "two", true);
        let limits = json!({"deviceId":"one","updatedAt":now,"limitsOnly":true,"limits":{
            "updatedAt":now, "providers":[{"provider":"codex","status":"ok","updatedAt":now,
                "accountEmail":"private@example.com",
                "windows":[{"kind":"session","usedPercent":28,"windowMinutes":300}]}]}});
        send(&hub, "POST", "/api/ingest", &auth, &limits);
        let before = stats(&hub);
        drop(hub);
        assert!(!written().contains("private") && !written().contains(SECRET));
        let hub = start(SECRET);
        let after = stats(&hub);
        assert_eq!(before["periods"]["today"]["totalTokens"], 14);
        for field in ["periods", "historyPreview"] {
            assert_eq!(after[field], before[field]);
        }
        let limits = |stats: &Value| stats["limits"]["providers"][0]["windows"].clone();
        assert_eq!(limits(&before)[0]["usedPercent"], 28);
        assert_eq!(limits(&after), limits(&before));
        let device = &after["devices"][0];
        assert_eq!(device["syncUploadIntervalMs"], 600_000);
        assert_eq!(device["clientStatus"], json!({"codex":"active"}));
        let speed = &device["periods"]["today"]["modelThroughput"]["gpt-5.6-sol"];
        assert_eq!(*speed, json!({"timedTokens":5,"timedDurationMs":9}));

        // What a device takes back, and a device that is removed, leave the file at once.
        assert_eq!(written().matches("codex:one").count(), 2);
        upload(&hub, "one", false);
        assert_eq!(written().matches("codex:one").count(), 1);
        hub.remove_device("two");
        hub.settle();
        assert!(!written().contains("codex:one") && !written().contains("two"));
        drop(hub);

        let hub = start("another-generated-hub-secret");
        let other = "Authorization: Bearer another-generated-hub-secret\r\n";
        let answer = response(&hub, "GET", "/api/stats", other);
        assert!(!answer.contains("\"one\""), "{answer}");
        drop(hub);
        assert!(!file.exists());
    }

    #[test]
    fn a_reader_that_can_take_it_gets_a_smaller_answer() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let models: serde_json::Map<_, _> = (0..200)
            .map(|id| (format!("model-{id}"), 1.into()))
            .collect();
        let body = json!({"deviceId":"one","today":{"totalTokens":200,"models":models}});
        send(&hub, "POST", "/api/ingest", &auth, &body);
        let get = |accept: &str| {
            let mut stream = request(&hub, "GET", "/api/stats", &format!("{auth}{accept}"));
            let mut answer = Vec::new();
            stream.read_to_end(&mut answer).unwrap();
            let end = answer
                .windows(4)
                .position(|part| part == b"\r\n\r\n")
                .unwrap();
            let head = String::from_utf8(answer[..end].to_vec()).unwrap();
            (head.to_lowercase(), answer[end + 4..].to_vec())
        };
        let (head, plain) = get("");
        assert!(!head.contains("content-encoding"));
        assert!(
            !get("Accept-Encoding: gzip;q=0\r\n")
                .0
                .contains("content-encoding")
        );
        let (head, packed) = get("Accept-Encoding: br, gzip\r\n");
        assert!(head.contains("content-encoding: gzip"), "{head}");
        assert!(packed.len() < plain.len() / 2);
        let mut text = Vec::new();
        flate2::read::GzDecoder::new(&*packed)
            .read_to_end(&mut text)
            .unwrap();
        let [text, plain] =
            [text, plain].map(|text| serde_json::from_slice::<Value>(&text).unwrap());
        assert_eq!(text["periods"], plain["periods"]);
    }

    #[test]
    fn an_upload_without_sessions_takes_the_earlier_ones_back() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let with_pages = format!("{auth}x-token-monitor-fixed-ranges: 1\r\n");
        let without_pages = format!("{auth}x-token-monitor-fixed-ranges: 0\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let now = Utc::now();
        let last = now.date_naive();
        let revision = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let stamp = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let summary = json!({"deviceId":"peer","updatedAt":stamp,
            "periodWindows":{"today":{"key":last}},"today":{"totalTokens":7}});
        let page = json!({"observedAt":stamp,"revision":revision,"page":0,"totalPages":1,
            "ranges":{"last7":{"start":last - chrono::Days::new(6),"end":last,
                "totals":{"totalTokens":7},"sessions":1,"projects":0,"firstPage":0,"pageCount":1}},
            "rows":[["last7","sessions","codex:one",
                {"client":"codex","sessionId":"one","totalTokens":7}]]});
        let ingest = |headers: &str| {
            let answer = send(&hub, "POST", "/api/ingest", headers, &summary);
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            json_reply(&answer).1
        };
        let known = || {
            let path = "/api/fixed-ranges?deviceId=peer";
            response(&hub, "GET", path, &auth).starts_with("HTTP/1.1 200")
        };
        // The app sends its pages again after an agent without any had a turn, also when neither
        // has seen new usage.
        for _ in 0..2 {
            assert_eq!(ingest(&with_pages)["fixedRangeRevision"], Value::Null);
            let answer = send(&hub, "PUT", "/api/fixed-ranges?deviceId=peer", &auth, &page);
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
            ingest(&with_pages);
            assert!(known());
            // An app that doesn't know its sessions yet sends only limits, without the header.
            ingest(&auth);
            assert!(known());
            ingest(&without_pages);
            assert!(!known());
            let devices = json_reply(&response(&hub, "GET", "/api/devices", &auth)).1;
            assert_eq!(devices["devices"][0]["periods"]["today"]["totalTokens"], 7);
        }
    }

    #[test]
    fn a_removal_just_before_quitting_is_saved() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let profile = tempfile::tempdir().unwrap();
        let start = || {
            let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
            let settings = settings.in_profile(profile.path());
            Hub::start(settings.with_session_titles(true)).unwrap()
        };
        let policy = "/api/sync/titles/peer";
        let owner = "00000000-0000-4000-8000-000000000001";
        let allow = json!({"enabled":true,"owner":owner,"claim":true});
        let hub = start();
        let answer = send(&hub, "PUT", policy, &auth, &allow);
        assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
        let permitted = |hub: &Hub| hub.latest.borrow().titles.permits("peer", Some(1));
        assert!(permitted(&hub));

        hub.queue(|_| thread::sleep(Duration::from_millis(300)));
        hub.remove_device("peer");
        drop(hub);
        assert!(!permitted(&start()));

        // Quitting doesn't wait for a change that hangs.
        let hub = start();
        let (_hold, held) = std::sync::mpsc::channel::<()>();
        hub.queue(move |_| held.recv().unwrap_or_default());
        let quit = Instant::now();
        drop(hub);
        assert!(quit.elapsed() < 2 * EXIT_WAIT);
    }

    #[test]
    fn a_removal_that_fails_answers_its_readers() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        hub.remove(|_, _| panic!("The removal fails"));
        let paths = ["/api/sync/content", "/api/all-time-projects?deviceId=peer"];
        for mut waiting in paths.map(|path| request(&hub, "GET", path, &auth)) {
            waiting.set_read_timeout(Some(2 * REMOVAL_WAIT)).unwrap();
            let mut answer = String::new();
            waiting.read_to_string(&mut answer).unwrap();
            assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        }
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
        hub.publish_and_wait(&snapshot, observed, false);
        let stats = response(&hub, "GET", "/api/stats", &auth);
        assert!(stats.contains("\"staleAfterMs\":1860000"));
        assert!(stats.contains("\"stale\":false"));
        hub.set_collection_interval(Duration::from_secs(5 * 60));
        hub.publish_and_wait(&snapshot, observed, false);
        let stats = response(&hub, "GET", "/api/stats", &auth);
        assert!(stats.contains("\"staleAfterMs\":600000"));
        assert!(stats.contains("\"stale\":true"));
    }

    #[test]
    fn quick_uploads_share_one_build_of_the_totals() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let minimal = format!("{auth}X-Token-Monitor-Response: minimal\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let upload = |headers: &str, device: &str, tokens: u64| {
            let body = json!({"deviceId":device,"today":{"totalTokens":tokens}});
            let answer = send(&hub, "POST", "/api/ingest", headers, &body);
            assert!(answer.contains(" 200 "), "{answer}");
            answer
        };
        let revision = || hub.latest.borrow().current().unwrap().update.revision;
        let total = || {
            let stats = response(&hub, "GET", "/api/stats", &auth);
            let body = stats.split_once("\r\n\r\n").unwrap().1;
            let stats: Value = serde_json::from_str(body).unwrap();
            stats["periods"]["today"]["totalTokens"].as_u64().unwrap()
        };
        // The first one is there at once.
        upload(&minimal, "one", 1);
        assert_eq!(revision(), 1);

        // A slow computer may need longer for eight uploads than the Hub waits.
        for tokens in 2..10 {
            upload(&minimal, "one", tokens);
        }
        assert_eq!(total(), 9);
        let built = revision();
        assert!((2..9).contains(&built), "{built}");
        assert!(!hub.latest.borrow().waiting);

        // An answer with the totals has this upload and those before it.
        upload(&minimal, "one", 20);
        let answer = upload(&auth, "two", 5);
        assert!(answer.contains(r#""totalTokens":25"#), "{answer}");
        assert!(revision() <= built + 2);
        thread::sleep(2 * UPLOAD_WAIT);
        assert!(revision() <= built + 2);
    }

    #[test]
    fn last_producer_removal_clears_receivers_before_local_collection() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let body = r#"{"deviceId":"only-peer","today":{"totalTokens":17}}"#;
        let headers = format!(
            "{auth}Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        let mut socket = request(&hub, "POST", "/api/ingest", &headers);
        socket.write_all(body.as_bytes()).unwrap();
        let mut result = String::new();
        socket.read_to_string(&mut result).unwrap();
        assert!(result.starts_with("HTTP/1.1 200"));

        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        let first = read_event(&mut stream, "snapshot");
        assert_eq!(first["stats"]["devices"][0]["deviceId"], "only-peer");
        let removed = response(&hub, "DELETE", "/api/devices/only-peer", &auth);
        assert!(removed.starts_with("HTTP/1.1 200"));
        let empty = read_event(&mut stream, "stats");
        assert_eq!(empty["stats"]["devices"], json!([]));
        assert_eq!(empty["stats"]["periods"], json!({}));
        assert_eq!(hub.latest.borrow().current().unwrap().update.revision, 2);
    }

    #[test]
    fn previous_day_peer_removal_leaves_an_empty_frame_for_reconnect() {
        let auth = format!("Authorization: Bearer {SECRET}\r\n");
        let hub = Hub::start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap()).unwrap();
        let today = Local::now().date_naive();
        change(&hub.latest, &hub.uploads, |latest, _| {
            let published = Arc::new(Published {
                stats: json!({"devices":[{"deviceId":"gone"}]}),
                devices: json!({"devices":[{"deviceId":"gone"}]}),
                history: Value::Null,
            });
            let update = StreamUpdate::new(&published.stats, Utc::now(), None);
            latest.frame = Some(Arc::new(Frame {
                day: today.pred_opt().unwrap(),
                published,
                update,
            }));
            assert!(latest.refresh(today, Utc::now(), &uploads::Uploads::default()));
            true
        });
        let mut stream = BufReader::new(request(&hub, "GET", "/api/stats/stream", &auth));
        let first = read_event(&mut stream, "snapshot");
        assert_eq!(first["stats"]["devices"], json!([]));
    }
}
