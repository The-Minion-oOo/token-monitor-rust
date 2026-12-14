use crate::hub::shared_settings::{Document, Kind};
use crate::hub_client::{SettingsOutcome, Status};
use crate::windows::profile_json;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const KIND: Kind = Kind::LimitAccountPresentation;
const MAX_EDITS: usize = 200;
const MAX_LABELS: usize = 200;
const NO_ROOM: &str = "Remove an account entry in Shared settings to make room for pending names.";
const MAX_CONFLICTS: u8 = 3;
const RETRY: Duration = Duration::from_secs(5);
const JOURNAL_ERROR: &str = "Could not keep the pending account labels on this computer.";

#[derive(Clone, Deserialize, Serialize)]
struct Edit {
    key: String,
    label: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
struct Journal(BTreeMap<String, Vec<Edit>>);

pub(super) enum Request {
    Read,
    Write(Vec<usize>),
}

struct Draft {
    key: String,
    original: String,
    text: String,
}

#[derive(Default)]
struct Sync {
    document: Option<Document>,
    marker: Option<Option<u64>>,
    retry_at: Option<Instant>,
    conflicts: u8,
    unsupported: bool,
    denied: bool,
    waiting_for_room: bool,
}

pub(super) struct AccountSync {
    path: PathBuf,
    journal: Option<Journal>,
    destination: Option<String>,
    sync: Sync,
    // A visible editor belongs to one account and one selected destination.
    draft: Option<Draft>,
    note: Option<&'static str>,
}

impl AccountSync {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("hub-account-label-edits.json");
        let journal = profile_json::read::<Journal>(&path).ok().filter(|journal| {
            journal.0.values().map(Vec::len).sum::<usize>() <= MAX_EDITS
                && journal.0.iter().all(|(destination, edits)| {
                    digest_key(destination)
                        && !edits.is_empty()
                        && edits.iter().all(|edit| {
                            normalized_edit(&edit.key, &edit.label)
                                .is_ok_and(|normalized| normalized.label == edit.label)
                        })
                })
        });
        Self {
            path,
            journal,
            destination: None,
            sync: Sync::default(),
            draft: None,
            note: None,
        }
    }

    pub(super) fn select(&mut self, destination: Option<String>) {
        self.destination = destination;
        self.sync = Sync::default();
        self.draft = None;
        self.note = None;
    }

    pub(super) fn reconnecting(&mut self) {
        self.sync.marker = None;
    }

    pub(super) fn install(&mut self, document: Document) {
        self.sync.waiting_for_room = false;
        self.sync.document = Some(document);
    }

    pub(super) fn display(&self, key: &str) -> Option<&str> {
        if self.sync.denied || self.sync.unsupported {
            return None;
        }
        self.pending()
            .iter()
            .rev()
            .find(|edit| edit.key == key)
            .map(|edit| edit.label.as_str())
            .or_else(|| self.sync.document.as_ref()?.value["codex"]["labels"][key].as_str())
            .filter(|value| !value.is_empty())
    }

