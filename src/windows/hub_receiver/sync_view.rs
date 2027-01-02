//! The connection, device and content cards of Multi-device Sync.

use super::super::appearance::Palette;
use super::super::device_icons::{self, Key};
use super::super::model_settings;
use super::Receiver;
use super::profiles::UPLOAD_MINUTES;
use crate::desktop_locale::{self, Language, fill, phrase, tokens_label};
use crate::desktop_look::rows::{
    self, Side, fold_row, hint_field, menu, note, rule, switch_row, text_edit,
};
use crate::desktop_look::{Look, icons};
use crate::device_kind;
use crate::hub::{DeviceSummary, Hub, LOCAL_DEVICE_ID};
use crate::hub_build::{Build, Condition, Runtime};
use crate::hub_client::{Connection, State, Status, UploadStatus};
use crate::hub_endpoint::{Endpoint, is_short_secret};
use chrono::{DateTime, Local, Utc};
use eframe::egui::{
    Align, Button, Color32, Label, Layout, RichText, Sense, Stroke, Ui, ViewportCommand, pos2, vec2,
};
use std::cmp::Reverse;
use std::fmt::Display;
use std::time::{Duration, Instant};
use zeroize::Zeroize;

const UPLOAD_LABELS: [&str; 4] = [
    "Live",
    "Every 10 minutes",
    "Every 20 minutes",
    "Every 30 minutes",
];
const CONFIRM_FOR: Duration = Duration::from_secs(3);
pub(in crate::windows) const AGE_REFRESH: Duration = Duration::from_secs(30);

/// Which device list to show.
#[derive(Clone, Copy)]
pub(in crate::windows) enum Devices<'a> {
    Hosted(&'a Hub),
    Connected,
}

pub(in crate::windows) fn online(devices: &[DeviceSummary], language: Language) -> String {
    if devices.is_empty() {
        return String::new();
    }
    let online = devices.iter().filter(|device| !device.stale).count();
    let gaps: [(&str, &dyn Display); 2] = [("online", &online), ("total", &devices.len())];
    language.fill("{online}/{total} online", &gaps)
}

#[derive(Default)]
pub(super) enum BuildCheck {
    #[default]
    Idle,
    Checking(u64),
    Ready(u64, Build),
}

impl BuildCheck {
    fn epoch(state: &State) -> Option<u64> {
        state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected)
            .map(|snapshot| snapshot.connection_epoch)
    }

    fn accept(&mut self, epoch: Option<u64>, reply: Option<(u64, Build)>) {
        let current = match self {
            Self::Idle => None,
            Self::Checking(epoch) | Self::Ready(epoch, _) => Some(*epoch),
        };
        if current != epoch {
            *self = Self::Idle;
        }
        if let (Some((reply_epoch, build)), Self::Checking(asked)) = (reply, &*self)
            && reply_epoch == *asked
        {
            *self = Self::Ready(reply_epoch, build);
        }
    }

    pub(super) fn poll(&mut self, connection: &Connection, state: &State) {
        self.accept(Self::epoch(state), connection.build_reply());
    }

    /// What kind of Hub it is, and whether its version needs attention.
    fn ui(&mut self, ui: &mut Ui, connection: &Connection, state: &State) {
        let Some(epoch) = Self::epoch(state) else {
            return;
        };
        if matches!(self, Self::Idle) && connection.check_build(epoch) {
            *self = Self::Checking(epoch);
        }
        let Self::Ready(checked, build) = self else {
            return;
        };
        if *checked != epoch {
            return;
        }
        let kind = match build.runtime {
            Runtime::Rust => "Rust Hub",
            Runtime::App => "Built-in Hub",
            Runtime::Standalone => "Standalone Hub",
            Runtime::Node => "Node Hub",
            Runtime::Worker => "Cloudflare Worker",
            // An unknown Hub that works needs no word about it.
            Runtime::Unknown => return,
        };
        let kind = phrase(ui, kind);
        let text = match (&build.version, build.condition) {
            (Some(version), _) => format!("{kind} {version}"),
            (None, Condition::Older) => {
                format!("{kind} · {}", phrase(ui, "Hub update available"))
            }
            (None, Condition::Newer) => format!("{kind} · {}", phrase(ui, "Newer Hub build")),
            (None, _) => kind.to_owned(),
        };
        note(ui, text);
    }
}

impl Receiver {
    pub(in crate::windows) fn devices(&self) -> &[DeviceSummary] {
        self.state
            .snapshot
            .as_ref()
            .map_or(&[], |snapshot| &snapshot.devices)
    }

    /// The device ID this app uploads as, while it shares usage.
    pub(super) fn local_device(&self) -> Option<&str> {
        self.profiles.usage_device(self.active?)
    }

    pub(in crate::windows) fn error_ui(&self, ui: &mut Ui) {
        if let Some(error) = self.error {
            ui.colored_label(ui.visuals().error_fg_color, phrase(ui, error));
        }
    }

    /// Whether the form of a Hub is open, which it is until there is one.
    pub(in crate::windows) fn changes_connection(&self) -> bool {
        self.profiles.hubs().is_empty() || self.adding || self.editing.is_some()
    }

