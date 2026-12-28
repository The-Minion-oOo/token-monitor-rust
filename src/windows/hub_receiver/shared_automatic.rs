use super::super::{model_settings, profile_json};
use crate::desktop_locale::phrase;
use crate::hub::shared_settings::{Document, Kind, alias_key};
use crate::hub_client::SettingsOutcome;
use eframe::egui::{Button, Context, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const KINDS: [Kind; 2] = [Kind::ModelAliases, Kind::CustomPricing];
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Deserialize, Serialize)]
enum First {
    Windows,
    Hub,
}

#[derive(Clone, Deserialize, Serialize)]
struct Previous {
    revision: u64,
    local: Value,
}

#[derive(Clone, Deserialize, Serialize)]
struct Enabled {
    destination: String,
    first: First,
    documents: BTreeMap<Kind, Previous>,
}

pub(super) enum Request {
    Read,
    Write { local: Value },
}

pub(super) enum Step {
    Send(Kind, Request, Option<(u64, Value)>),
    Applied(model_settings::Change),
}

#[derive(Default)]
struct Work {
    remote: Option<Document>,
    marker: Option<Option<u64>>,
    local_revision: Option<u64>,
    retry_at: Option<Instant>,
    stopped: bool,
}

pub(super) struct Automatic {
    path: PathBuf,
    destination: Option<String>,
    enabled: Option<Enabled>,
    work: [Work; 2],
    note: Option<&'static str>,
}

