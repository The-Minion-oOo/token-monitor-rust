//! The connection, device and content cards of Multi-device Sync.

use super::super::appearance::Palette;
use super::super::settings_rows::{card, menu, note, switch_row};
use super::super::{format_tokens, model_settings};
use super::Receiver;
use super::profiles::UPLOAD_MINUTES;
use crate::hub::{DeviceSummary, Hub, LOCAL_DEVICE_ID};
use crate::hub_client::{Connection, Status, UploadStatus};
use chrono::{DateTime, Local, Utc};
use eframe::egui::{
    Align, Button, CollapsingHeader, Color32, Layout, Sense, TextEdit, Ui, ViewportCommand, vec2,
};
use std::cmp::Reverse;
use std::time::{Duration, Instant};
use zeroize::Zeroize;

const UPLOAD_LABELS: [&str; 4] = [
    "Live",
    "Every 10 minutes",
    "Every 20 minutes",
    "Every 30 minutes",
];
const CONFIRM_FOR: Duration = Duration::from_secs(3);
const AGE_REFRESH: Duration = Duration::from_secs(30);

/// Which device list to show.
#[derive(Clone, Copy)]
pub(in crate::windows) enum Devices<'a> {
    Hosted(&'a Hub),
    Connected,
}

pub(in crate::windows) fn online(devices: &[DeviceSummary]) -> String {
    if devices.is_empty() {
        return String::new();
    }
    let online = devices.iter().filter(|device| !device.stale).count();
    format!("{online}/{} online", devices.len())
}

impl Receiver {
    pub(in crate::windows) fn devices(&self) -> &[DeviceSummary] {
        self.state
            .snapshot
            .as_ref()
            .map_or(&[], |snapshot| &snapshot.devices)
    }

    /// The device ID this app uploads as, while it shares usage.
    fn local_device(&self) -> Option<&str> {
        self.profiles.usage_device(self.active?)
    }

    pub(in crate::windows) fn error_ui(&self, ui: &mut Ui) {
        if let Some(error) = self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    }

    pub(in crate::windows) fn connection_ui(&mut self, ui: &mut Ui) {
        let empty = self.profiles.hubs().is_empty();
        let editing = empty || self.adding || self.editing.is_some();
        card(ui, "", |ui| {
            if !editing {
                self.picker_ui(ui);
            }
            self.status_ui(ui);
            if editing {
                self.connection_form(ui);
                return;
            }
            ui.horizontal(|ui| {
                if ui.button("Change connection").clicked() {
                    self.edit(self.managed);
                }
                if self.connection.is_none()
                    && let Some(id) = self.managed
                    && ui.button("Connect").clicked()
                {
                    self.select(id, ui.ctx());
                }
            });
        });
    }

    fn picker_ui(&mut self, ui: &mut Ui) {
        let hubs = self.profiles.hubs();
        let name = |id| {
            let hub = hubs.iter().find(|hub| Some(hub.id) == id)?;
            let shared = hubs.iter().filter(|other| other.name == hub.name).count() > 1;
            Some(if shared {
                format!("{} · {}", hub.name, hub.address)
            } else {
                hub.name.clone()
            })
        };
        let options = hubs
            .iter()
            .filter_map(|hub| name(Some(hub.id)))
            .chain(std::iter::once("Add Hub…".to_owned()));
        let selected = name(self.managed).unwrap_or_else(|| "Choose a Hub".to_owned());
        let Some(index) = menu(ui, "Hub", &selected, options) else {
            return;
        };
        match hubs.get(index).map(|hub| hub.id) {
            Some(id) => self.select(id, ui.ctx()),
            None => self.edit(None),
        }
    }

    fn status(&self) -> (&'static str, Option<String>) {
        match self.state.status {
            Status::Disconnected if self.profiles.hubs().is_empty() => {
                ("Enter a Hub URL to start syncing", None)
            }
            Status::Disconnected => ("Not connected", None),
            Status::Connecting => ("Connecting…", None),
            Status::Connected => ("Connected", None),
            Status::Unauthorized => (
                "Can't reach the hub",
                Some("Wrong or missing secret".to_owned()),
            ),
            Status::Reconnecting | Status::Rejected => (
                "Can't reach the hub",
                Some(self.state.failure.map_or_else(
                    || "Connection failed".to_owned(),
                    crate::hub_client::Failure::text,
                )),
            ),
        }
    }

