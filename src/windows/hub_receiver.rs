mod account_sync;
mod name_removal;
mod profiles;
mod sessions_view;
mod shared_automatic;
mod shared_form;
mod shared_settings_view;
mod sync_view;
mod title_sharing;

use crate::hub::limits::SharedLimits;
use crate::hub::subscriptions::Exchange;
use crate::hub::{DeviceSummary, LOCAL_DEVICE_ID};
use crate::hub_client::{Connection, Endpoint, NamedRange, Offer, State, Status, UploadStatus};
use crate::usage::SessionSharing;
use account_sync::AccountSync;
pub(super) use account_sync::{Identity as AccountIdentity, Provider as AccountProvider};
use eframe::egui::{Context, Ui};
use name_removal::NameRemoval;
use profiles::Profiles;
use serde::Deserialize;
use sessions_view::SessionsView;
pub(super) use shared_settings_view::Command as SharedCommand;
use shared_settings_view::SharedSettingsView;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
pub(super) use sync_view::{
    AGE_REFRESH, Devices, SPEND, ask_for_titles, lifetime_history_row, online, spend_row, synced,
    this_icon,
};
use title_sharing::Sharing;
use zeroize::{Zeroize, Zeroizing};

use super::billing::Link;
use super::keyring_gate::Gate;
use super::{BenchmarkEvent, emit_benchmark};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(super) enum Command {
    Save {
        id: Option<u64>,
        name: String,
        address: String,
        #[serde(default)]
        second: String,
        secret: String,
    },
    Select {
        id: u64,
    },
    Remove {
        id: u64,
    },
    ShareUsage {
        enabled: bool,
    },
    ShareSpend {
        enabled: bool,
    },
    ShareLifetimeHistory {
        enabled: bool,
    },
    ShareSessions {
        enabled: bool,
    },
    ShareDetails {
        enabled: bool,
    },
    ShareProjects {
        enabled: bool,
    },
    ShareTitles {
        enabled: bool,
    },
    UploadInterval {
        minutes: u8,
    },
    /// Opens the connection editor for a saved Hub, or for a new one.
    Edit {
        id: Option<u64>,
    },
    Inspect,
}

#[derive(Deserialize)]
pub(super) struct SessionSelection {
    device: Option<String>,
    range: NamedRange,
    #[serde(default)]
    titles: bool,
}

pub(super) struct Receiver {
    profiles: Profiles,
    address: String,
    /// The other address of the same Hub.
    second: String,
    secret: Zeroizing<String>,
    name: String,
    editing: Option<u64>,
    adding: bool,
    /// The choice in the form to send the usage of this computer, on for a new Hub.
    share: bool,
    managed: Option<u64>,
    active: Option<u64>,
    error: Option<&'static str>,
    connection: Option<Connection>,
    endpoint: Option<Endpoint>,
    state: State,
    build: sync_view::BuildCheck,
    route: [&'static str; 2],
    reported: (State, Option<u64>),
    remote_removal: Option<(String, Instant)>,
    hosted_removal: Option<(String, Instant)>,
    confirm_titles: bool,
    dashboard_history: DashboardHistory,
    sessions: SessionsView,
    shared: SharedSettingsView,
    automatic: shared_automatic::Automatic,
    accounts: AccountSync,
    title_sharing: Sharing,
    name_removal: NameRemoval,
    /// What is typed as the device ID of this computer.
    device_id: Option<String>,
    /// Titles are off on this computer, so none are sent or shown.
    titles_hidden: bool,
    outbound: Option<(u64, u64, [bool; 4])>,
    uploaded: Option<Uploaded>,
    /// How long the Hub can keep its totals while the scans for new ones are missing.
    totals_due: Option<Instant>,
    outbound_connection: uuid::Uuid,
    own_hub: Option<SocketAddr>,
    waiting: Option<Waiting>,
    gate: Gate,
}

/// Three scans add to the summary and each can run for 30 seconds. The wait ends after
/// that, so that a failing scan can't stop uploads.
const TOTALS_WAIT: Duration = Duration::from_secs(90);

/// What the scans have added to a usage summary so far.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Summary {
    Complete,
    /// This Month and All Time are there, but another scan is missing.
    Partial,
    TodayOnly,
}

impl Summary {
    pub(super) fn new(complete: bool, month: bool, all_time: bool) -> Self {
        match (complete, month && all_time) {
            (true, _) => Self::Complete,
            (false, true) => Self::Partial,
            (false, false) => Self::TodayOnly,
        }
    }
}

/// The last usage summary sent, with its connection and sharing choices.
#[derive(Clone, Copy)]
struct Uploaded {
    at: Instant,
    epoch: u64,
    choices: [bool; 4],
    complete: bool,
}

/// What goes on once the keyring of this computer has answered.
enum Waiting {
    Resume,
    Save,
    Select(u64),
}