    pub(super) fn queue(&mut self, key: &str, label: &str) -> Result<(), &'static str> {
        let edit = normalized_edit(key, label)?;
        let destination = self
            .destination
            .as_ref()
            .ok_or("Save this Hub before editing account labels.")?;
        let mut next = self.journal.clone().ok_or(JOURNAL_ERROR)?;
        if next.0.values().map(Vec::len).sum::<usize>() >= MAX_EDITS {
            return Err("Finish syncing the pending account labels before adding another edit.");
        }
        let edits = next.0.entry(destination.clone()).or_default();
        edits.push(edit);
        if let Some(doc) = &self.sync.document
            && !replay(&doc.value, edits)?
                .accepted
                .contains(&(edits.len() - 1))
        {
            return Err(NO_ROOM);
        }
        self.store(next)?;
        self.sync.retry_at = None;
        self.sync.waiting_for_room = false;
        self.note = Some("Account label queued.");
        Ok(())
    }

    pub(super) fn editor(&mut self, ui: &mut eframe::egui::Ui, key: &str, status: Status) {
        if self.destination.is_none()
            || self.sync.denied
            || self.sync.unsupported
            || !matches!(status, Status::Connected | Status::Reconnecting)
        {
            return;
        }
        ui.collapsing("Shared account label", |ui| {
            let draft = self.edit_draft(key);
            ui.add(
                eframe::egui::TextEdit::singleline(&mut draft.text)
                    .char_limit(256)
                    .hint_text("Account label"),
            );
            if ui
                .add_enabled(
                    draft.text != draft.original,
                    eframe::egui::Button::new("Save label"),
                )
                .clicked()
            {
                let label = draft.text.clone();
                match self.queue(key, &label) {
                    Ok(()) => self.draft = None,
                    Err(error) => self.note = Some(error),
                }
            }
            if let Some(note) = self.note {
                ui.small(note);
            }
        });
    }

    fn edit_draft(&mut self, key: &str) -> &mut Draft {
        let current = self.display(key).unwrap_or_default();
        if self.draft.as_ref().is_none_or(|draft| {
            draft.key != key || (draft.text == draft.original && draft.original != current)
        }) {
            self.draft = Some(Draft {
                key: key.to_owned(),
                original: current.to_owned(),
                text: current.to_owned(),
            });
        }
        self.draft.as_mut().expect("account label draft")
    }

    pub(super) fn next(
        &mut self,
        marker: Option<u64>,
        ctx: &eframe::egui::Context,
    ) -> Option<(Request, Option<(u64, Value)>)> {
        if self.sync.denied || (self.sync.unsupported && self.sync.marker == Some(marker)) {
            return None;
        }
        if let Some(when) = self.sync.retry_at
            && let Some(wait) = when.checked_duration_since(Instant::now())
        {
            ctx.request_repaint_after(wait);
            return None;
        }
        self.sync.retry_at = None;
        if self.sync.marker != Some(marker) {
            self.sync.marker = Some(marker);
            self.sync.unsupported = false;
            if self
                .sync
                .document
                .as_ref()
                .is_none_or(|doc| Some(doc.revision) != marker)
                || !self.pending().is_empty()
            {
                return Some((Request::Read, None));
            }
        }
        let pending = self.pending();
        if pending.is_empty() || self.sync.waiting_for_room {
            return None;
        }
        let Some(doc) = self.sync.document.as_ref() else {
            return Some((Request::Read, None));
        };
        match replay(&doc.value, pending) {
            Ok(batch) if batch.accepted.is_empty() => {
                self.note = Some(NO_ROOM);
                self.sync.waiting_for_room = true;
                None
            }
            Ok(batch) if batch.value == doc.value => {
                self.acknowledge(&batch.accepted, ctx);
                None
            }
            Ok(batch) => Some((
                Request::Write(batch.accepted),
                Some((doc.revision, batch.value)),
            )),
            Err(error) => {
                self.note = Some(error);
                self.retry(ctx);
                None
            }
        }
    }

    pub(super) fn reply(
        &mut self,
        request: Request,
        outcome: Result<SettingsOutcome, &'static str>,
        ctx: &eframe::egui::Context,
    ) {
        match outcome {
            Ok(SettingsOutcome::Read(doc)) => self.install(doc),
            Ok(SettingsOutcome::Saved(doc)) => {
                self.install(doc);
                self.sync.conflicts = 0;
                if let Request::Write(accepted) = request {
                    self.acknowledge(&accepted, ctx);
                }
            }
            Ok(SettingsOutcome::Conflict(_)) => {
                self.sync.conflicts += 1;
                self.sync.marker = None;
                self.sync.document = None;
                if self.sync.conflicts >= MAX_CONFLICTS {
                    self.sync.conflicts = 0;
                    self.retry(ctx);
                }
            }
            Ok(SettingsOutcome::Unsupported) => {
                self.sync.unsupported = true;
                self.sync.document = None;
            }
            Ok(SettingsOutcome::Denied) => {
                self.sync.denied = true;
                self.sync.document = None;
            }
            Err(error) => {
                self.note = Some(error);
                self.sync.marker = None;
                self.retry(ctx);
            }
        }
    }

    pub(super) fn retry_request(&mut self, ctx: &eframe::egui::Context) {
        self.sync.marker = None;
        self.retry(ctx);
    }

    fn retry(&mut self, ctx: &eframe::egui::Context) {
        self.sync.retry_at = Some(Instant::now() + RETRY);
        ctx.request_repaint_after(RETRY);
    }

    fn pending(&self) -> &[Edit] {
        self.destination
            .as_ref()
            .and_then(|destination| self.journal.as_ref()?.0.get(destination))
            .map_or(&[], Vec::as_slice)
    }

    fn acknowledge(&mut self, accepted: &[usize], ctx: &eframe::egui::Context) {
        let (Some(destination), Some(mut next)) = (&self.destination, self.journal.clone()) else {
            return;
        };
        let Some(edits) = next.0.get_mut(destination) else {
            return;
        };
        for &index in accepted.iter().rev() {
            edits.remove(index);
        }
        if edits.is_empty() {
            next.0.remove(destination);
        }
        self.note = Some(match self.store(next) {
            Ok(()) => "Account label synced.",
            Err(error) => {
                self.retry(ctx);
                error
            }
        });
    }

    fn store(&mut self, next: Journal) -> Result<(), &'static str> {
        profile_json::write(&self.path, &next).map_err(|_| JOURNAL_ERROR)?;
        self.journal = Some(next);
        Ok(())
    }
}

fn digest_key(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b"abcdef".contains(&byte))
    })
}

fn normalized_edit(key: &str, label: &str) -> Result<Edit, &'static str> {
    if !digest_key(key) {
        return Err("This Codex account could not be matched to the Hub.");
    }
    let normalized = KIND.normalize(&json!({"codex":{"labels":{(key):label},"order":[]}}))?;
    Ok(Edit {
        key: key.to_owned(),
        label: normalized["codex"]["labels"][key]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    })
}

