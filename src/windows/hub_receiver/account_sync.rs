use crate::desktop_locale::phrase;
use crate::hub::shared_settings::{Document, Kind};
use crate::hub_client::{SettingsOutcome, Status};
use crate::windows::profile_json;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(in crate::windows) enum Provider {
    Antigravity,
    Codex,
    CommandCode,
    Factory,
    Grok,
    Hermes,
    Notion,
    OpenDesign,
    Qoder,
    ThirdParty,
    Volcengine,
    WorkBuddy,
    ZaiTeam,
}

impl Provider {
    fn name(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
            Self::CommandCode => "commandcode",
            Self::Factory => "factory",
            Self::Grok => "grok",
            Self::Hermes => "hermes",
            Self::Notion => "notion",
            Self::OpenDesign => "opendesign",
            Self::Qoder => "qoder",
            Self::ThirdParty => "thirdparty",
            Self::Volcengine => "volcengine",
            Self::WorkBuddy => "workbuddy",
            Self::ZaiTeam => "zaiteam",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::windows) struct Identity {
    pub(in crate::windows) provider: Provider,
    pub(in crate::windows) key: String,
}

impl Identity {
    pub(in crate::windows) fn from_verified_parts(provider: Provider, parts: &[&str]) -> Self {
        let mut hash = Sha256::new();
        for part in std::iter::once(provider.name()).chain(parts.iter().copied()) {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        Self {
            provider,
            key: format!("sha256:{:x}", hash.finalize()),
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct Edit {
    key: String,
    label: String,
}

impl Edit {
    fn account(&self) -> Option<(Provider, &str)> {
        let (provider, key) = match self.key.split_once('/') {
            Some(("antigravity", key)) => (Provider::Antigravity, key),
            Some(("commandcode", key)) => (Provider::CommandCode, key),
            Some(("factory", key)) => (Provider::Factory, key),
            Some(("grok", key)) => (Provider::Grok, key),
            Some(("hermes", key)) => (Provider::Hermes, key),
            Some(("notion", key)) => (Provider::Notion, key),
            Some(("opendesign", key)) => (Provider::OpenDesign, key),
            Some(("qoder", key)) => (Provider::Qoder, key),
            Some(("thirdparty", key)) => (Provider::ThirdParty, key),
            Some(("volcengine", key)) => (Provider::Volcengine, key),
            Some(("workbuddy", key)) => (Provider::WorkBuddy, key),
            Some(("zaiteam", key)) => (Provider::ZaiTeam, key),
            Some(_) => return None,
            None => (Provider::Codex, self.key.as_str()),
        };
        digest_key(key).then_some((provider, key))
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(transparent)]
struct Journal(BTreeMap<String, Vec<Edit>>);

pub(super) enum Request {
    Read,
    Write(Vec<usize>),
}

struct Draft {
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
    selection: u64,
    sync: Sync,
    drafts: BTreeMap<(Provider, String), Draft>,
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
                            edit.account().is_some_and(|(provider, key)| {
                                normalized_edit(provider, key, &edit.label)
                                    .is_ok_and(|normalized| normalized.label == edit.label)
                            })
                        })
                })
        });
        Self {
            path,
            journal,
            destination: None,
            selection: 0,
            sync: Sync::default(),
            drafts: BTreeMap::new(),
            note: None,
        }
    }

    pub(super) fn select(&mut self, destination: Option<String>) {
        self.destination = destination;
        self.selection = self.selection.wrapping_add(1);
        self.sync = Sync::default();
        self.drafts.clear();
        self.note = None;
    }

    pub(super) fn reconnecting(&mut self) {
        self.sync.marker = None;
    }

    pub(super) fn install(&mut self, document: Document) {
        self.sync.waiting_for_room = false;
        self.sync.document = Some(document);
    }

    pub(super) fn display(&self, provider: Provider, key: &str) -> Option<&str> {
        if self.sync.denied || self.sync.unsupported {
            return None;
        }
        self.pending()
            .iter()
            .rev()
            .find(|edit| edit.account() == Some((provider, key)))
            .map(|edit| edit.label.as_str())
            .or_else(|| self.sync.document.as_ref()?.value[provider.name()]["labels"][key].as_str())
            .filter(|value| !value.is_empty())
    }

    pub(super) fn rank(&self, provider: Provider, key: &str) -> Option<usize> {
        if self.sync.denied || self.sync.unsupported {
            return None;
        }
        self.sync.document.as_ref()?.value[provider.name()]["order"]
            .as_array()?
            .iter()
            .position(|item| item.as_str() == Some(key))
    }

    pub(super) fn queue(
        &mut self,
        provider: Provider,
        key: &str,
        label: &str,
    ) -> Result<(), &'static str> {
        let edit = normalized_edit(provider, key, label)?;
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

    pub(super) fn editor(
        &mut self,
        ui: &mut eframe::egui::Ui,
        provider: Provider,
        key: &str,
        status: Status,
    ) {
        if self.destination.is_none()
            || self.sync.denied
            || self.sync.unsupported
            || !matches!(status, Status::Connected | Status::Reconnecting)
        {
            return;
        }
        let editor_id = self.editor_id(provider, key);
        eframe::egui::CollapsingHeader::new(phrase(ui, "Shared account label"))
            .id_salt(editor_id)
            .show(ui, |ui| {
                let draft = self.edit_draft(provider, key);
                ui.add(
                    eframe::egui::TextEdit::singleline(&mut draft.text)
                        .id(editor_id.with("label"))
                        .char_limit(256)
                        .hint_text(phrase(ui, "Account label")),
                );
                if ui
                    .add_enabled(
                        draft.text != draft.original,
                        eframe::egui::Button::new(phrase(ui, "Save label")),
                    )
                    .clicked()
                {
                    let label = draft.text.clone();
                    match self.queue(provider, key, &label) {
                        Ok(()) => {
                            self.drafts.remove(&(provider, key.to_owned()));
                        }
                        Err(error) => self.note = Some(error),
                    }
                }
                if let Some(note) = self.note {
                    ui.small(phrase(ui, note));
                }
            });
    }

    fn editor_id(&self, provider: Provider, key: &str) -> eframe::egui::Id {
        eframe::egui::Id::unique((
            "shared-account-label",
            self.selection,
            self.destination.as_deref(),
            provider.name(),
            key,
        ))
    }

    fn edit_draft(&mut self, provider: Provider, key: &str) -> &mut Draft {
        let current = self.display(provider, key).unwrap_or_default().to_owned();
        let id = (provider, key.to_owned());
        if self.drafts.len() == MAX_EDITS && !self.drafts.contains_key(&id) {
            self.drafts.pop_first();
        }
        let draft = self.drafts.entry(id).or_insert_with(|| Draft {
            original: current.clone(),
            text: current.clone(),
        });
        if draft.text == draft.original && draft.original != current {
            draft.original = current.clone();
            draft.text = current;
        }
        draft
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

fn normalized_edit(provider: Provider, key: &str, label: &str) -> Result<Edit, &'static str> {
    if !digest_key(key) {
        return Err("This account could not be matched to the Hub.");
    }
    let namespace = provider.name();
    let normalized = KIND.normalize(&json!({(namespace):{"labels":{(key):label},"order":[]}}))?;
    Ok(Edit {
        // An older build rejects a provider-scoped entry before it can replay it as Codex.
        key: if provider == Provider::Codex {
            key.to_owned()
        } else {
            format!("{namespace}/{key}")
        },
        label: normalized[namespace]["labels"][key]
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
    let groups = value
        .as_object_mut()
        .ok_or("Invalid account settings on this Hub.")?;
    let mut accepted = Vec::new();
    for (i, edit) in edits.iter().enumerate() {
        let (provider, key) = edit.account().ok_or("Invalid pending account label.")?;
        let group = groups
            .entry(provider.name())
            .or_insert_with(|| json!({"labels":{},"order":[]}));
        let labels = group["labels"]
            .as_object_mut()
            .ok_or("Invalid account labels on this Hub.")?;
        if labels.contains_key(key) || labels.len() < MAX_LABELS {
            labels.insert(key.to_owned(), edit.label.clone().into());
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
        accounts.queue(Provider::Codex, WORK, "Research").unwrap();
        accounts.queue(Provider::Codex, WORK, "").unwrap();
        assert_eq!(accounts.display(Provider::Codex, WORK), None);
        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(WORK.to_owned()));
        assert!(reopened.pending().is_empty());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.pending().len(), 2);
        assert_eq!(reopened.display(Provider::Codex, WORK), None);
        assert!(
            reopened
                .queue(Provider::Codex, "unverified-key", "Do not share")
                .is_err()
        );
    }

    #[test]
    fn replay_merges_one_label_and_keeps_a_clear_explicit() {
        let current = json!({
            "codex": {"labels": {(PERSONAL): "Personal", (WORK): "Before"}, "order": [PERSONAL, WORK]},
            "claude": {"labels": {"fixture": "Other provider"}, "order": []}
        });
        let edit = normalized_edit(Provider::Codex, WORK, "").unwrap();
        let changed = replay(&current, &[edit]).unwrap().value;
        assert_eq!(changed["codex"]["labels"][PERSONAL], "Personal");
        assert_eq!(changed["codex"]["labels"][WORK], "");
        assert_eq!(changed["codex"]["order"], current["codex"]["order"]);
        assert_eq!(changed["claude"], current["claude"]);
    }

    #[test]
    fn new_provider_edits_keep_existing_journals_and_provider_order_separate() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("hub-account-label-edits.json");
        profile_json::write(
            &path,
            &json!({(PERSONAL): [{"key": WORK, "label": "Legacy"}]}),
        )
        .unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        accounts
            .queue(Provider::Volcengine, WORK, "New plan name")
            .unwrap();
        accounts.edit_draft(Provider::Codex, WORK).text = "Codex draft".into();
        accounts.edit_draft(Provider::Volcengine, WORK).text = "Ark draft".into();
        assert_eq!(
            accounts.edit_draft(Provider::Codex, WORK).text,
            "Codex draft"
        );
        assert_eq!(
            accounts.edit_draft(Provider::Volcengine, WORK).text,
            "Ark draft"
        );
        assert!(!digest_key(&accounts.pending()[1].key));

        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.display(Provider::Codex, WORK), Some("Legacy"));
        assert_eq!(
            reopened.display(Provider::Volcengine, WORK),
            Some("New plan name")
        );
        let current = json!({"volcengine":{"labels":{},"order":[WORK, PERSONAL]}});
        let batch = replay(&current, reopened.pending()).unwrap();
        assert_eq!(batch.accepted, [0, 1]);
        assert_eq!(
            batch.value["volcengine"]["order"],
            current["volcengine"]["order"]
        );
        assert_eq!(batch.value["volcengine"]["labels"][WORK], "New plan name");
        assert_eq!(batch.value["codex"]["labels"][WORK], "Legacy");
        reopened.install(Document {
            value: batch.value,
            ..Document::default()
        });
        assert_eq!(reopened.rank(Provider::Volcengine, WORK), Some(0));
        assert_eq!(reopened.rank(Provider::Volcengine, PERSONAL), Some(1));
        assert_eq!(reopened.rank(Provider::Codex, WORK), None);
    }

    #[test]
    fn editor_refreshes_an_untouched_draft_but_preserves_dirty_text() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        assert_eq!(accounts.edit_draft(Provider::Codex, PERSONAL).text, "");
        accounts.install(Document {
            revision: 1,
            value: json!({"codex":{"labels":{(PERSONAL):"Remote"},"order":[]}}),
            ..Document::default()
        });
        assert_eq!(
            accounts.edit_draft(Provider::Codex, PERSONAL).text,
            "Remote"
        );
        accounts.edit_draft(Provider::Codex, PERSONAL).text = "Local draft".into();
        accounts.install(Document {
            revision: 2,
            value: json!({"codex":{"labels":{(PERSONAL):"New remote"},"order":[]}}),
            ..Document::default()
        });
        let draft = accounts.edit_draft(Provider::Codex, PERSONAL);
        assert_eq!(draft.original, "Remote");
        assert_eq!(draft.text, "Local draft");
    }

    #[test]
    fn widget_text_state_never_crosses_provider_or_hub_selection() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        let first = accounts.editor_id(Provider::Codex, WORK);
        assert_ne!(first, accounts.editor_id(Provider::Volcengine, WORK));
        accounts.install(Document::default());
        assert_eq!(first, accounts.editor_id(Provider::Codex, WORK));
        accounts.select(Some(WORK.to_owned()));
        assert_ne!(first, accounts.editor_id(Provider::Codex, WORK));
        accounts.select(Some(PERSONAL.to_owned()));
        assert_ne!(first, accounts.editor_id(Provider::Codex, WORK));
    }

    #[test]
    fn a_full_hub_keeps_unmatched_offline_edits_without_blocking_existing_labels() {
        let root = tempfile::tempdir().unwrap();
        let mut accounts = AccountSync::open(root.path());
        accounts.select(Some(PERSONAL.to_owned()));
        accounts
            .queue(Provider::Codex, WORK, "Queued offline")
            .unwrap();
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
        assert_eq!(
            accounts.queue(Provider::Codex, WORK, "Another new label"),
            Err(NO_ROOM)
        );
        accounts
            .queue(Provider::Codex, PERSONAL, "Existing rename")
            .unwrap();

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
        accounts.queue(Provider::Codex, PERSONAL, "First").unwrap();
        accounts.queue(Provider::Codex, WORK, "Second").unwrap();
        accounts.acknowledge(&[0], &eframe::egui::Context::default());
        let mut reopened = AccountSync::open(root.path());
        reopened.select(Some(PERSONAL.to_owned()));
        assert_eq!(reopened.pending().len(), 1);
        assert_eq!(reopened.display(Provider::Codex, WORK), Some("Second"));
        assert_eq!(reopened.display(Provider::Codex, PERSONAL), None);
    }
}