impl Automatic {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("hub-model-settings-sync.json");
        let enabled = profile_json::read(&path).ok().flatten();
        Self {
            path,
            destination: None,
            enabled,
            work: Default::default(),
            note: None,
        }
    }

    pub(super) fn select(&mut self, destination: Option<String>) {
        self.destination = destination;
        self.work = Default::default();
        self.note = None;
    }

    pub(super) fn reconnect(&mut self) {
        for work in &mut self.work {
            work.marker = None;
            work.remote = None;
        }
    }

    fn active(&self) -> bool {
        self.enabled
            .as_ref()
            .is_some_and(|saved| self.destination.as_ref() == Some(&saved.destination))
    }

    fn store(&mut self, value: Option<Enabled>) -> Result<(), &'static str> {
        profile_json::write(&self.path, &value)
            .map_err(|_| "Could not save automatic model settings sync.")?;
        self.enabled = value;
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, idle: bool) {
        let Some(destination) = self.destination.clone() else {
            return;
        };
        if self.active() {
            ui.label(phrase(ui, "Model aliases and prices sync automatically."));
            if ui
                .add_enabled(idle, Button::new(phrase(ui, "Stop automatic sync")))
                .clicked()
            {
                self.note = self.store(None).err();
            }
        } else {
            ui.label(phrase(
                ui,
                "Automatically sync model aliases and custom prices with this Hub.",
            ));
            ui.horizontal_wrapped(|ui| {
                for (label, first) in [
                    ("Start with Windows values", First::Windows),
                    ("Start with Hub values", First::Hub),
                ] {
                    if ui
                        .add_enabled(idle, Button::new(phrase(ui, label)))
                        .clicked()
                    {
                        self.note = self
                            .store(Some(Enabled {
                                destination: destination.clone(),
                                first,
                                documents: BTreeMap::new(),
                            }))
                            .err();
                        self.work = Default::default();
                    }
                }
            });
        }
        if let Some(note) = self.note {
            ui.small(phrase(ui, note));
        }
    }

    pub(super) fn retry(&mut self, kind: Kind, ctx: &Context, note: &'static str) {
        let Some(index) = KINDS.iter().position(|candidate| *candidate == kind) else {
            return;
        };
        let work = &mut self.work[index];
        work.remote = None;
        work.retry_at = Some(Instant::now() + RETRY);
        ctx.request_repaint_after(RETRY);
        self.note = Some(note);
    }

    /// Reuse the receiver's single settings mailbox. Revisions changed by other
    /// devices trigger a read. An ordinary repaint never reads local preference files.
    pub(super) fn next(
        &mut self,
        revisions: [Option<u64>; 3],
        ctx: &Context,
        models: &mut model_settings::Settings,
    ) -> Option<Step> {
        if !self.active() {
            return None;
        }
        for (index, kind) in KINDS.into_iter().enumerate() {
            let work = &mut self.work[index];
            if work.stopped {
                continue;
            }
            if let Some(wait) = work
                .retry_at
                .and_then(|at| at.checked_duration_since(Instant::now()))
            {
                ctx.request_repaint_after(wait);
                continue;
            }
            work.retry_at = None;
            let marker = revisions[index];
            if work.marker != Some(marker) {
                work.marker = Some(marker);
                if work
                    .remote
                    .as_ref()
                    .is_none_or(|doc| marker != Some(doc.revision))
                {
                    work.remote = None;
                }
            }
            let Some(remote) = work.remote.as_ref() else {
                return Some(Step::Send(kind, Request::Read, None));
            };
            let saved = self.enabled.as_ref().expect("active destination");
            let previous = saved.documents.get(&kind);
            if work.local_revision == Some(models.sync_revisions[index])
                && previous.is_some_and(|base| base.revision == remote.revision)
            {
                continue;
            }
            let merged = (|| {
                let value = normalized(kind, &remote.value)?;
                let local = models.shared_draft(kind)?;
                let merged = match previous {
                    Some(previous) => replay(kind, &previous.local, &local, &value),
                    None => {
                        let (kept, other) = match saved.first {
                            First::Windows => (&local, &value),
                            First::Hub => (&value, &local),
                        };
                        let mut other = other.clone();
                        if kind == Kind::ModelAliases {
                            other["modelAliasGrouping"] = kept["modelAliasGrouping"].clone();
                        }
                        replay(kind, &kind.empty(), kept, &other)
                    }
                }?;
                Ok((local, value, merged))
            })();
            match merged {
                Ok((local, value, merged)) if merged != value => {
                    return Some(Step::Send(
                        kind,
                        Request::Write { local },
                        Some((remote.revision, merged)),
                    ));
                }
                Ok((local, _, _)) => {
                    let remote = remote.clone();
                    let change = self.install(kind, remote, &local, models, ctx);
                    if !matches!(change, model_settings::Change::None) {
                        return Some(Step::Applied(change));
                    }
                }
                Err(note) => self.retry(kind, ctx, note),
            }
        }
        None
    }

    pub(super) fn reply(
        &mut self,
        kind: Kind,
        request: Request,
        outcome: Result<SettingsOutcome, &'static str>,
        models: &mut model_settings::Settings,
        ctx: &Context,
    ) -> model_settings::Change {
        if !self.active() {
            return model_settings::Change::None;
        }
        let index = KINDS
            .iter()
            .position(|candidate| *candidate == kind)
            .expect("automatic kind");
        match outcome {
            Ok(SettingsOutcome::Read(remote) | SettingsOutcome::Conflict(remote)) => {
                self.work[index].remote = Some(remote);
                ctx.request_repaint();
            }
            Ok(SettingsOutcome::Saved(remote)) => {
                if let Request::Write { local } = request {
                    return self.install(kind, remote, &local, models, ctx);
                }
            }
            Ok(SettingsOutcome::Unsupported) => {
                self.work[index].stopped = true;
                self.note = Some("This Hub does not offer this shared setting.");
            }
            Ok(SettingsOutcome::Denied) => {
                self.work[index].stopped = true;
                self.note = Some("The Hub did not authorize this shared setting.");
            }
            Err(note) => self.retry(kind, ctx, note),
        }
        model_settings::Change::None
    }

    fn install(
        &mut self,
        kind: Kind,
        remote: Document,
        before: &Value,
        models: &mut model_settings::Settings,
        ctx: &Context,
    ) -> model_settings::Change {
        let mut change = model_settings::Change::None;
        let result = (|| {
            let baseline = normalized(kind, &remote.value)?;
            let current = models.shared_draft(kind)?;
            // Preserve edits made while a PUT was in flight. The next pass publishes them
            // against the acknowledged revision instead of pretending the Hub saved them.
            let merged = replay(kind, before, &current, &baseline)?;
            if merged != current {
                change = models.apply_shared_changes(kind, &merged, &current)?;
            }
            let mut enabled = self.enabled.clone().expect("active destination");
            enabled.documents.insert(
                kind,
                Previous {
                    revision: remote.revision,
                    local: baseline.clone(),
                },
            );
            if self.store(Some(enabled)).is_err() {
                return Err("Could not save automatic model settings sync.");
            }
            let index = KINDS
                .iter()
                .position(|candidate| *candidate == kind)
                .expect("automatic kind");
            self.work[index].remote = Some(remote);
            self.work[index].local_revision =
                (merged == baseline).then_some(models.sync_revisions[index]);
            self.note = None;
            Ok(())
        })();
        if let Err(note) = result {
            self.retry(kind, ctx, note);
        } else {
            ctx.request_repaint();
        }
        change
    }
}

fn normalized(kind: Kind, raw: &Value) -> Result<Value, &'static str> {
    if raw.is_null() {
        Ok(kind.empty())
    } else {
        kind.normalize(raw)
    }
}

fn rows(kind: Kind, value: &Value) -> BTreeMap<String, (String, Value)> {
    match kind {
        Kind::ModelAliases => value["modelAliases"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, alias)| (alias_key(id), (id.clone(), alias.clone())))
            .collect(),
        Kind::CustomPricing => value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = row["modelId"].as_str()?;
                Some((id.to_ascii_lowercase(), (id.to_owned(), row.clone())))
            })
            .collect(),
        Kind::LimitAccountPresentation => unreachable!("account edits use their own journal"),
    }
}

