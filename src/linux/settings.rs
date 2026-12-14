use crate::desktop_ui::ThemeChoice;
use crate::hub_endpoint::Endpoint;
use crate::profile_json;
use eframe::egui::{Button, Context, ScrollArea, TextEdit, Ui};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

use super::credentials::{Operation, State, Worker};

const DEFAULT_ZOOM: u8 = 100;
const MIN_ZOOM: u8 = 70;
const MAX_ZOOM: u8 = 160;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    theme: ThemeChoice,
    zoom: u8,
    hub: Option<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            zoom: DEFAULT_ZOOM,
            hub: None,
        }
    }
}

impl Saved {
    fn apply(&self, ctx: &Context) {
        ctx.set_theme(self.theme.preference());
        ctx.set_zoom_factor(f32::from(self.zoom) / 100.0);
    }

    fn read(path: &Path) -> io::Result<Self> {
        let mut saved: Self = profile_json::read(path)?;
        saved.zoom = saved.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if let Some(address) = &mut saved.hub {
            *address = canonical_address(address).map_err(io::Error::other)?;
        }
        Ok(saved)
    }
}

fn canonical_address(address: &str) -> Result<String, &'static str> {
    if address.len() > 2048 {
        return Err("The Hub address is too long.");
    }
    let address = Endpoint::address(address)?;
    let canonical = address.as_str().trim_end_matches('/');
    if canonical.len() > 2048 {
        return Err("The Hub address is too long.");
    }
    Ok(canonical.to_owned())
}

#[derive(Serialize)]
pub(super) struct Status {
    theme: ThemeChoice,
    zoom: u8,
    hub_configured: bool,
    credential: State,
    pending: bool,
    notice: bool,
    credential_revision: u64,
}

pub(super) struct Settings {
    path: PathBuf,
    saved: Saved,
    address: String,
    secret: Zeroizing<String>,
    worker: Option<Worker>,
    credential: State,
    pending: bool,
    notice: Option<&'static str>,
    credential_revision: u64,
}

impl Settings {
    pub(super) fn open(ctx: &Context, profile: &Path) -> Self {
        let path = profile.join("settings.json");
        let (saved, notice) = match Saved::read(&path) {
            Ok(saved) => (saved, None),
            Err(_) => (Saved::default(), Some("Could not read Linux settings.")),
        };
        saved.apply(ctx);
        Self {
            path,
            address: saved.hub.clone().unwrap_or_default(),
            saved,
            secret: Zeroizing::new(String::new()),
            worker: Worker::start(ctx.clone(), profile).ok(),
            credential: State::Unknown,
            pending: false,
            notice,
            credential_revision: 0,
        }
    }

    fn write(&mut self, update: impl FnOnce(&mut Saved)) -> bool {
        let result = (|| -> io::Result<Saved> {
            let parent = self
                .path
                .parent()
                .expect("Linux settings belong to the profile");
            let _lock = profile_json::lock_directory(parent, ".settings.lock")?;
            let mut next = Saved::read(&self.path)?;
            update(&mut next);
            profile_json::write(&self.path, &next)?;
            Ok(next)
        })();
        match result {
            Ok(saved) => {
                if self.saved.hub != saved.hub {
                    self.address = saved.hub.clone().unwrap_or_default();
                    self.leave();
                    self.credential = State::Unknown;
                }
                self.saved = saved;
                self.notice = None;
                true
            }
            Err(_) => {
                self.notice = Some("Could not save Linux settings.");
                false
            }
        }
    }

    pub(super) fn appearance(
        &mut self,
        ctx: &Context,
        theme: Option<ThemeChoice>,
        zoom: Option<u8>,
    ) {
        if self.write(|saved| {
            if let Some(theme) = theme {
                saved.theme = theme;
            }
            if let Some(zoom) = zoom {
                saved.zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
            }
        }) {
            self.saved.apply(ctx);
        }
    }

    pub(super) fn enter(&mut self) {
        if self.saved.hub.is_some() && self.credential == State::Unknown {
            self.request(Operation::Inspect);
        }
    }

    pub(super) fn leave(&mut self) {
        self.secret.zeroize();
    }

    fn address_is_saved(&self) -> bool {
        self.saved.hub.as_deref() == Some(self.address.as_str())
    }

    fn address_edited(&mut self) {
        self.leave();
        self.credential = State::Unknown;
        self.notice = None;
    }

    pub(super) fn set_address_draft(&mut self, address: String) {
        if !self.pending && self.address != address {
            self.address = address;
            self.address_edited();
        }
    }