    /// Returns where a line to the device list starts, unless a form is in between.
    pub(in crate::windows) fn connection_ui(&mut self, ui: &mut Ui) -> Option<f32> {
        let editing = self.changes_connection();
        let (status, detail) = self.status();
        let palette = Palette::workspace(ui);
        let error = ui.visuals().error_fg_color;
        let (icon, color) = match self.state.status {
            Status::Connected => (icons::LINKED, palette.success()),
            Status::Connecting => (icons::WAITING, palette.secondary),
            Status::Disconnected => (icons::UNLINKED, palette.secondary),
            _ => (icons::UNLINKED, error),
        };
        let bottom = rows::node(ui, icon, Some(color), |ui| {
            if editing {
                ui.label(rows::heading(ui, phrase(ui, status)));
            } else {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if rows::icon_button(ui, icons::EDIT, "Change connection").clicked() {
                            self.edit(self.managed);
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            self.picker_ui(ui);
                        });
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    rows::pill(ui, phrase(ui, status), color, Look::of(ui).text);
                    let endpoint = self.endpoint.as_ref();
                    if self.state.status == Status::Connected
                        && let Some(network) = endpoint.and_then(Endpoint::network_in_use)
                    {
                        note(ui, network);
                    }
                    if self.connection.is_none()
                        && let Some(id) = self.managed
                        && ui.button(phrase(ui, "Connect")).clicked()
                    {
                        self.select(id, ui.ctx());
                    }
                    if self.local_device().is_some() {
                        note(
                            ui,
                            self.upload_text(desktop_locale::language(ui), Utc::now()),
                        );
                    }
                });
                if !self.sending_to_own_hub()
                    && let Some(connection) = &self.connection
                {
                    self.build.ui(ui, connection, &self.state);
                }
            }
            if let Some(detail) = detail {
                ui.label(RichText::new(phrase(ui, &detail)).small().color(error));
            }
            let status = self
                .connection
                .as_ref()
                .map_or(UploadStatus::Idle, Connection::upload_status);
            if let Some(problem) = upload_problem(&status) {
                note(ui, problem);
            }
            self.error_ui(ui);
        });
        if editing {
            rule(ui);
            self.connection_form(ui);
        }
        (!editing).then_some(bottom)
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
        let selected = name(self.managed).unwrap_or_else(|| phrase(ui, "Choose a Hub").to_owned());
        let mut chosen = None;
        let list = |ui: &mut Ui| {
            let options = hubs
                .iter()
                .filter_map(|hub| name(Some(hub.id)))
                .chain(std::iter::once(phrase(ui, "Add Hub…").to_owned()));
            for (index, name) in options.enumerate() {
                if ui.selectable_label(name == selected, &name).clicked() {
                    chosen = Some(index);
                }
            }
        };
        // The name reads as a title until the pointer or the keyboard reaches it.
        let title = rows::heading(ui, selected.as_str());
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = vec2(0.0, 1.0);
            ui.spacing_mut().interact_size.y = 20.0;
            let button = &mut ui.visuals_mut().widgets.inactive;
            button.weak_bg_fill = Color32::TRANSPARENT;
            button.bg_stroke = Stroke::NONE;
            let menu = rows::combo("Hub", title).width(0.0).truncate();
            let response = menu.show_ui(ui, list).response;
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_label("Hub"));
        });
        let Some(index) = chosen else {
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

    fn upload_text(&self, language: Language, now: DateTime<Utc>) -> String {
        let local = self.local_device();
        let uploaded = self
            .devices()
            .iter()
            .find(|device| Some(device.id.as_str()) == local)
            .and_then(|device| device.received_at)
            .map_or_else(
                || language.phrase("Not uploaded yet").to_owned(),
                |at| language.fill("Last upload {age}", &[("age", &language.age(at, now))]),
            );
        match self.upload_label() {
            "Live" => uploaded,
            interval => format!("{uploaded} · {}", language.phrase(interval)),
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
                    || hub.second.as_deref().unwrap_or_default() != self.second.trim()
                    || !self.secret.is_empty()
            })
    }

    fn connection_form(&mut self, ui: &mut Ui) {
        let name = text_edit(&mut self.name).char_limit(120);
        hint_field(ui, "Hub name", "Home / Worker", name);
        let address = text_edit(&mut self.address).char_limit(2048);
        if hint_field(ui, "Hub URL", "http://hub-host:17321", address).changed() {
            // A typed secret belongs to the address it was entered for.
            self.secret.zeroize();
        }
        let second = text_edit(&mut self.second).char_limit(2048);
        hint_field(
            ui,
            "Second URL (optional)",
            "http://100.x.y.z:17321",
            second,
        );
        note(
            ui,
            "With the home and Tailscale URLs of a Hub, this computer stays connected at home and away.",
        );
        ui.add_space(3.0);
        let secret = ui.label(phrase(ui, "Secret"));
        ui.horizontal(|ui| {
            let mut field = text_edit(&mut self.secret)
                .id_salt("desktop-hub-secret")
                .password(true)
                .char_limit(512)
                .desired_width((ui.available_width() - 36.0).max(100.0))
                .hint_text(phrase(
                    ui,
                    if self.editing.is_some() {
                        "Leave blank to keep the saved secret"
                    } else {
                        "shared secret"
                    },
                ))
                .show(ui);
            field.state.clear_undoer();
            field.state.store(ui.ctx(), field.response.id);
            let id = field.response.id;
            field.response.response.labelled_by(secret.id);
            let paste = rows::field_button(ui, icons::PASTE, "Paste secret");
            if paste.on_hover_text(phrase(ui, "Paste secret")).clicked() {
                self.secret.zeroize();
                ui.memory_mut(|memory| memory.request_focus(id));
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestPaste);
            }
        });
        if !self.secret.is_empty() && is_short_secret(&self.secret) {
            note(
                ui,
                "This secret is short, so it can be guessed. Set one of at least 16 characters on the Hub.",
            );
        }
        switch_row(ui, "Share local usage with this Hub", &mut self.share);
        note(
            ui,
            "Your usage, plans and limits then show on your other devices.",
        );
        ui.add_space(3.0);
        let removable = self.editing.filter(|_| self.profiles.hubs().len() > 1);
        rows::actions(ui, |ui| {
            let save = Button::new(phrase(ui, "Save"));
            let ready = self.profiles.available() && self.drafted();
            if ui.add_enabled(ready, save).clicked() {
                self.save(ui.ctx());
            }
            if ui.button(phrase(ui, "Cancel")).clicked() {
                self.clear_form();
                self.error = None;
            }
            let remove = RichText::new(phrase(ui, "Remove Hub")).color(ui.visuals().error_fg_color);
            if let Some(id) = removable
                && ui.button(remove).clicked()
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

    /// `rail` is where a line from the connection starts.
    pub(in crate::windows) fn devices_ui(
        &mut self,
        ui: &mut Ui,
        source: Devices,
        rail: Option<f32>,
    ) {
        let hosted;
        let (devices, local, syncing) = match source {
            Devices::Hosted(hub) => {
                hosted = hub.devices();
                let own = |id| hosted.iter().any(|row| row.id == id);
                let computer = self.profiles.computer();
                // The Hub names this computer by its own ID once it gets the sessions too.
                let local = if own(LOCAL_DEVICE_ID) || !own(computer) {
                    LOCAL_DEVICE_ID
                } else {
                    computer
                };
                (hosted.as_slice(), Some(local), true)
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
        if rail.is_none() {
            rule(ui);
        }
        let hub = match source {
            Devices::Hosted(_) => None,
            Devices::Connected => self.active,
        };
        let look = Look::of(ui);
        let rail_x = ui.max_rect().left() + 15.0;
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.horizontal(|ui| {
                ui.add_space(rows::NODE);
                note(ui, "Devices");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    note(ui, online(devices, desktop_locale::language(ui)));
                });
            });
        });
        if devices.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(rows::NODE);
                note(
                    ui,
                    if syncing {
                        "No device has synced yet"
                    } else {
                        "Devices appear here once syncing starts"
                    },
                );
            });
        }
        let mut from = rail.map(|bottom| bottom + 4.0);
        for device in sorted(devices, local) {
            let is_local = Some(device.id.as_str()) == local;
            ui.add_space(5.0);
            // One line joins the devices, with a gap around each mark.
            let mark = pos2(rail_x, ui.cursor().top() + 9.0);
            if let Some(from) = from {
                let line = Stroke::new(1.0, look.line(0.18));
                ui.painter().vline(rail_x, from..=mark.y - 10.0, line);
            }
            from = Some(mark.y + 10.0);
            let ink = if device.stale { look.muted } else { look.text };
            device_icons::paint_system(ui, &device.system, mark, 13.0, ink);
            ui.push_id(&device.id, |ui| {
                let key = if is_local {
                    Key::THIS
                } else {
                    Key(hub, &device.id)
                };
                if device_row(ui, device, is_local, key, syncing, &mut pending) {
                    confirmed = pending.take().map(|(id, _)| id);
                }
            });
        }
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
                if hub.removing() {
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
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

    /// Whether the device list has a row for this computer.
    pub(in crate::windows) fn lists_this_device(&self) -> bool {
        let local = self.local_device();
        local.is_some_and(|id| self.devices().iter().any(|device| device.id == id))
    }

    /// What this computer sends to the saved Hub, and how often.
    pub(in crate::windows) fn this_device_ui(&mut self, ui: &mut Ui) {
        let Some(id) = self.active else {
            return;
        };
        let mut share = self.profiles.usage_device(id).is_some();
        let same_hub = self.sending_to_own_hub();
        ui.add_enabled_ui(share || !same_hub, |ui| {
            if switch_row(ui, "Share local usage with this Hub", &mut share) {
                self.share_usage(share);
            }
        })
        .response
        .on_hover_text(phrase(ui, STOPS));
        if same_hub {
            note(
                ui,
                "This app already publishes local usage, plans and limits to its own Hub.",
            );
        } else if share {
            let labels = UPLOAD_LABELS.iter();
            let label = "Sync upload frequency";
            if let Some(index) = menu(ui, label, self.upload_label(), labels) {
                self.set_upload_minutes(UPLOAD_MINUTES[index]);
            }
        }
    }

    /// Whether views and exports of all devices read the history of the Hub.
    fn download_ui(&mut self, ui: &mut Ui) {
        let Some(id) = self.active.filter(|_| !self.sending_to_own_hub()) else {
            return;
        };
        let mut download = self.downloads_history();
        if switch_row(
            ui,
            "Download Hub history for all-device views and exports",
            &mut download,
        ) && let Err(error) = self.profiles.download_history(id, download)
        {
            self.error = Some(error);
        }
    }

    /// Optional content. `host` has the switches of a Hub on this computer, which `host_ui` draws.
    pub(in crate::windows) fn additional_ui(
        &mut self,
        ui: &mut Ui,
        models: &mut model_settings::Settings,
        host: Option<&[bool]>,
        host_ui: impl FnOnce(&mut Ui),
    ) -> model_settings::Change {
        let mut change = model_settings::Change::None;
        let shares = self
            .active
            .filter(|id| self.profiles.usage_device(*id).is_some());
        let spend = shares.is_some_and(|id| self.profiles.shares_spend(id));
        let lifetime = self.shares_lifetime_history();
        let sessions = shares.is_some_and(|id| self.profiles.shares_sessions(id));
        let details = shares.is_some_and(|id| self.profiles.shares_details(id));
        let projects = shares.is_some_and(|id| self.profiles.shares_projects(id));
        let titles = shares.is_some_and(|id| self.title_sharing.enabled(&self.profiles, id));
        let mut switches = host.unwrap_or_default().to_vec();
        if self.active.is_some() {
            switches.extend([spend, lifetime, sessions, details, projects, titles]);
        }
        let on = switches.iter().filter(|on| **on).count();
        let detail = if switches.is_empty() {
            String::new()
        } else {
            let gaps: [(&str, &dyn Display); 2] = [("count", &on), ("total", &switches.len())];
            fill(ui, "{count}/{total} on", &gaps)
        };
        fold_row(ui, "Additional sync", &detail, None, |ui| {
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
                self.download_ui(ui);
                let choices = [spend, lifetime, sessions, details, projects, titles];
                self.content_ui(ui, shares.is_some(), choices);
                if on == 0 {
                    note(ui, "Additional sync is off for this Hub on this device.");
                }
            }
            if self.profiles.cleanup_owners().next().is_some() {
                ui.label(phrase(
                    ui,
                    "Removal of previously shared titles is pending. Try again.",
                ));
                if ui.button(phrase(ui, "Retry title removal")).clicked() {
                    self.title_sharing.retry();
                }
            }
            if let Some(error) = self.title_sharing.error() {
                ui.label(phrase(ui, error));
            }
            if self.state.status == Status::Connected
                && let Some(connection) = &self.connection
            {
                change = self.shared.ui(ui, connection, models, &mut self.automatic);
            }
        });
        self.pending_names_ui(ui, false);
        change
    }

    /// The name of this computer on every Hub. True when it changed.
    pub(in crate::windows) fn device_id_ui(&mut self, ui: &mut Ui, hosted: Option<&Hub>) -> bool {
        let saved = self.profiles.chosen_id();
        let mut text = self.device_id.clone().unwrap_or_else(|| saved.to_owned());
        let field = text_edit(&mut text).char_limit(128);
        hint_field(ui, "Device ID", "auto (hostname)", field).on_hover_text(phrase(
            ui,
            "Names this computer on every Hub, where other devices can read it. Leave it empty to show the name of the computer.",
        ));
        let changed = text.trim() != saved;
        self.device_id = (text != saved).then_some(text);
        let mut save = false;
        if changed {
            rows::actions(ui, |ui| {
                save = ui.button(phrase(ui, "Save")).clicked();
                if ui.button(phrase(ui, "Cancel")).clicked() {
                    self.device_id = None;
                }
            });
        }
        self.pending_names_ui(ui, true);
        let hosted = || hosted.map(Hub::devices).unwrap_or_default();
        save && self.save_device_id(&hosted(), ui.ctx())
    }

    /// `removes` is about devices with an earlier ID instead of names.
    fn pending_names_ui(&mut self, ui: &mut Ui, removes: bool) {
        if !self.profiles.name_jobs().any(|(_, job)| job == removes) {
            return;
        }
        ui.label(phrase(
            ui,
            if removes {
                "A Hub still has this computer under its earlier ID. Its removal is pending."
            } else {
                "A Hub still has what this computer no longer shares. Its removal is pending."
            },
        ));
        ui.horizontal_wrapped(|ui| {
            if ui.button(phrase(ui, "Retry now")).clicked() {
                self.name_removal.retry();
            }
            if ui.button(phrase(ui, "Stop trying")).clicked()
                && let Err(error) = self.profiles.abandon_names(removes)
            {
                self.error = Some(error);
            }
        });
    }

    /// A disconnected Hub keeps the titles it was sent, so they can be removed
    /// without connecting again.
    fn shared_titles_ui(&mut self, ui: &mut Ui) {
        if self.profiles.shares_any_projects() {
            ui.label(phrase(
                ui,
                "A saved Hub still holds project names from this device.",
            ));
            if ui.button(phrase(ui, "Remove project names")).clicked()
                && let Err(error) = self.profiles.end_projects()
            {
                self.error = Some(error);
            }
        }
        if !self.profiles.title_grants().any(|(_, grant)| grant.armed) {
            return;
        }
        ui.label(phrase(
            ui,
            "A saved Hub still holds session titles from this device.",
        ));
        if ui.button(phrase(ui, "Remove shared titles")).clicked() {
            self.title_sharing.retire_all(&mut self.profiles);
        }
    }

    fn content_ui(
        &mut self,
        ui: &mut Ui,
        shares: bool,
        [
            mut spend,
            mut lifetime,
            mut sessions,
            mut details,
            mut projects,
            mut titles,
        ]: [bool; 6],
    ) {
        ui.add_enabled_ui(shares, |ui| {
            if spend_row(ui, &mut spend) {
                self.share_spend(spend);
            }
        });
        note(ui, SPEND);
        ui.add_enabled_ui(shares, |ui| {
            if lifetime_history_row(ui, &mut lifetime) {
                self.share_lifetime_history(lifetime);
            }
        });
        ui.add_enabled_ui(shares, |ui| {
            if switch_row(ui, "Session usage", &mut sessions) {
                self.share_sessions(sessions);
            }
        });
        note(ui, "Send token counts for each session without its name.");
        ui.add_enabled_ui(shares && sessions, |ui| {
            if switch_row(ui, "Session details", &mut details) {
                self.share_details(details);
            }
        });
        note(
            ui,
            "Send the time, models and cost of each session, which one started it and whether it is running.",
        );
        ui.add_enabled_ui(shares && sessions, |ui| {
            if switch_row(ui, "Project names", &mut projects) {
                self.share_projects(projects);
            }
        });
        note(
            ui,
            "Let other devices show the tokens, models and cost of each project. Folders are never sent.",
        );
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
        let hub = self
            .profiles
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == self.active);
        let destination = hub.map_or(phrase(ui, "this Hub"), |hub| hub.name.as_str());
        if ask_for_titles(ui, &mut self.confirm_titles, destination) {
            self.share_titles(true);
        }
    }
}

