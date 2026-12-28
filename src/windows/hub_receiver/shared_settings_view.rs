use super::account_sync::{AccountSync, Request as AccountRequest};
use super::shared_automatic::{Automatic, Request as AutoRequest, Step as AutoStep};
use super::shared_form::Form;
use crate::desktop_locale::{fill, phrase};
use crate::hub::shared_settings::{Document, Kind};
use crate::hub_client::{Connection, SettingsOutcome, SettingsRequest, State, Status};
use eframe::egui::{CollapsingHeader, ComboBox, Context, Ui};
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Display;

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

enum RequestOwner {
    Editor { saving: bool },
    Account(AccountRequest),
    Automatic(AutoRequest),
}

pub(super) struct SharedSettingsView {
    kind: Kind,
    active: bool,
    editors: BTreeMap<Kind, Editor>,
    pending: Option<(Kind, u64, RequestOwner)>,
    deferred_editor: Option<(Kind, Option<(u64, Value)>)>,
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
            deferred_editor: None,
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
        automatic: &mut Automatic,
    ) -> model_settings::Change {
        let mut local_change = model_settings::Change::None;
        CollapsingHeader::new(phrase(ui, "Shared settings")).show(ui, |ui| {
            automatic.ui(ui, self.pending.is_none(), models);
            let before = self.kind;
            ComboBox::from_label(phrase(ui, "Shared setting"))
                .selected_text(phrase(ui, name(self.kind)))
                .show_ui(ui, |ui| {
                    for kind in Kind::ALL {
                        ui.selectable_value(&mut self.kind, kind, phrase(ui, name(kind)));
                    }
                });
            if before != self.kind {
                self.note = None;
            }
            let kind = self.kind;
            if ui.button(phrase(ui, "Read from Hub")).clicked() {
                self.active = true;
                self.request(connection, kind, None);
            }
            let waiting = self
                .pending
                .as_ref()
                .filter(|(pending, _, _)| *pending == kind);
            if waiting.is_some() {
                ui.label(phrase(ui, "Waiting for the Hub…"));
            }
            if let Some(note) = self.note {
                ui.label(phrase(ui, note));
            }
            let Some(editor) = self.editors.get_mut(&kind) else {
                return;
            };
            let gaps: [(&str, &dyn Display); 1] = [("revision", &editor.document.revision)];
            ui.label(fill(ui, "Revision {revision}", &gaps));
            if let Some(newer) = &editor.newer {
                let text = "The Hub has revision {revision}. Review it before saving.";
                ui.label(fill(ui, text, &[("revision", &newer.revision)]));
                ui.collapsing(phrase(ui, "Current Hub values"), |ui| {
                    let mut view = Form::read(kind, &newer.value);
                    ui.add_enabled_ui(false, |ui| view.ui(ui));
                });
                let mut replace = false;
                let mut rebase = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.button(phrase(ui, "Load current values")).clicked() {
                        replace = true;
                    }
                    if ui
                        .button(phrase(ui, "Keep draft and review against current revision"))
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
            let saving = matches!(waiting, Some((_, _, RequestOwner::Editor { saving: true })));
            ui.add_enabled_ui(!saving, |ui| editor.form.ui(ui));
            let save_allowed = self.pending.is_none() && editor.newer.is_none();
            if kind != Kind::LimitAccountPresentation {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            save_allowed,
                            eframe::egui::Button::new(phrase(
                                ui,
                                "Load Windows entries into draft",
                            )),
                        )
                        .clicked()
                    {
                        match models.shared_draft(kind) {
                            Ok(value) => editor.form = Form::read(kind, &value),
                            Err(error) => self.note = Some(error),
                        }
                    }
                    let available = !editor.document.value.is_null() && editor.unchanged(kind);
                    if ui
                        .add_enabled(
                            save_allowed && available,
                            eframe::egui::Button::new(phrase(
                                ui,
                                "Copy saved Hub entries to Windows",
                            )),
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
                .add_enabled(
                    save_allowed,
                    eframe::egui::Button::new(phrase(ui, "Save to Hub")),
                )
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
        if let Some((_, _, owner)) = &self.pending {
            if matches!(owner, RequestOwner::Account(_) | RequestOwner::Automatic(_)) {
                self.deferred_editor = Some((kind, edit));
            }
            return;
        }
        let owner = RequestOwner::Editor {
            saving: edit.is_some(),
        };
        self.note = if self.send(connection, kind, edit, owner) {
            None
        } else {
            Some("Could not send the shared setting request.")
        };
    }

    fn send(
        &mut self,
        connection: &Connection,
        kind: Kind,
        edit: Option<(u64, Value)>,
        owner: RequestOwner,
    ) -> bool {
        self.next = self.next.wrapping_add(1);
        if !connection.request_setting(SettingsRequest {
            kind,
            tag: self.next,
            edit,
        }) {
            return false;
        }
        self.pending = Some((kind, self.next, owner));
        true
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

    pub(super) fn poll(
        &mut self,
        connection: &Connection,
        state: &State,
        accounts: &mut AccountSync,
        mut automatic: Option<(&mut Automatic, &mut model_settings::Settings)>,
        ctx: &Context,
        benchmark: bool,
    ) -> model_settings::Change {
        let mut local_change = model_settings::Change::None;
        let snapshot = state
            .snapshot
            .as_ref()
            .filter(|_| state.status == Status::Connected);
        let live_revision =
            |kind| snapshot.and_then(|snapshot| snapshot.settings_revisions[index(kind)]);
        while let Some((kind, tag, outcome)) = connection.setting_reply() {
            let Some((_, _, owner)) = self
                .pending
                .take_if(|(pending, request, _)| *pending == kind && *request == tag)
            else {
                continue;
            };
            match owner {
                RequestOwner::Account(request) => {
                    accounts.reply(request, outcome, ctx);
                    continue;
                }
                RequestOwner::Automatic(request) => {
                    if let Some((sync, models)) = &mut automatic {
                        local_change = sync.reply(kind, request, outcome, models, ctx);
                    }
                    continue;
                }
                RequestOwner::Editor { .. } => {}
            }
            if kind == Kind::LimitAccountPresentation
                && let Ok(
                    SettingsOutcome::Read(doc)
                    | SettingsOutcome::Saved(doc)
                    | SettingsOutcome::Conflict(doc),
                ) = &outcome
            {
                accounts.install(doc.clone());
            }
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
                Ok(SettingsOutcome::Unsupported) => {
                    self.note = Some("This Hub does not offer this shared setting.");
                    ("failed", None)
                }
                Ok(SettingsOutcome::Denied) => {
                    self.note = Some("The Hub did not authorize this shared setting.");
                    ("failed", None)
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
        if self.pending.is_none()
            && let Some((kind, edit)) = self.deferred_editor.take()
        {
            self.request(connection, kind, edit);
        }
        if self.active && snapshot.is_some() && self.pending.is_none() && self.needs_read(marker) {
            self.request(connection, self.kind, None);
        }
        let kind = Kind::LimitAccountPresentation;
        if snapshot.is_some()
            && self.pending.is_none()
            && let Some((request, edit)) = accounts.next(live_revision(kind), ctx)
            && !self.send(connection, kind, edit, RequestOwner::Account(request))
        {
            accounts.retry_request(ctx);
        }
        if let Some(snapshot) = snapshot
            && let Some((sync, models)) = automatic
            && matches!(local_change, model_settings::Change::None)
            && self.pending.is_none()
        {
            match sync.next(snapshot.settings_revisions, ctx, models) {
                Some(AutoStep::Send(kind, request, edit)) => {
                    if !self.send(connection, kind, edit, RequestOwner::Automatic(request)) {
                        sync.retry(kind, ctx, "Could not send the shared setting request.");
                    }
                }
                Some(AutoStep::Applied(change)) => local_change = change,
                None => {}
            }
        }
        local_change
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