#[derive(Default)]
struct DashboardHistory {
    source: Option<uuid::Uuid>,
    key: Option<crate::hub_client::DeviceHistoryKey>,
    requested: bool,
    ready: Option<Arc<crate::hub::history::dashboard::DeviceHistories>>,
    retry: Option<Instant>,
}

impl Receiver {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        let profiles = Profiles::open(root);
        let mut receiver = Self {
            managed: profiles.selected(),
            profiles,
            address: String::new(),
            second: String::new(),
            secret: Zeroizing::new(String::new()),
            name: String::new(),
            editing: None,
            adding: false,
            share: true,
            active: None,
            error: None,
            connection: None,
            endpoint: None,
            state: State::default(),
            build: sync_view::BuildCheck::default(),
            route: ["none"; 2],
            reported: (State::default(), None),
            remote_removal: None,
            hosted_removal: None,
            confirm_titles: false,
            dashboard_history: DashboardHistory::default(),
            sessions: SessionsView::default(),
            shared: SharedSettingsView::default(),
            automatic: shared_automatic::Automatic::open(root),
            accounts: AccountSync::open(root),
            title_sharing: Sharing::default(),
            name_removal: NameRemoval::default(),
            device_id: None,
            titles_hidden: false,
            outbound: None,
            uploaded: None,
            totals_due: None,
            outbound_connection: uuid::Uuid::nil(),
            own_hub: None,
            waiting: None,
            gate: Gate::default(),
        };
        receiver.resume(ctx);
        receiver
    }

    /// Connects to the Hub of the last run.
    fn resume(&mut self, ctx: &Context) {
        if !Gate::is_open() && self.profiles.resumes_on_startup() {
            self.waiting = Some(Waiting::Resume);
            return;
        }
        match self.profiles.resume() {
            Ok(Some((id, endpoint))) => self.start(endpoint, Some(id), ctx),
            Ok(None) => (),
            Err(error) => self.error = Some(error),
        }
    }

    /// Goes on with what had to wait for the keyring.
    fn poll_keyring(&mut self, ctx: &Context) {
        let create = matches!(self.waiting, Some(Waiting::Save));
        if self.waiting.is_none() || !self.gate.answered(ctx, create) {
            return;
        }
        // Without the key each of these says why it can't go on.
        match self.waiting.take() {
            Some(Waiting::Resume) => match self.profiles.resume() {
                Ok(Some((id, endpoint))) => self.start(endpoint, Some(id), ctx),
                Ok(None) => (),
                Err(error) => self.error = Some(error),
            },
            Some(Waiting::Save) => self.save_now(ctx),
            Some(Waiting::Select(id)) => self.select_now(id, ctx),
            None => (),
        }
    }

    /// The Hub whose list of subscriptions this app shows. The Hub it runs itself is not one.
    pub(super) fn subscriptions(&self, own_hub: Option<SocketAddr>) -> Option<Link> {
        let own = own_hub.zip(self.connection.as_ref());
        if own.is_some_and(|(address, connection)| connection.sends_to(address)) {
            return None;
        }
        let snapshot = self.state.snapshot.as_ref();
        Some(Link {
            hub: self.profiles.subscription_scope(self.active?)?,
            version: snapshot.and_then(|snapshot| snapshot.subscriptions_version.clone()),
            online: self.connection.is_some() && self.state.status == Status::Connected,
            epoch: snapshot.map_or(0, |snapshot| snapshot.connection_epoch),
        })
    }

    pub(super) fn exchange_subscriptions(&self, exchange: Exchange) -> bool {
        let connection = self.connection.as_ref();
        connection.is_some_and(|connection| connection.exchange_subscriptions(exchange))
    }

    pub(super) fn state(&self) -> &State {
        &self.state
    }

    pub(super) fn route(&self) -> [&'static str; 2] {
        self.route
    }

    fn sending_to_own_hub(&self) -> bool {
        self.own_hub.is_some_and(|address| {
            self.connection
                .as_ref()
                .is_some_and(|connection| connection.sends_to(address))
        })
    }

    /// Whether this computer is connected to a Hub, or tries to be.
    pub(super) fn in_use(&self) -> bool {
        self.connection.is_some()
    }

    pub(super) fn dashboard_devices(
        &self,
        hosted: Option<std::net::SocketAddr>,
    ) -> Option<super::dashboard_window::DeviceFeed> {
        let connection = self.connection.as_ref()?;
        if hosted.is_some_and(|address| connection.sends_to(address))
            || !matches!(self.state.status, Status::Connected | Status::Reconnecting)
        {
            return None;
        }
        let snapshot = self.state.snapshot.as_ref()?;
        Some(super::dashboard_window::DeviceFeed {
            source: super::dashboard_window::DeviceSource::Connected(self.outbound_connection),
            local_id: Some(self.profiles.computer().into()),
            devices: Arc::clone(&snapshot.devices),
            published_at: snapshot.published_at,
            ready: self.state.status == Status::Connected,
        })
    }

    /// The limits from the other computers. The Hub this app runs itself has them already.
    pub(super) fn limits(&self, own_hub: Option<SocketAddr>) -> Option<&SharedLimits> {
        let connection = self.connection.as_ref()?;
        let own = own_hub.is_some_and(|address| connection.sends_to(address));
        let snapshot = self.state.snapshot.as_ref().filter(|_| !own)?;
        Some(&snapshot.limits)
    }

    pub(super) fn dashboard_limits(&self, source: uuid::Uuid) -> Option<&SharedLimits> {
        if self.outbound_connection != source || self.state.status != Status::Connected {
            return None;
        }
        Some(&self.state.snapshot.as_ref()?.limits)
    }

    pub(super) fn dashboard_history(
        &mut self,
        needed: bool,
        ctx: &Context,
    ) -> Option<Arc<crate::hub::history::dashboard::DeviceHistories>> {
        let cache = &mut self.dashboard_history;
        let request = self
            .connection
            .as_ref()
            .zip(self.state.snapshot.as_ref())
            .filter(|_| needed && self.state.status == Status::Connected);
        let Some((connection, snapshot, key)) = request.and_then(|(connection, snapshot)| {
            Some((connection, snapshot, snapshot.dashboard_history_key()?))
        }) else {
            *cache = DashboardHistory::default();
            return None;
        };
        if cache.source != Some(self.outbound_connection) || cache.key.as_ref() != Some(&key) {
            *cache = DashboardHistory {
                source: Some(self.outbound_connection),
                key: Some(key.clone()),
                ..DashboardHistory::default()
            };
        }
        let now = Instant::now();
        while let Some((reported, reply)) = connection.dashboard_history_reply() {
            if reported != key || !cache.requested {
                continue;
            }
            cache.requested = false;
            cache.ready = reply
                .ok()
                .filter(|history| history.matches(&snapshot.devices));
            if cache.ready.is_none() {
                cache.retry = Some(now + Duration::from_secs(2));
            }
        }
        if cache.ready.is_none() && !cache.requested {
            if cache.retry.is_none_or(|retry| now >= retry) {
                cache.requested = connection.fetch_dashboard_history(key);
            }
            if !cache.requested {
                ctx.request_repaint_after(cache.retry.map_or(Duration::from_secs(1), |retry| {
                    retry
                        .saturating_duration_since(now)
                        .max(Duration::from_millis(100))
                }));
            }
        }
        cache.ready.clone()
    }

    pub(super) fn downloads_history(&self) -> bool {
        self.active
            .is_some_and(|id| self.profiles.downloads_history(id))
    }

    /// Reuses an answer requested by an existing view without making another request.
    pub(super) fn cached_dashboard_history(
        &self,
    ) -> Option<Arc<crate::hub::history::dashboard::DeviceHistories>> {
        let cache = &self.dashboard_history;
        let ready = cache.ready.as_ref()?;
        let snapshot = self.state.snapshot.as_ref()?;
        (cache.source == Some(self.outbound_connection)
            && cache.key == snapshot.dashboard_history_key())
        .then(|| Arc::clone(ready))
    }

    pub(super) fn endpoint(&self) -> Option<Endpoint> {
        self.endpoint.clone()
    }

    /// Whether the first answer about the history of the devices is still on its way.
    pub(super) fn reads_dashboard_history(&self) -> bool {
        self.dashboard_history.requested && self.dashboard_history.retry.is_none()
    }

    /// Takes the typed device ID. `hosted` has the devices of the Hub in this app.
    fn save_device_id(&mut self, hosted: &[DeviceSummary], ctx: &Context) -> bool {
        let Some(id) = self.device_id.take() else {
            return false;
        };
        let id = id.trim();
        let old = self.computer().to_owned();
        let mut others = self.devices().iter().chain(hosted);
        if id != old && others.any(|row| row.id == id) && !self.profiles.removes_device(id) {
            self.error = Some("Another device already has this ID.");
            self.device_id = Some(id.to_owned());
            return false;
        }
        let titles = self
            .active
            .filter(|id| self.title_sharing.enabled(&self.profiles, *id));
        self.error = self.profiles.choose_id(id).err();
        if self.error.is_some() {
            self.device_id = Some(id.to_owned());
        }
        if self.computer() == old {
            return false;
        }
        if let Some(id) = titles {
            self.title_sharing.change(&mut self.profiles, id, true);
        }
        // Uploads under the old ID end before the Hub removes that device.
        if let Some(id) = self.active {
            self.select(id, ctx);
        }
        true
    }

    fn share_usage(&mut self, enabled: bool) {
        let Some(id) = self.active else {
            return;
        };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_usage(id, enabled) {
            self.error = Some(error);
            if !enabled {
                self.profiles.suspend_lifetime_history(id);
                self.title_sharing.change(&mut self.profiles, id, false);
            }
        }
        if !enabled {
            self.cancel_upload();
        }
    }

    fn share_spend(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_spend(id, enabled) {
            self.error = Some(error);
        }
        // With a yes, the next upload doesn't wait either.
        self.cancel_upload();
    }

    fn share_lifetime_history(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_lifetime_history(id, enabled) {
            self.error = Some(error);
        }
        self.cancel_upload();
    }

    pub(super) fn shares_lifetime_history(&self) -> bool {
        self.active
            .is_some_and(|id| self.profiles.shares_lifetime_history(id))
    }

    fn share_sessions(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_sessions(id, enabled) {
            self.error = Some(error);
            if !enabled {
                self.title_sharing.change(&mut self.profiles, id, false);
            }
        }
        if !enabled {
            self.cancel_upload();
        }
    }

    fn share_details(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_details(id, enabled) {
            self.error = Some(error);
        }
        if !enabled {
            self.cancel_upload();
        }
    }

    fn share_projects(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        if let Err(error) = self.profiles.share_projects(id, enabled) {
            self.error = Some(error);
        }
        if !enabled {
            self.cancel_upload();
        }
    }

    fn share_titles(&mut self, enabled: bool) {
        let Some(id) = self.active else { return };
        if enabled && self.sending_to_own_hub() {
            return;
        }
        self.title_sharing.change(&mut self.profiles, id, enabled);
        if !enabled {
            self.cancel_upload();
        }
    }

    fn cancel_upload(&mut self) {
        self.outbound = None;
        self.uploaded = None;
        // What is still shared replaces the old summary without a wait.
        self.totals_due = Some(Instant::now());
        if let Some(connection) = &self.connection {
            connection.offer_usage(None);
        }
    }

    /// The device ID of this computer, which an agent on it uses too.
    pub(super) fn computer(&self) -> &str {
        self.profiles.computer()
    }

    /// The connected Hub that this computer's usage goes to, unless it is the one in this app.
    pub(super) fn shares_usage(&self, own_hub: Option<SocketAddr>) -> Option<&str> {
        let connection = self.connection.as_ref()?;
        let own = own_hub.is_some_and(|address| connection.sends_to(address));
        self.local_device().filter(|_| !own)?;
        Some(connection.hub_name())
    }

    pub(super) fn shares_sessions(&self, own_hub: Option<SocketAddr>) -> bool {
        self.state.status == Status::Connected
            && self
                .active
                .is_some_and(|id| self.profiles.shares_sessions(id))
            && self.connection.as_ref().is_some_and(|connection| {
                !own_hub.is_some_and(|address| connection.sends_to(address))
            })
    }

    /// What the Hub gets about sessions.
    pub(super) fn session_sharing(&self, own_hub: Option<SocketAddr>) -> SessionSharing {
        let projects = self
            .active
            .is_some_and(|id| self.profiles.shares_projects(id));
        match (self.shares_sessions(own_hub), projects) {
            (false, _) => SessionSharing::Off,
            (true, false) => SessionSharing::Usage,
            (true, true) => SessionSharing::Projects,
        }
    }

    /// Whether the Hub gets the times, models, costs and parents of the sessions.
    pub(super) fn shares_details(&self) -> bool {
        self.active
            .is_some_and(|id| self.profiles.shares_details(id))
    }

    /// Whether the Hub also gets what was spent from balances.
    pub(super) fn shares_spend(&self) -> bool {
        self.active.is_some_and(|id| self.profiles.shares_spend(id))
    }

    /// Gives Hubs that must forget the names of projects a last summary without them.
    pub(super) fn keep_last_summary(&mut self, build: impl Fn(&str) -> Option<serde_json::Value>) {
        if let Err(error) = self.profiles.keep_last_summary(self.active, build) {
            self.error = Some(error);
        }
    }

    pub(super) fn hide_titles(&mut self, hidden: bool) {
        self.titles_hidden = hidden;
    }

    pub(super) fn hides_titles(&self) -> bool {
        self.titles_hidden
    }

    pub(super) fn title_owner(&self, own_hub: Option<SocketAddr>) -> Option<&str> {
        if self.titles_hidden || !self.shares_sessions(own_hub) {
            return None;
        }
        self.title_sharing.owner(&self.profiles, self.active?)
    }

    pub(super) fn offer_usage(
        &mut self,
        version: Option<u64>,
        summary: Summary,
        own_hub: Option<SocketAddr>,
        build: impl FnOnce(&str, SessionSharing, uuid::Uuid) -> Option<Offer>,
    ) {
        self.own_hub = own_hub;
        let complete = summary == Summary::Complete;
        let titled = self.title_owner(own_hub).is_some();
        let sharing = self.session_sharing(own_hub);
        let due = self.upload_due();
        let Some(connection) = &self.connection else {
            return;
        };
        let eligible = || {
            if self.state.status != Status::Connected || self.sending_to_own_hub() {
                return None;
            }
            let epoch = self.state.snapshot.as_ref()?.connection_epoch;
            let active = self.active?;
            let id = self.profiles.usage_device(active)?;
            let choices = [
                sharing != SessionSharing::Off,
                self.shares_details(),
                sharing == SessionSharing::Projects,
                titled,
            ];
            Some(((version?, epoch, choices), id))
        };
        let scope = eligible();
        let next = scope.map(|(key, _)| key);
        // New usage waits for the chosen frequency. A new connection or sharing
        // choice is sent at once, and so are an end to sharing and the first
        // complete summary after an incomplete one.
        let waits = due.is_some()
            && next
                .zip(self.uploaded)
                .is_some_and(|((_, epoch, choices), last)| {
                    (epoch, choices) == (last.epoch, last.choices) && (last.complete || !complete)
                });
        if next == self.outbound || waits {
            return;
        }
        // The Hub can hold a complete summary from before a restart, a price change
        // or a new source, so the missing scans get a moment before an incomplete
        // one replaces it.
        let now = Instant::now();
        let held = scope.is_some_and(|(_, id)| {
            let devices = self.state.snapshot.as_ref().map(|state| &state.devices);
            devices.is_some_and(|devices| devices.iter().any(|device| device.id == id))
        });
        let replaces_totals = self.uploaded.map_or(!complete, |last| {
            last.complete && summary == Summary::TodayOnly
        });
        if held && replaces_totals {
            let until = self.totals_due.unwrap_or(now + TOTALS_WAIT);
            if now < until {
                self.totals_due = Some(until);
                return;
            }
        }
        let offer = scope.and_then(|(_, id)| build(id, sharing, self.outbound_connection));
        // A pause in local readings keeps the slot unless the Hub never got the
        // summary.
        let undelivered = connection.upload_waits();
        self.uploaded = offer
            .as_ref()
            .zip(next)
            .map(|(_, (_, epoch, choices))| Uploaded {
                at: now,
                epoch,
                choices,
                complete,
            })
            .or(self.uploaded.filter(|_| next.is_none() && !undelivered));
        connection.offer_usage(offer);
        self.outbound = next;
        if complete {
            self.totals_due = None;
        }
    }

    pub(super) fn upload_interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.profiles.upload_minutes()) * 60)
    }

    /// Whether the Hub has a summary with only what is shared now.
    fn upload_arrived(&self) -> bool {
        let choices = self.outbound.map(|(_, _, choices)| choices);
        choices.is_some_and(|choices| self.uploaded.is_some_and(|last| last.choices == choices))
            && (self.connection.as_ref()).is_some_and(Connection::upload_arrived)
    }

    fn upload_due(&self) -> Option<Instant> {
        self.uploaded
            .map(|last| last.at + self.upload_interval())
            .filter(|due| *due > Instant::now())
    }

    /// When the next summary can go out: at the chosen frequency, or once the wait for missing
    /// totals ends.
    fn next_offer(&self, now: Instant) -> Option<Instant> {
        let totals = self.totals_due.filter(|due| *due > now);
        self.upload_due().into_iter().chain(totals).min()
    }

    pub(super) fn remove_remote(&mut self, device: String) {
        if device == LOCAL_DEVICE_ID
            || self.state.status != Status::Connected
            || !self
                .state
                .snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.devices.iter().any(|row| row.id == device))
        {
            return;
        }
        if let Some(connection) = &self.connection
            && !connection.remove(device)
        {
            self.error = Some("Could not request device removal.");
        }
    }

    #[cfg(test)]
    pub(super) fn poll(&mut self, ctx: &Context, sessions_visible: bool, benchmark: bool) {
        self.poll_with_models(ctx, sessions_visible, benchmark, None);
    }

    pub(super) fn poll_with_models(
        &mut self,
        ctx: &Context,
        sessions_visible: bool,
        benchmark: bool,
        models: Option<&mut super::model_settings::Settings>,
    ) -> super::model_settings::Change {
        self.poll_keyring(ctx);
        let mut change = super::model_settings::Change::None;
        let now = Instant::now();
        if let Some(due) = self.next_offer(now) {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
        let mut lost_title_owner = None;
        if let Some(connection) = &mut self.connection {
            let was = std::mem::replace(&mut self.state, connection.state()).status;
            self.build.poll(connection, &self.state);
            if self.state.status == Status::Connected && was != Status::Connected {
                self.name_removal.retry();
            }
            if self.state.status == Status::Reconnecting {
                self.accounts.reconnecting();
                self.automatic.reconnect();
            }
            change = self.shared.poll(
                connection,
                &self.state,
                &mut self.accounts,
                models.map(|models| (&mut self.automatic, models)),
                ctx,
                benchmark,
            );
            if let Some(result) = connection.removal_result() {
                self.error = result.err();
            }
            if let UploadStatus::TitleOwnerChanged(owner) = connection.upload_status() {
                lost_title_owner = Some(owner);
            }
            if self.state.status.finished() {
                self.connection = None;
                self.endpoint = None;
                if self.state.status == Status::Unauthorized {
                    self.pause_resume();
                }
            }
        }
        if let (Some(id), Some(owner)) = (self.active, lost_title_owner) {
            self.title_sharing
                .owner_changed(&mut self.profiles, id, &owner);
        }
        if self.state.status != Status::Connected {
            self.dashboard_history = DashboardHistory::default();
        }
        let title_profile = (self.state.status == Status::Connected && !self.sending_to_own_hub())
            .then_some(self.active)
            .flatten();
        self.title_sharing
            .poll(&mut self.profiles, title_profile, ctx);
        if let Some(id) = self.active
            && self.state.status == Status::Connected
        {
            let devices = self
                .state
                .snapshot
                .iter()
                .flat_map(|all| all.devices.iter());
            let known = devices.map(|device| device.id.as_str());
            if let Err(error) = self.profiles.retire_random(id, known) {
                self.error = Some(error);
            }
        }
        let uploads = (self.active, self.upload_arrived());
        self.name_removal.poll(&mut self.profiles, uploads, ctx);
        self.sessions.poll(
            self.connection.as_ref(),
            &self.state,
            sessions_visible,
            benchmark,
        );
        if benchmark && (self.state != self.reported.0 || self.active != self.reported.1) {
            self.reported = (self.state.clone(), self.active);
            emit_benchmark(BenchmarkEvent::HubClient {
                status: self.state.status.code(),
                today: self
                    .state
                    .snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.today),
                devices: self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.devices.len()),
                device_ids: self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.devices.iter().map(|row| row.id.clone()).collect()),
                profile: self.active,
                settings_revisions: self
                    .state
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.settings_revisions),
            });
        }
        change
    }

    pub(super) fn provider_label(&self, provider: AccountProvider, key: &str) -> Option<&str> {
        if matches!(self.state.status, Status::Connected | Status::Reconnecting) {
            self.accounts.display(provider, key)
        } else {
            None
        }
    }

    pub(super) fn account_label_ui(&mut self, ui: &mut Ui, key: &str) {
        self.accounts
            .editor(ui, AccountProvider::Codex, key, self.state.status);
    }

    pub(super) fn provider_label_ui(&mut self, ui: &mut Ui, identity: &AccountIdentity) {
        self.accounts
            .editor(ui, identity.provider, &identity.key, self.state.status);
    }

    /// The order of the accounts is shared with the same choice as aliases and prices.
    pub(super) fn shares_account_order(&self) -> bool {
        self.automatic.active()
    }

    pub(super) fn queue_account_order(&mut self, provider: AccountProvider, order: Vec<String>) {
        if !self.shares_account_order() {
            return;
        }
        self.accounts
            .queue_order(provider, order, self.state.status);
    }

    pub(super) fn provider_rank(&self, identity: &AccountIdentity) -> Option<usize> {
        if matches!(self.state.status, Status::Connected | Status::Reconnecting) {
            self.accounts.rank(identity.provider, &identity.key)
        } else {
            None
        }
    }

    pub(super) fn benchmark_account_label(&mut self, key: &str, label: &str) {
        self.benchmark_provider_label(AccountProvider::Codex, key, label);
    }

    pub(super) fn benchmark_provider_label(
        &mut self,
        provider: AccountProvider,
        key: &str,
        label: &str,
    ) {
        let status = if self.accounts.queue(provider, key, label).is_ok() {
            "queued"
        } else {
            "failed"
        };
        emit_benchmark(BenchmarkEvent::HubAccountLabel { status });
    }

    pub(super) fn benchmark(&mut self, address: String, secret: String, ctx: &Context) {
        self.clear_form();
        self.address = address;
        self.secret = Zeroizing::new(secret);
        self.connect_once(ctx);
    }

    pub(super) fn remote_sessions(&self) -> bool {
        self.sessions.remote()
    }

    pub(super) fn sessions_ui(&mut self, ui: &mut Ui) {
        self.sessions.ui(ui, &self.state);
    }

    /// Whether the last session read worked, once it has ended.
    pub(super) fn sessions_outcome(&self) -> Option<bool> {
        self.sessions.outcome()
    }

    /// Asks the connected Hub for the usage of every device again.
    pub(super) fn refresh(&self) {
        if let Some(connection) = &self.connection {
            connection.refresh();
        }
    }

    pub(super) fn refresh_sessions(&mut self) {
        self.sessions.refresh();
    }

    pub(super) fn local_sessions(&mut self) {
        if self.sessions.remote() {
            self.sessions.select(None, NamedRange::default(), false);
        }
    }

    pub(super) fn benchmark_sessions(&mut self, selection: SessionSelection) {
        self.sessions
            .select(selection.device, selection.range, selection.titles);
    }

    pub(super) fn benchmark_shared(&mut self, command: SharedCommand) {
        if let Some(connection) = &self.connection {
            self.shared.benchmark(connection, command);
        }
    }

    pub(super) fn benchmark_profiles(&mut self, command: Command, ctx: &Context) {
        let title_command = matches!(command, Command::ShareTitles { .. });
        match command {
            Command::Save {
                id,
                name,
                address,
                second,
                secret,
            } => {
                self.editing = id;
                self.name = name;
                self.address = address;
                self.second = second;
                let shares = |id| self.profiles.usage_device(id).is_some();
                self.share = secret.is_empty() && id.is_some_and(shares);
                self.secret = Zeroizing::new(secret);
                self.save(ctx);
            }
            Command::Select { id } => self.select(id, ctx),
            Command::Remove { id } => self.remove(id),
            Command::ShareUsage { enabled } => self.share_usage(enabled),
            Command::ShareSpend { enabled } => self.share_spend(enabled),
            Command::ShareLifetimeHistory { enabled } => self.share_lifetime_history(enabled),
            Command::ShareSessions { enabled } => self.share_sessions(enabled),
            Command::ShareDetails { enabled } => self.share_details(enabled),
            Command::ShareProjects { enabled } => self.share_projects(enabled),
            Command::ShareTitles { enabled } => self.share_titles(enabled),
            Command::UploadInterval { minutes } => self.set_upload_minutes(minutes),
            Command::Edit { id } => self.edit(id),
            Command::Inspect => (),
        }
        emit_benchmark(BenchmarkEvent::HubProfiles {
            selected: self.profiles.selected(),
            active: self.active,
            ids: self.profiles.hubs().iter().map(|hub| hub.id).collect(),
            status: self.state.status.code(),
            error: self.error.is_some() || (title_command && self.title_sharing.error().is_some()),
        });
    }

    pub(super) fn disconnect(&mut self) {
        self.stop();
        self.secret.zeroize();
        self.pause_resume();
    }

    fn pause_resume(&mut self) {
        if self.profiles.pause().is_err() {
            self.error = Some("Could not turn off reconnect on startup. Try again.");
        }
    }

    /// Whether Connect to a hub is the chosen sync method.
    pub(super) fn is_client(&self) -> bool {
        self.connection.is_some() || self.profiles.is_client()
    }

    /// Connects to the selected Hub, or turns the connection off. Saved Hubs
    /// and their secrets stay for the next time.
    pub(super) fn set_client(&mut self, client: bool, ctx: &Context) {
        if !client {
            self.stop();
            self.clear_form();
        }
        if let Err(error) = self.profiles.set_client(client) {
            self.error = Some(error);
        } else if client && let Some(id) = self.profiles.selected() {
            self.select(id, ctx);
        }
    }

    fn set_upload_minutes(&mut self, minutes: u8) {
        if let Err(error) = self.profiles.set_upload_minutes(minutes) {
            self.error = Some(error);
        }
    }

    /// Opens the editor for a saved Hub, or an empty one for a new Hub.
    fn edit(&mut self, id: Option<u64>) {
        self.clear_form();
        self.adding = id.is_none();
        if let Some(hub) = self.profiles.hubs().iter().find(|hub| Some(hub.id) == id) {
            self.editing = id;
            self.share = self.profiles.usage_device(hub.id).is_some();
            self.name.clone_from(&hub.name);
            self.address.clone_from(&hub.address);
            self.second = hub.second.clone().unwrap_or_default();
        }
    }

    fn clear_form(&mut self) {
        self.editing = None;
        self.adding = false;
        self.share = true;
        self.name.clear();
        self.address.clear();
        self.second.clear();
        self.secret.zeroize();
    }

    /// Reopens a connection whose route depends on the proxy setting.
    pub(super) fn reconnect(&mut self, ctx: &Context) {
        if let Some(endpoint) = self
            .endpoint
            .take_if(|endpoint| !crate::outbound::is_private_hub(&endpoint.stream))
        {
            self.start(endpoint, self.active, ctx);
        }
    }

    fn stop(&mut self) {
        self.connection = None;
        self.endpoint = None;
        self.active = None;
        self.state = State::default();
        self.build = sync_view::BuildCheck::default();
        self.error = None;
        self.remote_removal = None;
        self.outbound = None;
        self.uploaded = None;
        self.totals_due = None;
        self.confirm_titles = false;
        self.sessions.new_connection();
        self.shared = SharedSettingsView::default();
        self.automatic.select(None);
        self.accounts.select(None);
    }

    fn connect_once(&mut self, ctx: &Context) {
        let result = Endpoint::new(&self.address, &self.secret).and_then(|endpoint| {
            self.profiles.pause()?;
            Ok(endpoint)
        });
        match result {
            Ok(endpoint) => {
                self.clear_form();
                self.start(endpoint, None, ctx);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn save(&mut self, ctx: &Context) {
        if Gate::is_open() {
            self.save_now(ctx);
        } else {
            self.waiting = Some(Waiting::Save);
            ctx.request_repaint();
        }
    }

    fn save_now(&mut self, ctx: &Context) {
        match self.profiles.save_both(
            self.editing,
            &self.name,
            [&self.address, &self.second],
            self.secret.trim(),
        ) {
            Ok((id, endpoint)) => {
                let share = self.share;
                self.clear_form();
                self.managed = Some(id);
                self.start(endpoint, Some(id), ctx);
                if share != self.profiles.usage_device(id).is_some() {
                    self.share_usage(share);
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn select(&mut self, id: u64, ctx: &Context) {
        if Gate::is_open() {
            self.select_now(id, ctx);
        } else {
            self.waiting = Some(Waiting::Select(id));
            ctx.request_repaint();
        }
    }

    fn select_now(&mut self, id: u64, ctx: &Context) {
        match self.profiles.select(id) {
            Ok(endpoint) => {
                self.clear_form();
                self.managed = Some(id);
                self.start(endpoint, Some(id), ctx);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn remove(&mut self, id: u64) {
        match self.profiles.remove(id) {
            Ok(()) => {
                self.error = None;
                if self.active == Some(id) {
                    self.stop();
                }
                if self.editing == Some(id) {
                    self.clear_form();
                }
                if self.managed == Some(id) {
                    self.managed = self.profiles.selected();
                }
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn start(&mut self, endpoint: Endpoint, profile: Option<u64>, ctx: &Context) {
        self.stop();
        self.active = profile;
        self.route = endpoint.route();
        self.outbound_connection = uuid::Uuid::new_v4();
        let scope = profile.and_then(|id| self.profiles.presentation_scope(id));
        self.automatic.select(scope.clone());
        self.accounts.select(scope);
        let ctx = ctx.clone();
        match Connection::start(endpoint.clone(), move || {
            ctx.request_repaint_of(eframe::egui::ViewportId::ROOT)
        }) {
            Ok(mut connection) => {
                self.endpoint = Some(endpoint);
                self.state = connection.state();
                self.connection = Some(connection);
            }
            Err(_) => self.error = Some("Could not start the Hub connection."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn a_start_with_titles_off_sends_none() {
        use crate::windows::{Options, TrayApp};
        for hidden in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let config = crate::usage::Config::fixture(root.path());
            let state = config.state_root();
            std::fs::create_dir_all(&state).unwrap();
            let saved = serde_json::json!({ "showTitles": !hidden });
            std::fs::write(state.join("session-display.json"), saved.to_string()).unwrap();
            let options = Options {
                config,
                benchmark: true,
                plugins_safe_mode: false,
                claude_statusline: false,
                claude_history_profile: None,
                tray_start: false,
                hub: None,
                isolated_profile: true,
                new_profile: true,
                scanner_override: None,
            };
            let app = TrayApp::new(Context::default(), options, None).unwrap();
            assert_eq!(app.hub_receiver.titles_hidden, hidden);
        }
    }

    #[test]
    fn a_proxy_change_reopens_only_a_hub_outside_the_local_network() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut receiver = Receiver::open(root.path(), &ctx);
        for (address, reopened) in [("http://127.0.0.1:9", false), ("https://hub.invalid", true)] {
            let endpoint = Endpoint::new(address, "test-secret").unwrap();
            receiver.start(endpoint, None, &ctx);
            let before = receiver.outbound_connection;
            receiver.reconnect(&ctx);
            assert!(receiver.connection.is_some());
            assert_eq!(
                receiver.outbound_connection != before,
                reopened,
                "{address}"
            );
        }
        receiver.disconnect();
        receiver.reconnect(&ctx);
        assert!(receiver.connection.is_none());
    }

    #[test]
    fn only_a_rejected_secret_turns_off_reconnect_on_startup() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for status in ["403 Forbidden", "401 Unauthorized"] {
                let (mut socket, _) = server.accept().unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).unwrap();
                    request.extend(byte);
                }
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            }
        });
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut receiver = Receiver::open(root.path(), &ctx);
        receiver.address = format!("http://{address}");
        receiver.secret = Zeroizing::new("test-secret".to_owned());
        receiver.save(&ctx);
        assert_eq!(receiver.error, None);
        let mut wait_for = |status| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while receiver.state.status != status {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(10));
                receiver.poll(&ctx, false, false);
            }
            (
                receiver.connection.is_some(),
                receiver.profiles.resumes_on_startup(),
            )
        };
        assert_eq!(wait_for(Status::Reconnecting), (true, true));
        assert_eq!(wait_for(Status::Unauthorized), (false, false));
        worker.join().unwrap();
    }
}