/// Asks while `open` whether the titles may go to `destination`. True when the person agrees.
pub(in crate::windows) fn ask_for_titles(ui: &mut Ui, open: &mut bool, destination: &str) -> bool {
    let mut agreed = false;
    if *open {
        ui.strong(phrase(ui, "Share session titles?"));
        ui.label(fill(ui, "Send session titles to {destination}? Titles may reveal project, client or work information. The server administrator and devices with shared access can read them. Message bodies are never uploaded.", &[("destination", &destination)]));
        ui.horizontal_wrapped(|ui| {
            if ui.button(phrase(ui, "Enable title sync")).clicked() {
                *open = false;
                agreed = true;
            }
            if ui.button(phrase(ui, "Cancel")).clicked() {
                *open = false;
            }
        });
    }
    agreed
}

const STOPS: &str = "Turning this off stops uploads of usage, plans and limits, and removes shared names. The totals on the Hub stay there.";

/// What the choice about spend sends.
pub(in crate::windows) const SPEND: &str = "Send what was spent from each balance today, in 7 days, this month and in total, and since when.";

pub(in crate::windows) fn spend_row(ui: &mut Ui, on: &mut bool) -> bool {
    switch_row(ui, "Spend from balances", on)
}

pub(in crate::windows) fn lifetime_history_row(ui: &mut Ui, on: &mut bool) -> bool {
    let changed = switch_row(ui, "Lifetime usage history", on);
    note(
        ui,
        "Share older usage, daily models and activity totals with this Hub.",
    );
    changed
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

/// The icon of this computer.
pub(in crate::windows) fn this_icon(ui: &mut Ui) {
    let name = phrase(ui, "This device’s icon");
    let width = device_icons::menu_width(ui, Key::THIS, device_kind::host());
    rows::row(ui, name, None, width, |ui, _| {
        device_icons::menu(ui, Key::THIS, device_kind::host(), name, true);
    });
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

pub(in crate::windows) fn synced(
    at: DateTime<Utc>,
    now: DateTime<Utc>,
    language: Language,
) -> String {
    language.fill("Synced {age}", &[("age", &language.age(at, now))])
}

fn presence(device: &DeviceSummary, local: bool, now: DateTime<Utc>, language: Language) -> String {
    let synced = device.received_at.map(|at| synced(at, now, language));
    match (synced, device.stale) {
        (None, _) if local => language.phrase("Not uploaded yet").to_owned(),
        (Some(synced), true) => format!("{} · {synced}", language.phrase("Offline")),
        (None, true) => language.phrase("Offline").to_owned(),
        (synced, false) => synced.unwrap_or_default(),
    }
}

/// Returns true when the removal is confirmed.
fn device_row(
    ui: &mut Ui,
    device: &DeviceSummary,
    local: bool,
    key: Key<'_>,
    can_remove: bool,
    pending: &mut Option<(String, Instant)>,
) -> bool {
    let look = Look::of(ui);
    let mut confirmed = false;
    ui.horizontal(|ui| {
        ui.add_space(rows::NODE);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.spacing_mut().interact_size.y = 15.0;
            let today = device.today.map_or_else(
                || phrase(ui, "Today usage unavailable").to_owned(),
                |total| format!("{} · {}", phrase(ui, "Today"), tokens_label(ui, total)),
            );
            let mut below = false;
            ui.horizontal(|ui| {
                let color = if device.stale { look.muted } else { look.text };
                // A long name makes room for what follows it.
                let pill = if local {
                    let words = phrase(ui, "This device").to_owned();
                    let small = crate::desktop_look::font(ui, 9.0);
                    let words = ui.painter().layout_no_wrap(words, small, color);
                    words.size().x + 38.0
                } else {
                    0.0
                };
                let mut room = ui.available_width() - pill - 42.0;
                // In a narrow window the mark takes a line of its own.
                below = local && room < 64.0;
                if below {
                    room += pill;
                }
                ui.scope(|ui| {
                    ui.set_max_width(room.max(24.0));
                    let name = RichText::new(&device.name).color(color);
                    ui.add(Label::new(name).truncate())
                        .on_hover_text(format!("{}\n{today}", device.id));
                });
                if local && !below {
                    rows::pill(ui, phrase(ui, "This device"), look.accent, look.accent);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let detected = if local {
                        device_kind::host()
                    } else {
                        device.kind
                    };
                    let label = format!("{} · {}", phrase(ui, "Device icon"), device.name);
                    ui.spacing_mut().button_padding.y = 1.0;
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
                    device_icons::menu(ui, key, detected, &label, false);
                });
            });
            if below {
                rows::pill(ui, phrase(ui, "This device"), look.accent, look.accent);
            }
            if !device.system.is_empty() {
                note(ui, &device.system);
            }
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
                if device.stale {
                    let ring = Stroke::new(1.0, look.muted);
                    ui.painter().circle_stroke(rect.center(), 2.5, ring);
                } else {
                    let online = Palette::workspace(ui).success();
                    ui.painter().circle_filled(rect.center(), 3.0, online);
                }
                let shown = RichText::new(presence(
                    device,
                    local,
                    Utc::now(),
                    desktop_locale::language(ui),
                ));
                let removable = can_remove && device.stale && !local;
                // Long words go on below instead of making the page wider.
                let shown = ui.vertical(|ui| {
                    let button = if removable { 96.0 } else { 0.0 };
                    ui.set_max_width((ui.available_width() - button).max(60.0));
                    ui.label(shown.small().color(look.muted))
                });
                let shown = shown.inner;
                if let Some(at) = device.received_at {
                    let language = desktop_locale::language(ui);
                    shown.on_hover_text(language.numeric_moment(at.with_timezone(&Local), true));
                }
                if !removable {
                    return;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let armed = pending.as_ref().is_some_and(|(id, _)| *id == device.id);
                    let (label, color) = if armed {
                        ("Confirm removal", ui.visuals().error_fg_color)
                    } else {
                        ("Remove", look.muted)
                    };
                    let button = rows::text_button(ui, icons::REMOVE, Side::Left, label, color);
                    if button.clicked() && armed {
                        confirmed = true;
                    } else if button.clicked() {
                        *pending = Some((device.id.clone(), Instant::now() + CONFIRM_FOR));
                    } else if armed && button.clicked_elsewhere() {
                        *pending = None;
                    }
                });
            });
        });
    });
    confirmed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_look::rows::drawn;
    use crate::hub::HubSettings;
    use crate::hub_client::{Offer, Sessions};
    use crate::usage::Snapshot;
    use crate::windows::hub_receiver::Summary;
    use chrono::TimeDelta;
    use eframe::egui::Context;
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::path::Path;

    const SECRET: &str = "generated-loopback-secret";

    #[test]
    fn the_build_check_drops_a_reply_after_the_connection_changes() {
        let mut check = BuildCheck::Checking(7);
        check.accept(Some(8), Some((7, Build::unavailable())));
        assert!(matches!(check, BuildCheck::Idle));

        check = BuildCheck::Checking(8);
        check.accept(Some(8), Some((7, Build::unavailable())));
        assert!(matches!(check, BuildCheck::Checking(8)));
        check.accept(Some(8), Some((8, Build::unavailable())));
        assert!(matches!(check, BuildCheck::Ready(8, _)));
        check.accept(None, None);
        assert!(matches!(check, BuildCheck::Idle));
    }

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
        hub.publish_and_wait(&snapshot, Utc::now(), false);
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
        receiver.share = false;
        receiver.save(ctx);
        assert_eq!(receiver.error, None);
    }

    fn wait(receiver: &mut Receiver, ctx: &Context, done: impl Fn(&Receiver) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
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
        // One Save connects and shares, unless the switch in the form is off.
        let labels = drawn(|ui| receiver.connection_ui(ui));
        assert!(labels["Save"] && labels["Share local usage with this Hub"] && receiver.share);
        // A short secret still works.
        for (secret, warns) in [("generated-short", true), ("generated-longer", false)] {
            receiver.secret = secret.to_owned().into();
            let labels = drawn(|ui| receiver.connection_ui(ui));
            let warned = labels
                .keys()
                .any(|text| text.starts_with("This secret is short"));
            assert!(labels["Save"] && warned == warns, "{secret}");
        }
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
            receiver.devices_ui(ui, Devices::Connected, None);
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
        assert!(!labels.contains_key("Live"));
        let saved = std::fs::read_to_string(root.path().join("hub-profiles.json")).unwrap();
        assert!(!saved.contains(SECRET));

        receiver.set_client(false, &ctx);
        assert!(!receiver.is_client() && receiver.connection.is_none());
        let (mut receiver, ctx) = open(root.path());
        assert!(!receiver.is_client() && receiver.connection.is_none());
        receiver.set_client(true, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);

        connect(&mut receiver, &address, "another-secret", &ctx);
        // The status comes a moment before the connection ends.
        wait(&mut receiver, &ctx, |r| {
            r.state.status == Status::Unauthorized && r.connection.is_none()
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
    #[cfg(not(target_os = "macos"))]
    fn a_hub_with_two_addresses_stays_connected_at_the_other_one() {
        let secret = "synthetic-hub-secret-for-tests-0001";
        let settings = HubSettings::new("127.0.0.1:0", secret.into()).unwrap();
        let mut hub = start(settings);
        let other = std::net::SocketAddr::from(([127, 0, 0, 2], hub.address.port()));
        hub.open_address(other).unwrap();
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        receiver.second = format!("http://{other}");
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let first = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        receiver.edit(None);
        receiver.second = format!("http://{other}");
        receiver.address.clone_from(&first);
        receiver.secret.push_str(secret);
        receiver.save(&ctx);
        assert_eq!(receiver.error, None);
        // The secret and the usage go to the address that answers.
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        assert!(receiver.connection.as_ref().unwrap().sends_to(other));
        // When the address in use is gone, the connection goes on at the other one.
        let third = std::net::SocketAddr::from(([127, 0, 0, 3], hub.address.port()));
        hub.open_address(third).unwrap();
        receiver.edit(receiver.managed);
        receiver.address = format!("http://{third}");
        receiver.secret.push_str(secret);
        receiver.save(&ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        let used = |r: &Receiver| {
            Endpoint::socket_of(&r.endpoint.as_ref().unwrap().resource(&["stats"])).unwrap()
        };
        let before = used(&receiver);
        hub.close_address(before);
        receiver.refresh();
        wait(&mut receiver, &ctx, |r| used(r) != before);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        assert!([other, third].contains(&used(&receiver)));
        receiver.edit(receiver.managed);
        receiver.address.clone_from(&first);
        receiver.secret.push_str(secret);
        receiver.save(&ctx);
        // Without a new secret the second address can change or go.
        receiver.edit(receiver.managed);
        assert_eq!(receiver.second, format!("http://{other}/"));
        assert!(!receiver.drafted());
        receiver.second.clear();
        assert!(receiver.drafted());
        receiver.save(&ctx);
        wait(&mut receiver, &ctx, |r| r.state.failure.is_some());
        receiver.edit(receiver.managed);
        receiver.second = first;
        receiver.save(&ctx);
        assert_eq!(
            receiver.error,
            Some("Enter two different addresses, or only one.")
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
        let labels = drawn(|ui| receiver.content_ui(ui, false, [false; 6]));
        assert!(!labels["Lifetime usage history"]);
        assert!(!labels["Session usage"] && !labels["Session titles"]);
        assert!(!labels["Spend from balances"]);
        receiver.share_usage(true);
        let labels = drawn(|ui| receiver.content_ui(ui, true, [false; 6]));
        assert!(labels["Lifetime usage history"] && !receiver.shares_lifetime_history());
        assert!(labels["Session usage"] && !labels["Session titles"]);
        assert!(labels["Spend from balances"] && !receiver.shares_spend());
        assert!(!labels["Project names"] && !labels["Session details"]);
        receiver.confirm_titles = true;
        let labels = drawn(|ui| receiver.content_ui(ui, true, [true; 6]));
        assert!(labels["Session titles"] && labels["Enable title sync"]);
        assert!(!receiver.title_sharing.enabled(&receiver.profiles, 1));
        // The question goes away with Session usage and doesn't come back.
        let labels = drawn(|ui| receiver.content_ui(ui, true, [false; 6]));
        assert!(!labels.contains_key("Enable title sync") && !receiver.confirm_titles);

        let offer = |receiver: &mut Receiver, version| offer(receiver, version, true);
        assert!(offer(&mut receiver, Some(1)) && offer(&mut receiver, Some(2)));
        receiver.set_upload_minutes(10);
        assert_eq!(
            receiver.upload_text(Language::English, Utc::now()),
            "Not uploaded yet · Every 10 minutes"
        );
        assert!(!offer(&mut receiver, Some(3)));
        // A pause in local readings doesn't restart the wait once the Hub has the summary.
        wait(&mut receiver, &ctx, |r| {
            !r.connection.as_ref().unwrap().upload_waits()
        });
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
        // With titles off, none are sent whatever the Hub may hold.
        receiver.hide_titles(true);
        assert!(receiver.title_owner(None).is_none());
        receiver.hide_titles(false);
        assert!(receiver.title_owner(None).is_some());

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

    #[test]
    fn a_hub_loses_the_project_names_when_the_sharing_ends() {
        let hub = hub();
        let root = tempfile::tempdir().unwrap();
        let (mut receiver, ctx) = open(root.path());
        let address = format!("http://{}", hub.address);
        connect(&mut receiver, &address, SECRET, &ctx);
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        let empty = Snapshot {
            day: Local::now().date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: Vec::new(),
        };
        hub.publish_and_wait(&empty, Utc::now(), false);
        let held = || {
            let published = hub.dashboard_inventory();
            published.is_some_and(|all| all.devices.to_string().contains("Shop"))
        };
        let summary = |names: bool| {
            let mut device = json!({
                "updatedAt": Utc::now(), "projectsEnabled": names,
                "periods": {"allTime": {"totalTokens": 70, "clients": {"codex": 70}}},
                "periodWindows": {"today": {
                    "key": Utc::now().date_naive(), "endsAt": Utc::now() + TimeDelta::days(1),
                }},
            });
            if names {
                device["periods"]["allTime"]["projects"] =
                    json!({"shop": {"label": "Shop", "tokens": 70}});
            }
            device
        };
        // The connected Hub gets the next upload without names, and that is all it needs.
        receiver.share_usage(true);
        receiver.share_sessions(true);
        for names in [true, false] {
            receiver.share_projects(names);
            assert_eq!(receiver.profiles.name_jobs().count(), usize::from(!names));
            let deadline = Instant::now() + Duration::from_secs(60);
            while held() != names || receiver.profiles.name_jobs().next().is_some() {
                assert!(Instant::now() < deadline);
                receiver.keep_last_summary(|_| unreachable!());
                receiver.offer_usage(Some(9), Summary::Complete, None, |id, _, _| {
                    let mut device = summary(names);
                    device["deviceId"] = id.into();
                    let age = Duration::from_secs(600);
                    Offer::new(id, device, Utc::now(), age, Sessions::Disabled)
                });
                std::thread::sleep(Duration::from_millis(10));
                receiver.poll(&ctx, false, false);
            }
        }
        for again in [false, true] {
            receiver.share_usage(true);
            receiver.share_sessions(true);
            receiver.share_projects(true);
            receiver.offer_usage(Some(1), Summary::Complete, None, |id, sharing, _| {
                assert!(sharing == crate::usage::SessionSharing::Projects);
                let mut device = summary(true);
                device["deviceId"] = id.into();
                Offer::new(
                    id,
                    device,
                    Utc::now(),
                    Duration::from_secs(600),
                    Sessions::Disabled,
                )
            });
            wait(&mut receiver, &ctx, |_| held());

            if again {
                // Not connected any more, and only the saved choice is left.
                receiver.set_client(false, &ctx);
                let shown = drawn(|ui| receiver.shared_titles_ui(ui));
                assert!(shown["Remove project names"]);
                receiver.profiles.end_projects().unwrap();
            } else {
                receiver.share_usage(false);
            }
            assert_eq!(receiver.profiles.name_jobs().count(), 1);
            let shown = drawn(|ui| receiver.pending_names_ui(ui, false));
            assert!(shown["Retry now"] && shown["Stop trying"]);
            receiver.keep_last_summary(|id| {
                let mut device = summary(false);
                device["deviceId"] = id.into();
                Some(device)
            });
            let deadline = Instant::now() + Duration::from_secs(60);
            while held() || receiver.profiles.name_jobs().next().is_some() {
                assert!(Instant::now() < deadline);
                receiver.name_removal.retry();
                receiver.poll(&ctx, false, false);
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(drawn(|ui| receiver.pending_names_ui(ui, false)).is_empty());
            let devices = hub.dashboard_inventory().unwrap().devices.to_string();
            assert!(devices.contains("70"));
            if !again {
                assert!(receiver.connection.is_some());
            }
        }
    }

    #[test]
    fn a_start_with_an_unreadable_choice_sends_a_paired_hub_no_titles() {
        use crate::windows::{Options, TrayApp};
        let hub_root = tempfile::tempdir().unwrap();
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let hub = start(
            settings
                .in_profile(hub_root.path())
                .with_session_titles(true),
        );
        let root = tempfile::tempdir().unwrap();
        let state = crate::usage::Config::fixture(root.path()).state_root();
        std::fs::create_dir_all(&state).unwrap();
        let (mut receiver, ctx) = open(&state);
        connect(
            &mut receiver,
            &format!("http://{}", hub.address),
            SECRET,
            &ctx,
        );
        wait(&mut receiver, &ctx, |r| r.state.status == Status::Connected);
        receiver.share_usage(true);
        receiver.share_sessions(true);
        receiver.share_titles(true);
        wait(&mut receiver, &ctx, |r| r.title_owner(None).is_some());
        drop(receiver);

        let path = state.join("session-display.json");
        let titles_on = r#"{"showTitles":true}"#;
        for (text, lock) in [
            ("{", false),
            (r#"{"showTitles":0}"#, false),
            (titles_on, true),
        ] {
            std::fs::write(&path, text).unwrap();
            let lock = lock.then(|| crate::platform::testing::shut(&path));
            let options = Options {
                config: crate::usage::Config::fixture(root.path()),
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
            let hidden = std::sync::Arc::clone(&options.config.hide_titles);
            let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
            assert!(hidden.load(std::sync::atomic::Ordering::Relaxed), "{text}");
            // The Hub takes titles, so only the choice holds them back.
            wait(&mut app.hub_receiver, &ctx, |r| {
                r.shares_sessions(None) && r.title_sharing.owner(&r.profiles, 1).is_some()
            });
            assert!(app.hub_receiver.title_owner(None).is_none(), "{text}");

            drop(lock);
            std::fs::write(&path, titles_on).unwrap();
            app.session_settings.retry_now();
            app.retry_session_settings(&ctx);
            assert!(app.hub_receiver.title_owner(None).is_some(), "{text}");
            assert!(!hidden.load(std::sync::atomic::Ordering::Relaxed));
        }
    }

    fn offer(receiver: &mut Receiver, version: Option<u64>, complete: bool) -> bool {
        offer_summary(receiver, version, Summary::new(complete, false, true))
    }

    /// Whether a summary was built and handed to the sender.
    fn offer_summary(receiver: &mut Receiver, version: Option<u64>, summary: Summary) -> bool {
        let mut sent = false;
        receiver.offer_usage(version, summary, None, |device, _, _| {
            sent = true;
            Offer::new(
                device,
                json!({"periodWindows": {"today": {"endsAt": Utc::now()}}}),
                Utc::now(),
                Duration::ZERO,
                Sessions::Disabled,
            )
        });
        sent
    }

    #[test]
    fn missing_scans_leave_the_totals_on_the_hub_for_a_moment_and_never_use_up_a_slot() {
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
            receiver.totals_due = None;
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
        let until = receiver.totals_due.unwrap();
        assert!(until <= Instant::now() + super::super::TOTALS_WAIT);
        assert_eq!(receiver.next_offer(Instant::now()), Some(until));
        receiver.totals_due = Some(Instant::now());
        assert!(offer(&mut receiver, Some(9), false));
        assert!(offer(&mut receiver, Some(10), true));

        // A Hub that connects again within the slot waits for the scans, not for the slot.
        receiver.uploaded.as_mut().unwrap().epoch += 1;
        assert!(!offer(&mut receiver, Some(11), false));
        assert!(receiver.totals_due < receiver.upload_due());
        assert_eq!(receiver.next_offer(Instant::now()), receiver.totals_due);
        assert!(offer(&mut receiver, Some(11), true));

        // New prices or sources start the scans again while the app runs.
        receiver.set_upload_minutes(0);
        assert!(!offer(&mut receiver, Some(11), false));
        assert!(offer(&mut receiver, Some(12), true));
        assert!(receiver.totals_due.is_none());

        // With This Month and All Time there is nothing to wait for.
        let partial = Summary::new(false, true, true);
        assert!(offer_summary(&mut receiver, Some(13), partial));
        assert!(offer(&mut receiver, Some(14), true));

        // Turning a sharing choice off is never held back.
        restart(&mut receiver);
        receiver.cancel_upload();
        assert!(offer(&mut receiver, Some(15), false));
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
        assert_eq!(online(&devices, Language::English), "3/4 online");
        assert_eq!(devices[0].system, "Windows 11 · Widget v0.108.0");

        for (index, local, removable) in [(0, false, true), (0, true, false), (1, false, false)] {
            let mut pending = None;
            let labels = drawn(|ui| {
                device_row(ui, &devices[index], local, Key::THIS, true, &mut pending);
            });
            assert_eq!(labels.contains_key("Remove"), removable);
            assert_eq!(labels.contains_key("This device"), local);
        }
        let mut pending = Some(("offline".to_owned(), Instant::now() + CONFIRM_FOR));
        let labels = drawn(|ui| {
            device_row(
                ui,
                &devices[0],
                false,
                Key(None, "offline"),
                true,
                &mut pending,
            );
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
            let at = now - TimeDelta::seconds(seconds);
            assert_eq!(Language::English.age(at, now), text);
        }
    }

    #[test]
    fn the_id_of_another_device_is_refused_and_a_free_one_is_taken() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut receiver = Receiver::open(root.path(), &ctx);
        let first = receiver.computer().to_owned();
        let others = DeviceSummary::read(&json!([{"deviceId":"Studio"}]), Utc::now());
        // Nothing is typed, and the random ID isn't shown as a choice.
        assert!(!receiver.save_device_id(&others, &ctx));
        assert_eq!(receiver.profiles.chosen_id(), "");
        for (typed, taken) in [("Studio", false), ("..", false), (" Desk ", true)] {
            receiver.device_id = Some(typed.into());
            let shown = drawn(|ui| {
                receiver.device_id_ui(ui, None);
            });
            assert!(shown.contains_key("Device ID") && shown.contains_key("Save"));
            assert_eq!(receiver.save_device_id(&others, &ctx), taken);
            assert_eq!(receiver.error.is_none(), taken);
            assert_eq!(receiver.device_id.is_none(), taken);
        }
        assert_eq!(receiver.computer(), "Desk");
        receiver.device_id = Some(String::new());
        assert!(receiver.save_device_id(&others, &ctx));
        assert!(receiver.computer() != "Desk" && receiver.profiles.chosen_id().is_empty());
        assert!(!first.is_empty());
    }
}
