use super::shared_form::Form;
use crate::hub::shared_settings::{Document, Kind};
use crate::hub_client::{Connection, SettingsOutcome, SettingsRequest, State, Status};
use eframe::egui::{CollapsingHeader, ComboBox, Ui};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

use super::super::{BenchmarkEvent, emit_benchmark, model_settings};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(in crate::windows) enum Command {
    Read {
        kind: Kind,
    },
    Save {
        kind: Kind,
        base_revision: u64,
        value: Value,
    },
}

struct Editor {
    document: Document,
    form: Form,
    newer: Option<Document>,
}

impl Editor {
    fn new(kind: Kind, document: Document) -> Self {
        let form = Form::read(kind, &document.value);
        Self {
            document,
            form,
            newer: None,
        }
    }

    fn version(&self) -> u64 {
        self.newer
            .as_ref()
            .map_or(self.document.revision, |doc| doc.revision)
    }

    fn unchanged(&self, kind: Kind) -> bool {
        let value = if self.document.value.is_null() {
            kind.empty()
        } else {
            self.document.value.clone()
        };
        self.form.wire(kind).is_ok_and(|form| form == value)
    }
}

pub(super) struct SharedSettingsView {
    kind: Kind,
    active: bool,
    editors: BTreeMap<Kind, Editor>,
    pending: Option<(Kind, u64, bool)>,
    next: u64,
    last_read_marker: BTreeMap<Kind, Option<u64>>,
    note: Option<&'static str>,
}

impl Default for SharedSettingsView {
    fn default() -> Self {
        Self {
            kind: Kind::ModelAliases,
            active: false,
            editors: BTreeMap::new(),
            pending: None,
            next: 0,
            last_read_marker: BTreeMap::new(),
            note: None,
        }
    }
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::ModelAliases => "Model aliases",
        Kind::CustomPricing => "Custom pricing",
        Kind::LimitAccountPresentation => "Account labels",
    }
}

fn index(kind: Kind) -> usize {
    match kind {
        Kind::ModelAliases => 0,
        Kind::CustomPricing => 1,
        Kind::LimitAccountPresentation => 2,
    }
}