    fn status_ui(&self, ui: &mut Ui) {
        let (status, detail) = self.status();
        ui.horizontal(|ui| {
            let color = match self.state.status {
                Status::Connected => Palette::workspace(ui).accent,
                Status::Disconnected | Status::Connecting => Palette::workspace(ui).secondary,
                _ => ui.visuals().error_fg_color,
            };
            dot(ui, color);
            ui.strong(status);
        });
        if let Some(detail) = detail {
            note(ui, &detail);
        }
        if self.local_device().is_some() {
            note(ui, &self.upload_text(Utc::now()));
        }
        let status = self
            .connection
            .as_ref()
            .map_or(UploadStatus::Idle, Connection::upload_status);
        if let Some(problem) = upload_problem(&status) {
            ui.label(problem);
        }
        self.error_ui(ui);
    }

    fn upload_text(&self, now: DateTime<Utc>) -> String {
        let local = self.local_device();
        let uploaded = self
            .devices()
            .iter()
            .find(|device| Some(device.id.as_str()) == local)
            .and_then(|device| device.received_at)
            .map_or_else(
                || "Not uploaded yet".to_owned(),
                |at| format!("Last upload {}", age(at, now)),
            );
        match self.upload_label() {
            "Live" => uploaded,
            interval => format!("{uploaded} · {interval}"),
        }
    }