    pub(super) fn set_address(&mut self, address: String) {
        if self.pending {
            return;
        }
        let chosen = match canonical_address(&address) {
            Ok(chosen) => chosen,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        if self.write(|saved| saved.hub = Some(chosen.clone())) {
            self.address = chosen;
            self.leave();
            self.credential = State::Unknown;
            self.enter();
        }
    }

    pub(super) fn save_secret(&mut self, secret: Zeroizing<String>) {
        if self.pending {
            return;
        }
        if !self.address_is_saved() {
            self.notice = Some("Save this Hub address first.");
            return;
        }
        if let Some(address) = &self.saved.hub
            && let Err(error) = Endpoint::new(address, &secret)
        {
            self.notice = Some(error);
            return;
        }
        self.request(Operation::Save(secret));
    }

    pub(super) fn request(&mut self, operation: Operation) {
        let Some(address) = self.saved.hub.as_ref().filter(|_| self.address_is_saved()) else {
            self.notice = Some("Save this Hub address first.");
            return;
        };
        if self.pending {
            return;
        }
        self.notice = None;
        self.pending = self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.send(address, operation));
        if !self.pending {
            self.credential = State::KeyringUnavailable;
            self.credential_revision += 1;
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        if let Some(worker) = &self.worker
            && let Ok((address, state)) = worker.results.try_recv()
        {
            self.pending = false;
            self.credential_revision += 1;
            if self.saved.hub.as_deref() == Some(address.as_str()) {
                self.credential = state;
            }
            return true;
        }
        false
    }

    pub(super) fn status(&self) -> Status {
        Status {
            theme: self.saved.theme,
            zoom: self.saved.zoom,
            hub_configured: self.saved.hub.is_some(),
            credential: self.credential,
            pending: self.pending,
            notice: self.notice.is_some(),
            credential_revision: self.credential_revision,
        }
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, integrations: impl FnOnce(&mut Ui)) {
        ScrollArea::vertical().show(ui, |ui| {
            let language = crate::desktop_locale::language(ui);
            ui.heading(language.text(crate::desktop_locale::Text::Appearance));
            let previous = (self.saved.theme, self.saved.zoom);
            let (mut theme, mut zoom) = previous;
            ui.horizontal_wrapped(|ui| {
                for choice in ThemeChoice::CHOICES {
                    ui.selectable_value(
                        &mut theme,
                        choice,
                        choice.translated(language, "Follow system"),
                    );
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Zoom {zoom}%"));
                if ui.button("−").accessible_name("Zoom out").clicked() {
                    zoom = zoom.saturating_sub(10).max(MIN_ZOOM);
                }
                if ui.button("+").accessible_name("Zoom in").clicked() {
                    zoom = (zoom + 10).min(MAX_ZOOM);
                }
                if ui.button("Reset").accessible_name("Reset zoom").clicked() {
                    zoom = DEFAULT_ZOOM;
                }
            });
            if (theme, zoom) != previous {
                self.appearance(
                    ui.ctx(),
                    (theme != previous.0).then_some(theme),
                    (zoom != previous.1).then_some(zoom),
                );
            }
            ui.separator();
            ui.heading("Hub");
            ui.add_enabled_ui(!self.pending, |ui| {
                let address = ui
                    .add(
                        TextEdit::singleline(&mut self.address)
                            .hint_text("Hub address")
                            .char_limit(2049),
                    )
                    .accessible_name("Hub address");
                if address.changed() {
                    self.address_edited();
                }
                if ui.button("Save address").clicked() {
                    self.set_address(self.address.clone());
                }
                if self.address_is_saved() {
                    let mut edit = TextEdit::singleline(&mut *self.secret)
                        .password(true)
                        .hint_text("Hub token")
                        .char_limit(513)
                        .show(ui);
                    let id = edit.response.id;
                    let _ = edit.response.response.accessible_name("Hub token");
                    edit.state.clear_undoer();
                    edit.state.store(ui.ctx(), id);
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(!self.secret.is_empty(), Button::new("Save token"))
                            .clicked()
                        {
                            let secret = std::mem::take(&mut self.secret);
                            self.save_secret(secret);
                        }
                        if ui.button("Test connection").clicked() {
                            self.request(Operation::Test);
                        }
                        if ui.button("Forget token").clicked() {
                            self.leave();
                            self.request(Operation::Forget);
                        }
                    });
                }
            });
            if self.pending {
                ui.spinner();
            } else if self.credential != State::Unknown {
                ui.label(self.credential.label());
            }
            if let Some(notice) = self.notice {
                ui.label(notice);
            }
            integrations(ui);
        });
    }
}