struct Batch {
    value: Value,
    accepted: Vec<usize>,
}

fn replay(base: &Value, edits: &[Edit]) -> Result<Batch, &'static str> {
    let mut value = if base.is_null() {
        KIND.empty()
    } else {
        base.clone()
    };
    if value.get("codex").is_none() {
        value["codex"] = json!({"labels":{},"order":[]});
    }
    let labels = value["codex"]["labels"]
        .as_object_mut()
        .ok_or("Invalid Codex labels on this Hub.")?;
    let mut accepted = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        if labels.contains_key(&edit.key) || labels.len() < MAX_LABELS {
            labels.insert(edit.key.clone(), edit.label.clone().into());
            accepted.push(i);
        }
    }
    Ok(Batch {
        value: KIND.normalize(&value)?,
        accepted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERSONAL: &str =
        "sha256:c1784c44188e47abc16a9cbcbf60d84e8f3367300484839ec7576f551d1e667b";
    const WORK: &str = "sha256:cb31362b1b214e443a6c8c9dc78e7c809a2377913677ce47e9e89d1d85cff9da";

    #[test]
    fn pending_labels_restore_only_for_the_saved_destination() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        accounts.queue(WORK, "Research").unwrap();
        accounts.queue(WORK, "").unwrap();
        assert_eq!(accounts.display(WORK), None);
        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(WORK.to_owned()));
        assert!(reopened.pending().is_empty());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.pending().len(), 2);
        assert_eq!(reopened.display(WORK), None);
        assert!(reopened.queue("unverified-key", "Do not share").is_err());
    }

    #[test]
    fn replay_merges_one_label_and_keeps_a_clear_explicit() {
        let current = json!({
            "codex": {"labels": {(PERSONAL): "Personal", (WORK): "Before"}, "order": [PERSONAL, WORK]},
            "claude": {"labels": {"fixture": "Other provider"}, "order": []}
        });
        let edit = normalized_edit(WORK, "").unwrap();
        let changed = replay(&current, &[edit]).unwrap().value;
        assert_eq!(changed["codex"]["labels"][PERSONAL], "Personal");
        assert_eq!(changed["codex"]["labels"][WORK], "");
        assert_eq!(changed["codex"]["order"], current["codex"]["order"]);
        assert_eq!(changed["claude"], current["claude"]);
    }

    #[test]
    fn editor_refreshes_an_untouched_draft_but_preserves_dirty_text() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        assert_eq!(accounts.edit_draft(PERSONAL).text, "");
        accounts.install(Document {
            revision: 1,
            value: json!({"codex":{"labels":{(PERSONAL):"Remote"},"order":[]}}),
            ..Document::default()
        });
        assert_eq!(accounts.edit_draft(PERSONAL).text, "Remote");
        accounts.edit_draft(PERSONAL).text = "Local draft".into();
        accounts.install(Document {
            revision: 2,
            value: json!({"codex":{"labels":{(PERSONAL):"New remote"},"order":[]}}),
            ..Document::default()
        });
        let draft = accounts.edit_draft(PERSONAL);
        assert_eq!(draft.original, "Remote");
        assert_eq!(draft.text, "Local draft");
    }

    #[test]
    fn a_full_hub_keeps_unmatched_offline_edits_without_blocking_existing_labels() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        accounts.queue(WORK, "Queued offline").unwrap();
        let mut labels = serde_json::Map::new();
        labels.insert(PERSONAL.to_owned(), "Existing".into());
        for index in 1..MAX_LABELS {
            labels.insert(format!("fixture-{index}"), "Unchanged".into());
        }
        let base = json!({"codex":{"labels":labels,"order":[]}});
        accounts.install(Document {
            revision: 1,
            value: base.clone(),
            ..Document::default()
        });
        assert_eq!(accounts.queue(WORK, "Another new label"), Err(NO_ROOM));
        accounts.queue(PERSONAL, "Existing rename").unwrap();

        let batch = replay(&base, accounts.pending()).unwrap();
        assert_eq!(batch.accepted, [1]);
        assert_eq!(batch.value["codex"]["labels"][PERSONAL], "Existing rename");
        assert!(batch.value["codex"]["labels"].get(WORK).is_none());
        accounts.acknowledge(&batch.accepted, &eframe::egui::Context::default());

        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.pending().len(), 1);
        assert_eq!(reopened.pending()[0].key, WORK);
    }

    #[test]
    fn acknowledgement_keeps_edits_added_while_the_upload_was_in_flight() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        accounts.queue(PERSONAL, "First").unwrap();
        accounts.queue(WORK, "Second").unwrap();
        accounts.acknowledge(&[0], &eframe::egui::Context::default());
        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.pending().len(), 1);
        assert_eq!(reopened.display(WORK), Some("Second"));
        assert_eq!(reopened.display(PERSONAL), None);
    }
}