    fn upload_label(&self) -> &'static str {
        let minutes = self.profiles.upload_minutes();
        let index = UPLOAD_MINUTES.iter().position(|value| *value == minutes);
        UPLOAD_LABELS[index.unwrap_or(0)]
    }

    /// Whether Save has something to store.
    fn drafted(&self) -> bool {
        let saved = self
            .profiles
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == self.editing);
        !self.address.trim().is_empty()
            && saved.is_none_or(|hub| {
                hub.name != self.name.trim()
                    || hub.address != self.address.trim()
                    || !self.secret.is_empty()
            })
    }

    fn connection_form(&mut self, ui: &mut Ui) {
        let name = ui.label("Hub name");
        ui.add(
            TextEdit::singleline(&mut self.name)
                .char_limit(120)
                .hint_text("Home / Worker"),
        )
        .labelled_by(name.id);
        let address = ui.label("Hub URL");
        if ui
            .add(
                TextEdit::singleline(&mut self.address)
                    .char_limit(2048)
                    .hint_text("http://hub-host:17321"),
            )
            .labelled_by(address.id)
            .changed()
        {
            // A typed secret belongs to the address it was entered for.
            self.secret.zeroize();
        }
        let secret = ui.label("Secret");
        ui.horizontal(|ui| {
            let mut field = TextEdit::singleline(&mut *self.secret)
                .id_salt("desktop-hub-secret")
                .password(true)
                .char_limit(512)
                .desired_width((ui.available_width() - 100.0).max(100.0))
                .hint_text(if self.editing.is_some() {
                    "Leave blank to keep the saved secret"
                } else {
                    "shared secret"
                })
                .show(ui);
            field.state.clear_undoer();
            field.state.store(ui.ctx(), field.response.id);
            let id = field.response.id;
            field.response.response.labelled_by(secret.id);
            if ui.button("Paste secret").clicked() {
                self.secret.zeroize();
                ui.memory_mut(|memory| memory.request_focus(id));
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            }
        });
        let removable = self.editing.filter(|_| self.profiles.hubs().len() > 1);
        ui.horizontal_wrapped(|ui| {
            let save = Button::new("Save");
            let ready = self.profiles.available() && self.drafted();
            if ui.add_enabled(ready, save).clicked() {
                self.save(ui.ctx());
            }
            if ui.button("Cancel").clicked() {
                self.clear_form();
                self.error = None;
            }
            if let Some(id) = removable
                && ui.button("Remove Hub").clicked()
            {
                self.remove(id);
                // The method stays Connect to a hub, so the next Hub takes over.
                if self.error.is_none()
                    && let Some(next) = self.profiles.selected()
                {
                    self.select(next, ui.ctx());
                }
            }
        });
    }

    pub(in crate::windows) fn devices_ui(&mut self, ui: &mut Ui, source: Devices) {
        let hosted;
        let (devices, local, syncing) = match source {
            Devices::Hosted(hub) => {
                hosted = hub.devices();
                (hosted.as_slice(), Some(LOCAL_DEVICE_ID), true)
            }
            Devices::Connected => (
                self.devices(),
                self.local_device(),
                self.state.status == Status::Connected,
            ),
        };
        let pending = match source {
            Devices::Hosted(_) => &self.hosted_removal,
            Devices::Connected => &self.remote_removal,
        };
        let mut pending = pending.clone().filter(|(id, until)| {
            syncing
                && Instant::now() < *until
                && devices.iter().any(|row| row.id == *id && row.stale)
        });
        let mut confirmed = None;
        card(ui, "Devices", |ui| {
            if devices.is_empty() {
                note(
                    ui,
                    if syncing {
                        "No device has synced yet"
                    } else {
                        "Devices appear here once syncing starts"
                    },
                );
                return;
            }
            note(ui, &online(devices));
            for device in sorted(devices, local) {
                let is_local = Some(device.id.as_str()) == local;
                ui.push_id(&device.id, |ui| {
                    if device_row(ui, device, is_local, syncing, &mut pending) {
                        confirmed = pending.take().map(|(id, _)| id);
                    }
                });
            }
        });
        if let Some((_, until)) = &pending {
            let left = until.saturating_duration_since(Instant::now());
            ui.ctx().request_repaint_after(left);
        }
        ui.ctx().request_repaint_after(AGE_REFRESH);
        match source {
            Devices::Hosted(hub) => {
                self.hosted_removal = pending;
                if let Some(id) = confirmed {
                    hub.remove_device(&id);
                }
            }
            Devices::Connected => {
                self.remote_removal = pending;
                if let Some(id) = confirmed {
                    self.remove_remote(id);
                }
            }
        }
    }

    /// What this computer sends to the saved Hub, and how often.
    pub(in crate::windows) fn this_device_ui(&mut self, ui: &mut Ui) {
        let Some(id) = self.active else {
            return;
        };
        let mut share = self.profiles.usage_device(id).is_some();
        let same_hub = self.sending_to_own_hub();
        card(ui, "This device", |ui| {
            ui.add_enabled_ui(share || !same_hub, |ui| {
                if switch_row(ui, "Share local usage with this Hub", &mut share) {
                    self.share_usage(share);
                }
            });
            note(
                ui,
                if same_hub {
                    "This app already publishes local usage to its own Hub."
                } else {
                    "Turning this off stops uploads. Usage already on the Hub stays there."
                },
            );
            ui.add_enabled_ui(share, |ui| {
                let labels = UPLOAD_LABELS.iter();
                let label = "Sync upload frequency";
                if let Some(index) = menu(ui, label, self.upload_label(), labels) {
                    self.set_upload_minutes(UPLOAD_MINUTES[index]);
                }
            });
        });
    }

    /// Optional content. `host` draws the switch of a Hub on this computer.
    pub(in crate::windows) fn additional_ui(
        &mut self,
        ui: &mut Ui,
        models: &mut model_settings::Settings,
        host: Option<bool>,
        host_ui: impl FnOnce(&mut Ui),
    ) -> model_settings::Change {
        let mut change = model_settings::Change::None;
        let shares = self
            .active
            .filter(|id| self.profiles.usage_device(*id).is_some());
        let sessions = shares.is_some_and(|id| self.profiles.shares_sessions(id));
        let titles = shares.is_some_and(|id| self.title_sharing.enabled(&self.profiles, id));
        let mut switches: Vec<bool> = host.into_iter().collect();
        if self.active.is_some() {
            switches.extend([sessions, titles]);
        }
        let on = switches.iter().filter(|on| **on).count();
        let title = if switches.is_empty() {
            "Additional sync".to_owned()
        } else {
            format!("Additional sync · {on}/{} on", switches.len())
        };
        CollapsingHeader::new(title)
            .id_salt("additional-sync")
            .show(ui, |ui| {
                if switches.is_empty() {
                    note(
                        ui,
                        "Optional content sync is available when connected to or hosting a hub.",
                    );
                }
                if host.is_some() {
                    host_ui(ui);
                }
                if self.active.is_none() {
                    self.shared_titles_ui(ui);
                } else {
                    self.content_ui(ui, shares.is_some(), sessions, titles);
                    if on == 0 {
                        note(ui, "Additional sync is off for this Hub on this device.");
                    }
                }
                if self.profiles.cleanup_owners().next().is_some() {
                    ui.label("Removal of previously shared titles is pending. Try again.");
                    if ui.button("Retry title removal").clicked() {
                        self.title_sharing.retry();
                    }
                }
                if let Some(error) = self.title_sharing.error() {
                    ui.label(error);
                }
                if self.state.status == Status::Connected
                    && let Some(connection) = &self.connection
                {
                    change = self.shared.ui(ui, connection, models);
                }
            });
        change
    }

    /// A disconnected Hub keeps the titles it was sent, so they can be removed
    /// without connecting again.
    fn shared_titles_ui(&mut self, ui: &mut Ui) {
        if !self.profiles.title_grants().any(|(_, grant)| grant.armed) {
            return;
        }
        ui.label("A saved Hub still holds session titles from this device.");
        if ui.button("Remove shared titles").clicked() {
            self.title_sharing.retire_all(&mut self.profiles);
        }
    }

    fn content_ui(&mut self, ui: &mut Ui, shares: bool, mut sessions: bool, mut titles: bool) {
        ui.add_enabled_ui(shares, |ui| {
            if switch_row(ui, "Session usage", &mut sessions) {
                self.share_sessions(sessions);
            }
        });
        note(ui, "Send token counts for each session without its name.");
        ui.add_enabled_ui(shares && sessions, |ui| {
            if switch_row(ui, "Session titles", &mut titles) {
                self.confirm_titles = titles;
                if !titles {
                    self.share_titles(false);
                }
            }
        });
        note(ui, "Let other devices display session titles.");
        self.confirm_titles &= shares && sessions;
        if !self.confirm_titles {
            return;
        }
        let hub = self
            .profiles
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == self.active);
        let destination = hub.map_or("this Hub", |hub| hub.name.as_str());
        ui.strong("Share session titles?");
        ui.label(format!("Send session titles to {destination}? Titles may reveal project, client or work information. The server administrator and devices with shared access can read them. Message bodies are never uploaded."));
        ui.horizontal(|ui| {
            if ui.button("Enable title sync").clicked() {
                self.confirm_titles = false;
                self.share_titles(true);
            }
            if ui.button("Cancel").clicked() {
                self.confirm_titles = false;
            }
        });
    }

    /// Usage read from the connected Hub.
    pub(in crate::windows) fn remote_usage_ui(&mut self, ui: &mut Ui) {
        let Some(snapshot) = &self.state.snapshot else {
            return;
        };
        let connected = self.state.status == Status::Connected;
        let label = if connected {
            "Remote Today usage"
        } else {
            "Last received Today usage"
        };
        let total = snapshot.today.map_or_else(
            || "Unavailable".to_owned(),
            |total| format!("{} tokens", format_tokens(total)),
        );
        card(ui, "Hub usage", |ui| {
            ui.label(format!("{label} · {total}"));
            if connected {
                self.history.ui(ui);
                self.projects.ui(ui);
            }
        });
    }
}