impl SharedSettingsView {
    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        connection: &Connection,
        models: &mut model_settings::Settings,
    ) -> model_settings::Change {
        let mut local_change = model_settings::Change::None;
        CollapsingHeader::new("Shared settings").show(ui, |ui| {
            let before = self.kind;
            ComboBox::from_label("Shared setting")
                .selected_text(name(self.kind))
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        ui.selectable_value(&mut self.kind, kind, name(kind));
                    }
                });
            if before != self.kind {
                self.note = None;
            }
            let kind = self.kind;
            if ui.button("Read from Hub").clicked() {
                self.active = true;
                self.request(connection, kind, None);
            }
            let waiting = self.pending.filter(|(pending, _, _)| *pending == kind);
            if waiting.is_some() {
                ui.label("Waiting for the Hub…");
            }
            if let Some(note) = self.note {
                ui.label(note);
            }
            let Some(editor) = self.editors.get_mut(&kind) else {
                return;
            };
            ui.label(format!("Revision {}", editor.document.revision));
            if let Some(newer) = &editor.newer {
                ui.label(format!(
                    "The Hub has revision {}. Review it before saving.",
                    newer.revision
                ));
                ui.collapsing("Current Hub values", |ui| {
                    let mut view = Form::read(kind, &newer.value);
                    ui.add_enabled_ui(false, |ui| view.ui(ui));
                });
                let mut replace = false;
                let mut rebase = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Load current values").clicked() {
                        replace = true;
                    }
                    if ui
                        .button("Keep draft and review against current revision")
                        .clicked()
                    {
                        rebase = true;
                    }
                });
                if (replace || rebase)
                    && let Some(current) = editor.newer.take()
                {
                    if replace {
                        *editor = Editor::new(kind, current);
                    } else {
                        editor.document = current;
                    }
                }
            }
            ui.add_enabled_ui(!waiting.is_some_and(|(_, _, saving)| saving), |ui| {
                editor.form.ui(ui)
            });
            let save_allowed = self.pending.is_none() && editor.newer.is_none();
            if kind != Kind::LimitAccountPresentation {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            save_allowed,
                            eframe::egui::Button::new("Load Windows entries into draft"),
                        )
                        .clicked()
                    {
                        match models.shared_draft(kind, &editor.document.value) {
                            Ok(value) => editor.form = Form::read(kind, &value),
                            Err(error) => self.note = Some(error),
                        }
                    }
                    let available = !editor.document.value.is_null() && editor.unchanged(kind);
                    if ui
                        .add_enabled(
                            save_allowed && available,
                            eframe::egui::Button::new("Copy saved Hub entries to Windows"),
                        )
                        .clicked()
                    {
                        match models.apply_shared(kind, &editor.document.value) {
                            Ok(change) => {
                                self.note = Some("Shared entries copied to Windows.");
                                local_change = change;
                            }
                            Err(error) => self.note = Some(error),
                        }
                    }
                });
            }
            if ui
                .add_enabled(save_allowed, eframe::egui::Button::new("Save to Hub"))
                .clicked()
            {
                let base = editor.document.revision;
                match editor.form.wire(kind) {
                    Ok(value) => self.request(connection, kind, Some((base, value))),
                    Err(error) => self.note = Some(error),
                }
            }
        });
        local_change
    }

    fn request(&mut self, connection: &Connection, kind: Kind, edit: Option<(u64, Value)>) {
        if self.pending.is_some() {
            return;
        }
        self.next = self.next.wrapping_add(1);
        let saving = edit.is_some();
        if connection.request_setting(SettingsRequest {
            kind,
            tag: self.next,
            edit,
        }) {
            self.pending = Some((kind, self.next, saving));
            self.note = None;
        } else {
            self.note = Some("Could not send the shared setting request.");
        }
    }

    pub(super) fn benchmark(&mut self, connection: &Connection, command: Command) {
        match command {
            Command::Read { kind } => {
                self.kind = kind;
                self.request(connection, kind, None);
            }
            Command::Save {
                kind,
                base_revision,
                value,
            } => {
                self.kind = kind;
                self.request(connection, kind, Some((base_revision, value)));
            }
        }
    }

    pub(super) fn poll(&mut self, connection: &Connection, state: &State, benchmark: bool) {
        let snapshot = state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected);
        let live_revision =
            |kind| snapshot.and_then(|snapshot| snapshot.settings_revisions[index(kind)]);
        while let Some((kind, tag, outcome)) = connection.setting_reply() {
            if !self
                .pending
                .is_some_and(|(pending, request, _)| pending == kind && request == tag)
            {
                continue;
            }
            self.pending = None;
            let (status, value) = match outcome {
                Ok(SettingsOutcome::Read(doc)) => {
                    self.receive_read(kind, doc.clone());
                    ("read", Some(doc))
                }
                Ok(SettingsOutcome::Saved(doc)) => {
                    self.editors.insert(kind, Editor::new(kind, doc.clone()));
                    self.note = Some("Shared setting saved.");
                    ("saved", Some(doc))
                }
                Ok(SettingsOutcome::Conflict(doc)) => {
                    if let Some(editor) = self.editors.get_mut(&kind) {
                        editor.newer = Some(doc.clone());
                    } else {
                        self.editors.insert(kind, Editor::new(kind, doc.clone()));
                    }
                    self.note = Some("Someone saved a newer revision. Your draft is still open.");
                    ("conflict", Some(doc))
                }
                Err(error) => {
                    self.note = Some(error);
                    ("failed", None)
                }
            };
            if benchmark {
                emit_benchmark(BenchmarkEvent::HubSharedSettings {
                    kind,
                    status,
                    document: value,
                });
            }
        }
        let marker = live_revision(self.kind);
        if self.active && snapshot.is_some() && self.pending.is_none() && self.needs_read(marker) {
            self.request(connection, self.kind, None);
        }
    }

    fn needs_read(&mut self, marker: Option<u64>) -> bool {
        self.last_read_marker.insert(self.kind, marker) != Some(marker)
            && self
                .editors
                .get(&self.kind)
                .is_none_or(|editor| marker.is_some_and(|revision| revision != editor.version()))
    }

    fn receive_read(&mut self, kind: Kind, doc: Document) {
        if let Some(editor) = self.editors.get_mut(&kind)
            && !editor.unchanged(kind)
        {
            if editor.document.revision != doc.revision {
                editor.newer = Some(doc);
            }
            return;
        }
        self.editors.insert(kind, Editor::new(kind, doc));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_observed_marker_can_return_to_a_previously_read_revision() {
        let mut view = SharedSettingsView::default();
        let kind = view.kind;
        assert!(view.needs_read(Some(5)));
        assert!(!view.needs_read(Some(5)));
        view.editors.insert(
            kind,
            Editor::new(
                kind,
                Document {
                    revision: 6,
                    ..Document::default()
                },
            ),
        );
        assert!(!view.needs_read(Some(6)));
        assert!(view.needs_read(Some(5)));
        assert!(!view.needs_read(Some(5)));
    }
}