/// Apply only edits made since the recorded local revision. Untouched remote entries,
/// including a remote deletion, survive this client's update.
fn replay(
    kind: Kind,
    previous: &Value,
    local: &Value,
    remote: &Value,
) -> Result<Value, &'static str> {
    let previous_rows = rows(kind, previous);
    let local_rows = rows(kind, local);
    let mut next = rows(kind, remote);
    let keys: BTreeSet<_> = previous_rows.keys().chain(local_rows.keys()).collect();
    for key in keys {
        let old = previous_rows.get(key);
        let new = local_rows.get(key);
        if old == new {
            continue;
        }
        if let Some(new) = new {
            next.insert(key.clone(), new.clone());
        } else {
            next.remove(key);
        }
    }
    let value = match kind {
        Kind::ModelAliases => {
            let aliases: BTreeMap<_, _> = next.into_values().collect();
            let mode = if local["modelAliasGrouping"] == previous["modelAliasGrouping"] {
                &remote["modelAliasGrouping"]
            } else {
                &local["modelAliasGrouping"]
            };
            json!({"modelAliases":aliases,"modelAliasGrouping":mode})
        }
        Kind::CustomPricing => next.into_values().map(|(_, row)| row).collect(),
        Kind::LimitAccountPresentation => unreachable!("account edits use their own journal"),
    };
    kind.normalize(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_changes_keep_remote_deletions_and_explicit_zero() {
        let rates = Kind::CustomPricing;
        let before = json!([{"modelId":"a","inputPerM":1.0},{"modelId":"b","outputPerM":2.0}]);
        let here = json!([{"modelId":"a","inputPerM":0.0},{"modelId":"b","outputPerM":2.0}]);
        let remote = json!([{"modelId":"a","inputPerM":1.0},{"modelId":"c","inputPerM":3.0}]);
        assert_eq!(
            replay(rates, &before, &here, &remote),
            Ok(json!([
                {"modelId":"a","inputPerM":0.0},{"modelId":"c","inputPerM":3.0}
            ]))
        );
    }

    #[test]
    fn after_first_adoption_a_late_reply_preserves_a_new_local_edit() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let kind = Kind::ModelAliases;
        let mut settings = model_settings::Settings::open(dir.path(), dir.path());
        let set =
            |alias: &str| json!({"modelAliases":{"gpt-5.4":alias},"modelAliasGrouping":"off"});
        settings.apply_shared(kind, &set("Local")).unwrap();
        let mut sync = Automatic::open(dir.path());
        sync.store(Some(Enabled {
            destination: "one".into(),
            first: First::Hub,
            documents: BTreeMap::new(),
        }))
        .unwrap();
        sync.select(Some("one".into()));
        let revisions = [Some(1), None, None];
        assert!(matches!(
            sync.next(revisions, &ctx, &mut settings),
            Some(Step::Send(Kind::ModelAliases, Request::Read, None))
        ));
        let document = |revision, value| Document {
            revision,
            value,
            ..Document::default()
        };
        let remote = document(1, set("Hub"));
        sync.reply(
            kind,
            Request::Read,
            Ok(SettingsOutcome::Read(remote)),
            &mut settings,
            &ctx,
        );
        assert!(matches!(
            sync.next(revisions, &ctx, &mut settings),
            Some(Step::Applied(model_settings::Change::Alias))
        ));
        assert_eq!(settings.shared_draft(kind).unwrap(), set("Hub"));

        settings.apply_shared(kind, &set("First edit")).unwrap();
        let Some(Step::Send(_, pending, Some((1, outgoing)))) =
            sync.next(revisions, &ctx, &mut settings)
        else {
            panic!("queue the local edit on the acknowledged revision");
        };
        settings.apply_shared(kind, &set("Second edit")).unwrap();
        let change = sync.reply(
            kind,
            pending,
            Ok(SettingsOutcome::Saved(document(2, outgoing))),
            &mut settings,
            &ctx,
        );
        assert!(matches!(change, model_settings::Change::None));
        assert_eq!(settings.shared_draft(kind).unwrap(), set("Second edit"));
        assert!(matches!(
            sync.next([Some(2), None, None], &ctx, &mut settings),
            Some(Step::Send(_, Request::Write { .. }, Some((2, _))))
        ));
    }

    #[test]
    fn saved_consent_applies_only_to_the_selected_destination() {
        let dir = tempfile::tempdir().unwrap();
        let mut sync = Automatic::open(dir.path());
        sync.store(Some(Enabled {
            destination: "first".into(),
            first: First::Hub,
            documents: BTreeMap::new(),
        }))
        .unwrap();
        sync.select(Some("other".into()));
        assert!(!sync.active());
        let mut reopened = Automatic::open(dir.path());
        reopened.select(Some("first".into()));
        assert!(reopened.active());
        reopened.select(None);
        assert!(!reopened.active());
    }
}