fn upload_problem(status: &UploadStatus) -> Option<&'static str> {
    Some(match status {
        UploadStatus::Rejected => "The Hub did not accept the local usage summary.",
        UploadStatus::Unauthorized => "The Hub rejected the upload secret.",
        UploadStatus::SessionTooLarge => {
            "Usage totals shared. Session ranges exceed the upload limit."
        }
        UploadStatus::SessionUnavailable => {
            "Usage totals shared. Session ranges are unavailable on this Hub."
        }
        UploadStatus::TitlesWaiting => "Usage shared. Session titles are waiting for this Hub.",
        UploadStatus::TitlesOff => "Usage shared. Title sync is not enabled on the server.",
        UploadStatus::TitleOwnerChanged(_) => "The Hub title owner changed.",
        _ => return None,
    })
}

/// This device first, then online devices by most recent sync, then offline ones.
fn sorted<'a>(devices: &'a [DeviceSummary], local: Option<&str>) -> Vec<&'a DeviceSummary> {
    let mut rows: Vec<_> = devices.iter().collect();
    rows.sort_by_key(|row| {
        (
            Some(row.id.as_str()) != local,
            row.stale,
            Reverse(row.received_at),
            &row.id,
        )
    });
    rows
}

fn age(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - at).num_seconds().max(0);
    let minutes = (seconds + 30) / 60;
    let hours = (minutes + 30) / 60;
    match (seconds, minutes, hours) {
        (..45, ..) => "just now".to_owned(),
        (_, ..60, _) => format!("{minutes}m ago"),
        (_, _, ..24) => format!("{hours}h ago"),
        _ => format!("{}d ago", (hours + 12) / 24),
    }
}

