mod account_sync;
mod history_view;
mod profiles;
mod projects_view;
mod sessions_view;
mod shared_form;
mod shared_settings_view;
mod title_sharing;

use crate::hub::{DeviceSummary, Hub, LOCAL_DEVICE_ID};
use crate::hub_client::{
    Connection, Endpoint, NamedRange, ProjectRange, State, Status, Upload, UploadStatus,
};
use account_sync::AccountSync;
pub(super) use account_sync::{Identity as AccountIdentity, Provider as AccountProvider};
use chrono::{Local, NaiveDate};
use eframe::egui::{ComboBox, Context, TextEdit, Ui};
use history_view::HistoryView;
use profiles::Profiles;
use projects_view::ProjectsView;
use serde::Deserialize;
use sessions_view::SessionsView;
pub(super) use shared_settings_view::Command as SharedCommand;
use shared_settings_view::SharedSettingsView;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use title_sharing::Sharing;
use zeroize::{Zeroize, Zeroizing};

use super::{BenchmarkEvent, emit_benchmark, format_tokens, model_settings};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(super) enum Command {
    Save {
        id: Option<u64>,
        name: String,
        address: String,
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
    ShareSessions {
        enabled: bool,
    },
    ShareTitles {
        enabled: bool,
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
    secret: Zeroizing<String>,
    name: String,
    editing: Option<u64>,
    adding: bool,
    managed: Option<u64>,
    active: Option<u64>,
    error: Option<&'static str>,
    connection: Option<Connection>,
    endpoint: Option<Endpoint>,
    state: State,
    route: [&'static str; 2],
    reported: (State, Option<u64>),
    remote_removal: Option<String>,
    hosted_removal: Option<String>,
    history: HistoryView,
    dashboard_history: DashboardHistory,
    projects: ProjectsView,
    sessions: SessionsView,
    shared: SharedSettingsView,
    accounts: AccountSync,
    title_sharing: Sharing,
    outbound: Option<(u64, u64, bool)>,
    outbound_connection: uuid::Uuid,
    own_hub: Option<SocketAddr>,
}

#[derive(Default)]
struct DashboardHistory {
    source: Option<uuid::Uuid>,
    key: Option<crate::hub_client::DeviceHistoryKey>,
    requested: bool,
    ready: Option<Arc<crate::hub::history::dashboard::DeviceHistories>>,
    retry: Option<std::time::Instant>,
}

impl Receiver {
    pub(super) fn open(root: &Path, ctx: &Context) -> Self {
        let profiles = Profiles::open(root);
        let mut receiver = Self {
            managed: profiles.selected(),
            profiles,
            address: String::new(),
            secret: Zeroizing::new(String::new()),
            name: String::new(),
            editing: None,
            adding: false,
            active: None,
            error: None,
            connection: None,
            endpoint: None,
            state: State::default(),
            route: ["none"; 2],
            reported: (State::default(), None),
            remote_removal: None,
            hosted_removal: None,
            history: HistoryView::default(),
            dashboard_history: DashboardHistory::default(),
            projects: ProjectsView::default(),
            sessions: SessionsView::default(),
            shared: SharedSettingsView::default(),
            accounts: AccountSync::open(root),
            title_sharing: Sharing::default(),
            outbound: None,
            outbound_connection: uuid::Uuid::nil(),
            own_hub: None,
        };
        match receiver.profiles.resume() {
            Ok(Some((id, endpoint))) => receiver.start(endpoint, Some(id), ctx),
            Ok(None) => (),
            Err(error) => receiver.error = Some(error),
        }
        receiver
    }

    pub(super) fn state(&self) -> &State {
        &self.state
    }

    pub(super) fn route(&self) -> [&'static str; 2] {
        self.route
    }

    pub(super) fn summary(&self, hosting: bool) -> &'static str {
        match (hosting, self.state.status) {
            (true, Status::Connected) => "Hosting and connected",
            (true, Status::Connecting | Status::Reconnecting) => "Hosting and connecting",
            (true, _) => "Hub running",
            (false, Status::Connected) => "Connected to Hub",
            (false, Status::Connecting | Status::Reconnecting) => "Connecting to Hub",
            (false, Status::Unauthorized | Status::Rejected) => "Connection needs attention",
            (false, Status::Disconnected) => "Local only",
        }
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        models: &mut model_settings::Settings,
    ) -> model_settings::Change {
        let mut change = model_settings::Change::None;
        ui.heading("Connect to a Hub");
        self.saved_ui(ui);
        if self.editing.is_none()
            && !self.adding
            && self.connection.is_some()
            && ui.button("Add another Hub").clicked()
        {
            self.clear_form();
            self.adding = true;
        }
        if self.editing.is_some() || self.adding || self.connection.is_none() {
            self.connection_form(ui);
        }
        if (self.connection.is_some() || self.profiles.resumes_on_startup())
            && ui.button("Disconnect").clicked()
        {
            self.disconnect();
        }
        if let Some(hub) = self
            .profiles
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == self.active)
        {
            ui.strong(&hub.name);
        } else if self.state.status != Status::Disconnected {
            ui.strong("One-time connection");
        }
        ui.label(match self.state.status {
            Status::Disconnected => "Disconnected",
            Status::Connecting => "Connecting to Hub…",
            Status::Connected => "Connected to Hub",
            Status::Reconnecting if self.state.snapshot.is_none() => {
                "Could not open a stats stream at this Hub address. Retrying…"
            }
            Status::Reconnecting => "Reconnecting to Hub…",
            Status::Unauthorized => "Hub rejected the secret. Check it and connect again.",
            Status::Rejected => "Could not start the Hub connection.",
        });
        self.sharing_ui(ui);
        if self.profiles.cleanup_owners().next().is_some() {
            ui.small("Waiting to remove previously shared titles from a Hub.");
        }
        if let Some(error) = self.title_sharing.error() {
            ui.small(error);
        }
        if let Some(error) = self.error {
            ui.label(error);
        }
        if let Some(snapshot) = &self.state.snapshot {
            let label = if self.state.status == Status::Reconnecting {
                "Last received Today usage"
            } else {
                "Remote Today usage"
            };
            let total = snapshot.today.map_or_else(
                || "Unavailable".to_owned(),
                |total| format!("{} tokens", format_tokens(total)),
            );
            ui.label(format!("{label} · {total}"));
            ui.label(format!(
                "Devices · {}",
                format_tokens(snapshot.devices.len())
            ));
            if let Some(device) = device_rows(
                ui,
                &snapshot.devices,
                self.state.status == Status::Connected,
                &mut self.remote_removal,
            ) {
                self.remove_remote(device);
            }
            if self.state.status == Status::Connected {
                self.history.ui(ui);
                self.projects.ui(ui);
                if let Some(connection) = &self.connection {
                    change = self.shared.ui(ui, connection, models);
                }
            }
        }
        change
    }

    fn sharing_ui(&mut self, ui: &mut Ui) {
        let Some(id) = self.active else {
            return;
        };
        let mut enabled = self.profiles.usage_device(id).is_some();
        let same_hub = self.sending_to_own_hub();
        if ui.add_enabled(
            enabled || !same_hub,
            eframe::egui::Checkbox::new(&mut enabled, "Share local usage with this Hub"),
        ).on_hover_text("Stopping uploads leaves previously shared usage on the Hub. Use Remove device to clear it.").changed() {
            self.share_usage(enabled);
        }
        if same_hub {
            ui.small("This app already publishes local usage to its own Hub.");
        } else if enabled {
            let mut sessions = self.profiles.shares_sessions(id);
            if ui.checkbox(&mut sessions, "Share session usage").changed() {
                self.share_sessions(sessions);
            }
            if sessions {
                let mut titles = self.title_sharing.enabled(&self.profiles, id);
                if ui.checkbox(&mut titles, "Share Codex session titles")
                    .on_hover_text("Shares titles from the local Codex session index with this Hub. Titles can contain private information.")
                    .changed()
                {
                    self.share_titles(titles);
                }
            }
            let status = self
                .connection
                .as_ref()
                .map_or(UploadStatus::Idle, Connection::upload_status);
            ui.small(match status {
                UploadStatus::Idle | UploadStatus::Waiting => "Waiting to share local usage",
                UploadStatus::Sending => "Sharing local usage…",
                UploadStatus::Shared => "Local usage shared",
                UploadStatus::Rejected => "The Hub did not accept the local usage summary.",
                UploadStatus::Unauthorized => "The Hub rejected the upload secret.",
                UploadStatus::SessionPreparing => "Usage totals shared. Preparing session ranges…",
                UploadStatus::SessionTooLarge => {
                    "Usage totals shared. Session ranges exceed the upload limit."
                }
                UploadStatus::SessionShared => "Usage totals and session ranges shared",
                UploadStatus::DailySessionsShared => "Usage totals and daily session ranges shared",
                UploadStatus::SessionUnavailable => {
                    "Usage totals shared. Session ranges are unavailable on this Hub."
                }
                UploadStatus::SessionWaiting => {
                    "Usage totals shared. Waiting to finish session ranges…"
                }
                UploadStatus::TitlesShared => "Usage and Codex session titles shared",
                UploadStatus::TitlesWaiting => "Waiting for the Hub to confirm shared titles…",
                UploadStatus::TitleOwnerChanged(_) => "The Hub title owner changed.",
            });
        }
    }

    fn sending_to_own_hub(&self) -> bool {
        self.own_hub.is_some_and(|address| {
            self.connection
                .as_ref()
                .is_some_and(|connection| connection.sends_to(address))
        })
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
            local_id: self.profiles.producer_id().map(Arc::from),
            devices: Arc::clone(&snapshot.devices),
            published_at: snapshot.published_at,
            ready: self.state.status == Status::Connected,
        })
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
        let now = std::time::Instant::now();
        while let Some((reported, reply)) = connection.dashboard_history_reply() {
            if reported != key || !cache.requested {
                continue;
            }
            cache.requested = false;
            cache.ready = reply
                .ok()
                .filter(|history| history.matches(&snapshot.devices));
            if cache.ready.is_none() {
                cache.retry = Some(now + std::time::Duration::from_secs(2));
            }
        }
        if cache.ready.is_none() && !cache.requested {
            if cache.retry.is_none_or(|retry| now >= retry) {
                cache.requested = connection.fetch_dashboard_history(key);
            }
            if !cache.requested {
                ctx.request_repaint_after(cache.retry.map_or(
                    std::time::Duration::from_secs(1),
                    |retry| {
                        retry
                            .saturating_duration_since(now)
                            .max(std::time::Duration::from_millis(100))
                    },
                ));
            }
        }
        cache.ready.clone()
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
                self.title_sharing.change(&mut self.profiles, id, false);
            }
        }
        if !enabled {
            self.cancel_upload();
        }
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
        if let Some(connection) = &self.connection {
            connection.offer_usage(None);
        }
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

    pub(super) fn title_owner(&self, own_hub: Option<SocketAddr>) -> Option<&str> {
        if !self.shares_sessions(own_hub) {
            return None;
        }
        self.title_sharing.owner(&self.profiles, self.active?)
    }

    pub(super) fn offer_usage(
        &mut self,
        version: Option<u64>,
        own_hub: Option<SocketAddr>,
        build: impl FnOnce(&str, bool, uuid::Uuid) -> Option<Upload>,
    ) {
        self.own_hub = own_hub;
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
            Some(((version?, epoch, self.profiles.shares_sessions(active)), id))
        };
        let scope = eligible();
        let next = scope.map(|(key, _)| key);
        if next != self.outbound {
            let upload = scope
                .and_then(|((_, _, sessions), id)| build(id, sessions, self.outbound_connection))
                .map(Arc::new);
            connection.offer_usage(upload);
            self.outbound = next;
        }
    }

    pub(super) fn hosted_devices(&mut self, ui: &mut Ui, hub: &Hub) {
        ui.separator();
        ui.heading("Hosted devices");
        let devices = hub.devices();
        if devices.is_empty() {
            ui.label("Waiting for the first device report.");
        }
        if let Some(device) = device_rows(ui, &devices, true, &mut self.hosted_removal) {
            hub.remove_device(&device);
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    pub(super) fn reset_hosted_removal(&mut self) {
        self.hosted_removal = None;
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

    fn saved_ui(&mut self, ui: &mut Ui) {
        if self.profiles.hubs().is_empty() {
            return;
        }
        let before = self.managed;
        let label = self
            .profiles
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == self.managed)
            .map_or("Choose a Hub", |hub| hub.name.as_str());
        ComboBox::from_label("Saved Hubs")
            .selected_text(label)
            .show_ui(ui, |ui| {
                for hub in self.profiles.hubs() {
                    ui.selectable_value(
                        &mut self.managed,
                        Some(hub.id),
                        format!("{} · {}", hub.name, hub.address),
                    );
                }
            });
        if self.managed != before {
            self.clear_form();
        }
        if let Some(id) = self.managed {
            ui.horizontal_wrapped(|ui| {
                if (self.connection.is_none() || self.active != Some(id))
                    && ui.button("Connect saved Hub").clicked()
                {
                    self.select(id, ui.ctx());
                }
                if ui.button("Edit saved Hub").clicked()
                    && let Some(hub) = self.profiles.hubs().iter().find(|hub| hub.id == id)
                {
                    self.editing = Some(id);
                    self.adding = false;
                    self.name.clone_from(&hub.name);
                    self.address.clone_from(&hub.address);
                    self.secret.zeroize();
                }
                if ui.button("Remove saved Hub").clicked() {
                    self.remove(id);
                }
            });
        }
    }

    fn connection_form(&mut self, ui: &mut Ui) {
        let address = ui.label("Hub address");
        if ui
            .add(TextEdit::singleline(&mut self.address).char_limit(2048))
            .labelled_by(address.id)
            .changed()
        {
            self.secret.zeroize();
        }
        let secret = ui.label("Hub secret");
        let mut field = TextEdit::singleline(&mut *self.secret)
            .id_salt("desktop-hub-secret")
            .password(true)
            .char_limit(512)
            .hint_text(if self.editing.is_some() {
                "Leave blank to keep the saved secret"
            } else {
                ""
            })
            .show(ui);
        field.state.clear_undoer();
        field.state.store(ui.ctx(), field.response.id);
        field.response.response.labelled_by(secret.id);
        let name = ui.label("Saved name (optional)");
        ui.add(TextEdit::singleline(&mut self.name).char_limit(120))
            .labelled_by(name.id);
        ui.horizontal_wrapped(|ui| {
            if self.editing.is_some() || self.adding {
                if ui.button("Cancel").clicked() {
                    self.clear_form();
                }
            } else if ui.button("Connect once").clicked() {
                self.connect_once(ui.ctx());
            }
            if ui
                .add_enabled(
                    self.profiles.available(),
                    eframe::egui::Button::new("Save and connect"),
                )
                .clicked()
            {
                self.save(ui.ctx());
            }
        });
    }

    pub(super) fn poll(&mut self, ctx: &Context, sessions_visible: bool, benchmark: bool) {
        let mut lost_title_owner = None;
        if let Some(connection) = &mut self.connection {
            self.state = connection.state();
            self.history.poll(connection, &self.state, benchmark);
            self.projects.poll(connection, &self.state, benchmark);
            if self.state.status == Status::Reconnecting {
                self.accounts.reconnecting();
            }
            self.shared
                .poll(connection, &self.state, &mut self.accounts, ctx, benchmark);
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
    }

    pub(super) fn account_label(&self, key: &str) -> Option<&str> {
        self.provider_label(AccountProvider::Codex, key)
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

    pub(super) fn benchmark_history(&mut self, first: NaiveDate, through: NaiveDate) {
        self.history.benchmark(first, through);
    }

    pub(super) fn benchmark_projects(&mut self, range: ProjectRange) {
        self.projects.select(range);
    }

    pub(super) fn remote_sessions(&self) -> bool {
        self.sessions.remote()
    }

    pub(super) fn session_source(&mut self, ui: &mut Ui) {
        self.sessions.select_ui(ui, &self.state);
    }

    pub(super) fn sessions_ui(&mut self, ui: &mut Ui) {
        self.sessions.ui(ui, &self.state);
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
                secret,
            } => {
                self.editing = id;
                self.name = name;
                self.address = address;
                self.secret = Zeroizing::new(secret);
                self.save(ctx);
            }
            Command::Select { id } => self.select(id, ctx),
            Command::Remove { id } => self.remove(id),
            Command::ShareUsage { enabled } => self.share_usage(enabled),
            Command::ShareSessions { enabled } => self.share_sessions(enabled),
            Command::ShareTitles { enabled } => self.share_titles(enabled),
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
            self.error = Some("Could not turn off reconnect on startup. Try Disconnect again.");
        }
    }

    fn clear_form(&mut self) {
        self.editing = None;
        self.adding = false;
        self.name.clear();
        self.address.clear();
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
        self.error = None;
        self.remote_removal = None;
        self.history = HistoryView::default();
        self.projects = ProjectsView::default();
        self.outbound = None;
        self.sessions.new_connection();
        self.shared = SharedSettingsView::default();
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
        match self
            .profiles
            .save(self.editing, &self.name, &self.address, &self.secret)
        {
            Ok((id, endpoint)) => {
                self.clear_form();
                self.managed = Some(id);
                self.start(endpoint, Some(id), ctx);
            }
            Err(error) => self.error = Some(error),
        }
    }

    fn select(&mut self, id: u64, ctx: &Context) {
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
        self.accounts
            .select(profile.and_then(|id| self.profiles.presentation_scope(id)));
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

fn device_rows(
    ui: &mut Ui,
    devices: &[DeviceSummary],
    can_remove: bool,
    pending: &mut Option<String>,
) -> Option<String> {
    if !can_remove
        || pending
            .as_ref()
            .is_some_and(|id| !devices.iter().any(|row| &row.id == id))
    {
        *pending = None;
    }
    let mut confirmed = None;
    for device in devices {
        ui.push_id(&device.id, |ui| {
            ui.group(|ui| {
                ui.strong(&device.name);
                ui.small(&device.id);
                let today = device.today.map_or_else(
                    || "Today usage unavailable".to_owned(),
                    |total| format!("Today · {} tokens", format_tokens(total)),
                );
                ui.label(today);
                if let Some(at) = device.received_at {
                    ui.small(format!(
                        "Last reported {}",
                        at.with_timezone(&Local).format("%b %e, %H:%M")
                    ));
                }
                if device.stale {
                    ui.small("Stale");
                }
                if can_remove && device.id != LOCAL_DEVICE_ID {
                    ui.horizontal_wrapped(|ui| {
                        if pending.as_ref() == Some(&device.id) {
                            if ui.button("Confirm removal").clicked() {
                                confirmed = pending.take();
                            }
                            if ui.button("Cancel").clicked() {
                                *pending = None;
                            }
                        } else if ui.button("Remove device").clicked() {
                            *pending = Some(device.id.clone());
                        }
                    });
                }
            });
        });
    }
    confirmed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Instant;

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
            for status in ["404 Not Found", "401 Unauthorized"] {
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