fn presence(device: &DeviceSummary, local: bool, now: DateTime<Utc>) -> String {
    let synced = device
        .received_at
        .map(|at| format!("Synced {}", age(at, now)));
    match (synced, device.stale) {
        (None, _) if local => "Not uploaded yet".to_owned(),
        (Some(synced), true) => format!("Offline · {synced}"),
        (None, true) => "Offline".to_owned(),
        (synced, false) => synced.unwrap_or_default(),
    }
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// Returns true when the removal is confirmed.
fn device_row(
    ui: &mut Ui,
    device: &DeviceSummary,
    local: bool,
    can_remove: bool,
    pending: &mut Option<(String, Instant)>,
) -> bool {
    let mut confirmed = false;
    ui.horizontal(|ui| {
        dot(
            ui,
            if device.stale {
                Palette::workspace(ui).secondary
            } else {
                Palette::workspace(ui).accent
            },
        );
        let today = device.today.map_or_else(
            || "Today usage unavailable".to_owned(),
            |total| format!("Today · {} tokens", format_tokens(total)),
        );
        ui.strong(&device.name)
            .on_hover_text(format!("{}\n{today}", device.id));
        if local {
            ui.small("This device");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if can_remove && device.stale && !local {
                let armed = pending.as_ref().is_some_and(|(id, _)| *id == device.id);
                let label = if armed { "Confirm removal" } else { "Remove" };
                let button = ui.button(label);
                if button.clicked() && armed {
                    confirmed = true;
                } else if button.clicked() {
                    *pending = Some((device.id.clone(), Instant::now() + CONFIRM_FOR));
                } else if armed && button.clicked_elsewhere() {
                    *pending = None;
                }
            }
            let shown = ui.small(presence(device, local, Utc::now()));
            if let Some(at) = device.received_at {
                let at = at.with_timezone(&Local).format("%b %e, %H:%M");
                shown.on_hover_text(at.to_string());
            }
        });
    });
    if !device.system.is_empty() {
        note(ui, &device.system);
    }
    confirmed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::HubSettings;
    use crate::hub_client::{SessionPages, Upload};
    use crate::usage::Snapshot;
    use crate::windows::settings_rows::drawn;
    use chrono::TimeDelta;
    use eframe::egui::Context;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::Path;

    const SECRET: &str = "generated-loopback-secret";

    fn hub() -> Hub {
        start(HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap())
    }

    fn start(settings: HubSettings) -> Hub {
        let hub = Hub::start(settings).unwrap();
        let snapshot = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![],
        };
        hub.publish(&snapshot, Utc::now(), None, None, None, false);
        hub
    }

    fn open(root: &Path) -> (Receiver, Context) {
        let ctx = Context::default();
        (Receiver::open(root, &ctx), ctx)
    }

    fn connect(receiver: &mut Receiver, address: &str, secret: &str, ctx: &Context) {
        receiver.edit(None);
        receiver.name = "Fixture Hub".to_owned();
        receiver.address = address.to_owned();
        receiver.secret.push_str(secret);
        receiver.save(ctx);
        assert_eq!(receiver.error, None);
    }

    fn wait(receiver: &mut Receiver, ctx: &Context, done: impl Fn(&Receiver) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(receiver) {
            assert!(Instant::now() < deadline, "{:?}", receiver.state.status);
            std::thread::sleep(Duration::from_millis(10));
            receiver.poll(ctx, false, false);
        }
    }

    fn row(id: &str, stale: bool, minutes: i64) -> serde_json::Value {
        json!({
            "deviceId": id, "hostname": format!("{id} PC"), "platform": "win32",
            "osVersion": "11", "agentRuntime": "electron-widget", "agentVersion": "0.108.0",
            "stale": stale, "receivedAt": Utc::now() - TimeDelta::minutes(minutes),
        })
    }

    #[test]
    fn a_new_profile_asks_for_a_hub_and_saves_nothing_until_it_is_entered() {
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        assert!(!receiver.is_client());
        receiver.set_client(true, &ctx);
        assert!(open(root.path()).0.is_client());

        let labels = drawn(|ui| receiver.connection_ui(ui));
        assert!(labels.contains_key("Enter a Hub URL to start syncing"));
        for label in ["Hub name", "Hub URL", "Secret", "Paste secret", "Cancel"] {
            assert_eq!(labels.get(label), Some(&true), "{label}");
        }
        assert_eq!(labels.get("Save"), Some(&false));
        assert!(!labels.contains_key("Remove Hub"));

        receiver.address = "http://127.0.0.1:9".to_owned();
        assert!(drawn(|ui| receiver.connection_ui(ui))["Save"]);
        let labels = drawn(|ui| {
            let mut models = model_settings::Settings::open(root.path(), root.path());
            receiver.additional_ui(ui, &mut models, None, |_| unreachable!());
        });
        assert!(labels.contains_key("Additional sync"));
    }

    #[test]
    fn a_loopback_hub_reports_connected_rejected_and_refused() {
        let hub = hub();
        let address = format!("http://{}", hub.address);
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        connect(&mut receiver, &address, SECRET, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        let labels = drawn(|ui| {
            receiver.connection_ui(ui);
            receiver.devices_ui(ui, Devices::Connected);
            receiver.this_device_ui(ui);
        });
        for label in ["Connected", "Change connection", "1/1 online"] {
            assert!(labels.contains_key(label), "{label}: {labels:?}");
        }
        assert!(!labels.contains_key("Not uploaded yet"));
        receiver.share_usage(true);
        assert!(drawn(|ui| receiver.connection_ui(ui)).contains_key("Not uploaded yet"));
        receiver.share_usage(false);
        assert!(!labels.contains_key("Connect"));
        assert!(labels["Share local usage with this Hub"]);
        assert!(!labels["Live"]);
        let saved = std::fs::read_to_string(root.path().join("hub-profiles.json")).unwrap();
        assert!(!saved.contains(SECRET));

        receiver.set_client(false, &ctx);
        assert!(!receiver.is_client() && receiver.connection.is_none());
        let (mut receiver, ctx) = open(root.path());
        assert!(!receiver.is_client() && receiver.connection.is_none());
        receiver.set_client(true, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);

        connect(&mut receiver, &address, "another-secret", &ctx);
        wait(&mut receiver, &ctx, |r| {
            r.state.status == Status::Unauthorized
        });
        let labels = drawn(|ui| receiver.connection_ui(ui));
        for label in ["Can't reach the hub", "Wrong or missing secret", "Connect"] {
            assert!(labels.contains_key(label), "{label}: {labels:?}");
        }

        receiver.edit(receiver.managed);
        assert!(drawn(|ui| receiver.connection_ui(ui)).contains_key("Remove Hub"));

        drop(hub);
        connect(&mut receiver, &address, SECRET, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.failure.is_some());
        let labels = drawn(|ui| receiver.connection_ui(ui));
        assert!(
            labels.contains_key("Connection refused: hub not running or wrong port"),
            "{labels:?}"
        );
    }

    #[test]
    fn uploads_wait_for_the_chosen_frequency_after_the_first_one() {
        let hub = hub();
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        connect(
            &mut receiver,
            &format!("http://{}", hub.address),
            SECRET,
            &ctx,
        );
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        assert_eq!(receiver.upload_label(), "Live");
        let labels = drawn(|ui| receiver.content_ui(ui, false, false, false));
        assert!(!labels["Session usage"] && !labels["Session titles"]);
        receiver.share_usage(true);
        let labels = drawn(|ui| receiver.content_ui(ui, true, false, false));
        assert!(labels["Session usage"] && !labels["Session titles"]);
        receiver.confirm_titles = true;
        let labels = drawn(|ui| receiver.content_ui(ui, true, true, true));
        assert!(labels["Session titles"] && labels["Enable title sync"]);
        assert!(!receiver.title_sharing.enabled(&receiver.profiles, 1));
        // The question goes away with Session usage and doesn't come back.
        let labels = drawn(|ui| receiver.content_ui(ui, true, false, false));
        assert!(!labels.contains_key("Enable title sync") && !receiver.confirm_titles);

        let offer = |receiver: &mut Receiver, version| offer(receiver, version, true);
        assert!(offer(&mut receiver, Some(1)) && offer(&mut receiver, Some(2)));
        receiver.set_upload_minutes(10);
        assert_eq!(
            receiver.upload_text(Utc::now()),
            "Not uploaded yet · Every 10 minutes"
        );
        assert!(!offer(&mut receiver, Some(3)));
        // A pause in local readings doesn't restart the wait.
        assert!(!offer(&mut receiver, None) && !offer(&mut receiver, Some(4)));
        receiver.uploaded.as_mut().unwrap().at -= Duration::from_secs(601);
        assert!(offer(&mut receiver, Some(4)));
        assert!(!offer(&mut receiver, Some(5)));
        receiver.share_sessions(true);
        assert!(offer(&mut receiver, Some(5)));
        receiver.share_usage(false);
        assert!(!offer(&mut receiver, Some(6)));
        receiver.share_usage(true);
        assert!(offer(&mut receiver, Some(6)));
        assert_eq!(open(root.path()).0.upload_label(), "Every 10 minutes");
    }

    #[test]
    fn local_only_offers_title_removal_only_while_a_hub_holds_titles() {
        let root = tempfile::tempdir().unwrap();
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let hub = start(settings.in_profile(root.path()).with_session_titles(true));
        let (mut receiver, ctx) = open(root.path());
        let offered = |receiver: &mut Receiver| {
            drawn(|ui| receiver.shared_titles_ui(ui)).contains_key("Remove shared titles")
        };
        let address = format!("http://{}", hub.address);
        connect(&mut receiver, &address, SECRET, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        receiver.share_usage(true);
        receiver.share_sessions(true);
        assert!(!offered(&mut receiver));
        receiver.share_titles(true);
        wait(&mut receiver, &ctx, |r| r.title_owner(None).is_some());

        receiver.set_client(false, &ctx);
        assert!(offered(&mut receiver));
        receiver.title_sharing.retire_all(&mut receiver.profiles);
        assert!(!offered(&mut receiver));
        assert!(receiver.profiles.cleanup_owners().next().is_some());
        wait(&mut receiver, &ctx, |r| {
            r.profiles.cleanup_owners().next().is_none()
        });
        assert!(!receiver.is_client() && receiver.connection.is_none());
    }

    /// Whether a summary was built and handed to the sender.
    fn offer(receiver: &mut Receiver, version: Option<u64>, complete: bool) -> bool {
        let mut sent = false;
        receiver.offer_usage(version, complete, None, |device, _, _| {
            sent = true;
            Some(Upload {
                device: device.into(),
                bytes: b"{}".to_vec().into(),
                daily_bytes: None,
                expires: Utc::now(),
                session_pages: SessionPages::Disabled,
                titles: None,
            })
        });
        sent
    }

    #[test]
    fn missing_scans_delay_the_first_upload_briefly_and_never_use_up_a_slot() {
        let hub = hub();
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        let address = format!("http://{}", hub.address);
        connect(&mut receiver, &address, SECRET, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        receiver.set_upload_minutes(30);
        receiver.share_usage(true);

        // This Hub has nothing from this device, so any total is an improvement.
        assert!(offer(&mut receiver, Some(1), false));
        assert!(!offer(&mut receiver, Some(2), false));
        assert!(offer(&mut receiver, Some(3), true));
        assert!(!offer(&mut receiver, Some(4), true));
        assert!(!offer(&mut receiver, Some(5), false));

        // After a restart it does, and the missing scans get a moment.
        let restart = |receiver: &mut Receiver| {
            receiver.outbound = None;
            receiver.uploaded = None;
            receiver.first_upload_by = None;
        };
        let id = receiver.local_device().unwrap().to_owned();
        let rows = DeviceSummary::read(&json!([row(&id, true, 60)]), Utc::now());
        receiver.state.snapshot.as_mut().unwrap().devices = rows.into();
        restart(&mut receiver);
        assert!(!offer(&mut receiver, Some(6), false));
        assert!(!offer(&mut receiver, Some(7), false));
        assert!(offer(&mut receiver, Some(8), true));

        restart(&mut receiver);
        assert!(!offer(&mut receiver, Some(9), false));
        let until = receiver.first_upload_by.unwrap();
        assert!(until <= Instant::now() + super::super::FIRST_UPLOAD_WAIT);
        receiver.first_upload_by = Some(Instant::now());
        assert!(offer(&mut receiver, Some(9), false));
        assert!(offer(&mut receiver, Some(10), true));

        // Turning a sharing choice off is never held back.
        restart(&mut receiver);
        receiver.cancel_upload();
        assert!(offer(&mut receiver, Some(11), false));
    }

    #[test]
    fn devices_lead_with_this_one_and_only_offline_ones_can_be_removed() {
        let rows = json!([
            row("offline", true, 180),
            row("older", false, 20),
            row("newer", false, 1),
            row("local", false, 5),
        ]);
        let devices = DeviceSummary::read(&rows, Utc::now());
        let order: Vec<_> = sorted(&devices, Some("local"))
            .iter()
            .map(|row| row.id.as_str())
            .collect();
        assert_eq!(order, ["local", "newer", "older", "offline"]);
        assert_eq!(online(&devices), "3/4 online");
        assert_eq!(devices[0].system, "Windows 11 · Widget v0.108.0");

        for (index, local, removable) in [(0, false, true), (0, true, false), (1, false, false)] {
            let mut pending = None;
            let labels = drawn(|ui| {
                device_row(ui, &devices[index], local, true, &mut pending);
            });
            assert_eq!(labels.contains_key("Remove"), removable);
            assert_eq!(labels.contains_key("This device"), local);
        }
        let mut pending = Some(("offline".to_owned(), Instant::now() + CONFIRM_FOR));
        let labels = drawn(|ui| {
            device_row(ui, &devices[0], false, true, &mut pending);
        });
        assert!(labels.contains_key("Confirm removal"));
        assert!(labels.contains_key("Offline · Synced 3h ago"), "{labels:?}");
    }

    #[test]
    fn ages_round_like_the_reference() {
        let now = Utc::now();
        for (seconds, text) in [
            (-5, "just now"),
            (44, "just now"),
            (45, "1m ago"),
            (59 * 60, "59m ago"),
            (60 * 60, "1h ago"),
            (36 * 3600, "2d ago"),
        ] {
            assert_eq!(age(now - TimeDelta::seconds(seconds), now), text);
        }
    }
}
