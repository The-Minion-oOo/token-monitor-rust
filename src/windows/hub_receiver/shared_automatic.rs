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
const CONFLICT: &str = "Model settings changed on both devices. Review the Hub values before starting automatic sync again.";
const AMBIGUOUS: &str = "These model settings contain conflicting model IDs.";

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
    #[serde(default)]
    initial: BTreeMap<Kind, Value>,
    #[serde(default)]
    paused: BTreeSet<Kind>,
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
    /// Failures in a row, and the Hub and local revisions of the last one. A change of
    /// either is worth another try at once.
    failures: u32,
    failed_at: Option<(Option<u64>, u64)>,
    stopped: bool,
}

/// The wait doubles after each failure, up to about 40 minutes.
fn retry_wait(failures: u32) -> Duration {
    RETRY * (1 << failures.saturating_sub(1).min(9))
}

pub(super) struct Automatic {
    path: PathBuf,
    destination: Option<String>,
    enabled: Option<Enabled>,
    /// A newer version or damage. The file stays as it is.
    unreadable: bool,
    work: [Work; 2],
    note: Option<&'static str>,
}

impl Automatic {
    pub(super) fn open(root: &Path) -> Self {
        let path = root.join("hub-model-settings-sync.json");
        let read = profile_json::read(&path);
        Self {
            path,
            destination: None,
            unreadable: read.is_err(),
            enabled: read.ok().flatten(),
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
            work.failed_at = None;
        }
    }

    pub(super) fn active(&self) -> bool {
        self.enabled
            .as_ref()
            .is_some_and(|saved| self.destination.as_ref() == Some(&saved.destination))
    }

    fn store(&mut self, value: Option<Enabled>) -> Result<(), &'static str> {
        const FAILED: &str = "Could not save automatic model settings sync.";
        if self.unreadable {
            return Err(FAILED);
        }
        profile_json::write(&self.path, &value).map_err(|_| FAILED)?;
        self.enabled = value;
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, idle: bool, models: &model_settings::Settings) {
        let Some(destination) = self.destination.clone() else {
            return;
        };
        if self.active() {
            ui.label(phrase(
                ui,
                "Model aliases, prices and the account order sync automatically.",
            ));
            if ui
                .add_enabled(idle, Button::new(phrase(ui, "Stop automatic sync")))
                .clicked()
            {
                self.note = self.store(None).err();
            }
        } else {
            ui.label(phrase(
                ui,
                "Automatically sync model aliases, custom prices and the order of limit accounts with this Hub.",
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
                        self.note = self.start(destination.clone(), first, models).err();
                    }
                }
            });
        }
        if self.active()
            && self
                .enabled
                .as_ref()
                .is_some_and(|saved| !saved.paused.is_empty())
        {
            ui.small(phrase(ui, CONFLICT));
        }
        if let Some(note) = self.note.filter(|note| *note != CONFLICT) {
            ui.small(phrase(ui, note));
        }
    }

    fn start(
        &mut self,
        destination: String,
        first: First,
        models: &model_settings::Settings,
    ) -> Result<(), &'static str> {
        let initial = KINDS
            .into_iter()
            .map(|kind| models.shared_draft(kind).map(|value| (kind, value)))
            .collect::<Result<_, _>>()?;
        self.store(Some(Enabled {
            destination,
            first,
            initial,
            paused: BTreeSet::new(),
            documents: BTreeMap::new(),
        }))?;
        self.work = Default::default();
        Ok(())
    }

    fn failed(&mut self, kind: Kind, ctx: &Context, note: &'static str) {
        if matches!(note, CONFLICT | AMBIGUOUS) {
            let index = KINDS
                .iter()
                .position(|candidate| *candidate == kind)
                .expect("automatic kind");
            self.work[index].stopped = true;
            if let Some(mut saved) = self.enabled.clone() {
                saved.paused.insert(kind);
                if let Err(error) = self.store(Some(saved)) {
                    self.note = Some(error);
                    return;
                }
            }
            self.note = Some(note);
        } else {
            self.retry(kind, ctx, note);
        }
    }

    pub(super) fn retry(&mut self, kind: Kind, ctx: &Context, note: &'static str) {
        let Some(index) = KINDS.iter().position(|candidate| *candidate == kind) else {
            return;
        };
        let work = &mut self.work[index];
        work.remote = None;
        work.failures += 1;
        work.failed_at = None;
        let wait = retry_wait(work.failures);
        work.retry_at = Some(Instant::now() + wait);
        ctx.request_repaint_after(wait);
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
            if work.stopped
                || self
                    .enabled
                    .as_ref()
                    .is_some_and(|saved| saved.paused.contains(&kind))
            {
                continue;
            }
            let marker = revisions[index];
            let now = (marker, models.sync_revisions[index]);
            if let Some(wait) = work
                .retry_at
                .and_then(|at| at.checked_duration_since(Instant::now()))
                && *work.failed_at.get_or_insert(now) == now
            {
                ctx.request_repaint_after(wait);
                continue;
            }
            work.retry_at = None;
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
                        let initial = saved.initial.get(&kind).ok_or(CONFLICT)?;
                        let (kept, other) = match saved.first {
                            First::Windows => (initial, &value),
                            First::Hub => (&value, initial),
                        };
                        let selection = seed(kind, kept, other)?;
                        replay(kind, initial, &local, &selection)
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
                Err(note) => self.failed(kind, ctx, note),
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
            Ok(SettingsOutcome::Conflict(_))
                if !self
                    .enabled
                    .as_ref()
                    .is_some_and(|saved| saved.documents.contains_key(&kind)) =>
            {
                self.failed(kind, ctx, CONFLICT);
            }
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
            enabled.initial.remove(&kind);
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
            self.work[index].failures = 0;
            self.work[index].local_revision =
                (merged == baseline).then_some(models.sync_revisions[index]);
            self.note = None;
            Ok(())
        })();
        if let Err(note) = result {
            self.failed(kind, ctx, note);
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

type Rows = BTreeMap<String, (String, Value)>;

fn rows(kind: Kind, value: &Value) -> Result<Rows, &'static str> {
    let mut rows = Rows::new();
    let mut insert = |key, name, value| {
        if rows.insert(key, (name, value)).is_some() {
            Err(AMBIGUOUS)
        } else {
            Ok(())
        }
    };
    match kind {
        Kind::ModelAliases => {
            for (name, value) in value["modelAliases"].as_object().into_iter().flatten() {
                insert(alias_key(name), name.clone(), value.clone())?;
            }
        }
        Kind::CustomPricing => {
            for row in value.as_array().into_iter().flatten() {
                let name = row["modelId"].as_str().ok_or(AMBIGUOUS)?;
                insert(name.to_ascii_lowercase(), name.to_owned(), row.clone())?;
            }
        }
        Kind::LimitAccountPresentation => unreachable!("account edits use their own journal"),
    }
    Ok(rows)
}

fn document(kind: Kind, rows: Rows, mode: &Value) -> Result<Value, &'static str> {
    let value = match kind {
        Kind::ModelAliases => {
            let aliases: BTreeMap<_, _> = rows.into_values().collect();
            json!({"modelAliases":aliases,"modelAliasGrouping":mode})
        }
        Kind::CustomPricing => rows.into_values().map(|(_, row)| row).collect(),
        Kind::LimitAccountPresentation => unreachable!("account edits use their own journal"),
    };
    kind.normalize(&value)
}

fn seed(kind: Kind, chosen: &Value, other: &Value) -> Result<Value, &'static str> {
    let mut next = rows(kind, other)?;
    next.extend(rows(kind, chosen)?);
    document(kind, next, &chosen["modelAliasGrouping"])
}

/// Rebase compatible edits over the new Hub revision. A simultaneous change of
/// the same rate or alias needs a new choice before either value is replaced.
fn replay(
    kind: Kind,
    previous: &Value,
    local: &Value,
    remote: &Value,
) -> Result<Value, &'static str> {
    let previous_rows = rows(kind, previous)?;
    let local_rows = rows(kind, local)?;
    let mut next = rows(kind, remote)?;
    let keys: BTreeSet<_> = previous_rows.keys().chain(local_rows.keys()).collect();
    for key in keys {
        let old = previous_rows.get(key);
        let edit = local_rows.get(key);
        if old == edit {
            continue;
        }
        let found = next.get(key);
        if found == old || found == edit {
            if let Some(edit) = edit {
                next.insert(key.clone(), edit.clone());
            } else {
                next.remove(key);
            }
            continue;
        }
        let amount_fields = crate::hub::shared_settings::RATES;
        if let (
            Kind::CustomPricing,
            Some((old_id, old)),
            Some((edit_id, edit)),
            Some((remote_id, found)),
        ) = (kind, old, edit, found)
            && old_id == edit_id
            && edit_id == remote_id
        {
            let mut row = found.clone();
            for field in amount_fields {
                if old[field] == edit[field] {
                    continue;
                }
                if found[field] != old[field] && found[field] != edit[field] {
                    return Err(CONFLICT);
                }
                row[field] = edit[field].clone();
            }
            next.insert(key.clone(), (edit_id.clone(), row));
        } else {
            return Err(CONFLICT);
        }
    }
    let (before, now, other) = (
        &previous["modelAliasGrouping"],
        &local["modelAliasGrouping"],
        &remote["modelAliasGrouping"],
    );
    let mode = if before == now {
        other
    } else if other == before || other == now {
        now
    } else {
        return Err(CONFLICT);
    };
    document(kind, next, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_windows_cannot_use_is_not_asked_for_again_and_again() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let kind = Kind::ModelAliases;
        let mut settings = model_settings::Settings::open(dir.path(), dir.path());
        let mut sync = Automatic::open(dir.path());
        assert!(!sync.active());
        sync.start("one".into(), First::Hub, &settings).unwrap();
        sync.select(Some("one".into()));
        let reads = |step: &Option<Step>| {
            matches!(
                step,
                Some(Step::Send(Kind::ModelAliases, Request::Read, None))
            )
        };
        let revisions = |hub| [Some(hub), None, None];
        let long = "x".repeat(200);
        let mut refuse = |sync: &mut Automatic, hub: u64| {
            assert!(reads(&sync.next(revisions(hub), &ctx, &mut settings)));
            let remote = Document {
                revision: hub,
                value: json!({"modelAliases":{"gpt-5.4":&long},"modelAliasGrouping":"off"}),
                ..Document::default()
            };
            let read = Ok(SettingsOutcome::Read(remote));
            sync.reply(kind, Request::Read, read, &mut settings, &ctx);
            for _ in 0..3 {
                // The prices have no answer yet and are asked for.
                let step = sync.next(revisions(hub), &ctx, &mut settings);
                assert!(!reads(&step));
            }
        };
        refuse(&mut sync, 1);
        assert_eq!(sync.work[0].failures, 1);
        // Another version on the Hub is tried at once.
        refuse(&mut sync, 2);
        assert_eq!(sync.work[0].failures, 2);
        assert_eq!(retry_wait(1), RETRY);
        assert_eq!(retry_wait(2), 2 * RETRY);
        assert!(retry_wait(40) < Duration::from_secs(3_600));
    }

    #[test]
    fn a_choice_from_a_newer_version_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hub-model-settings-sync.json");
        std::fs::write(&path, r#"{"destination":7}"#).unwrap();
        let settings = model_settings::Settings::open(dir.path(), dir.path());
        let mut sync = Automatic::open(dir.path());
        assert!(sync.start("one".into(), First::Hub, &settings).is_err());
        assert!(!sync.active());
        assert_eq!(std::fs::read(&path).unwrap(), br#"{"destination":7}"#);
    }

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
        sync.start("one".into(), First::Hub, &settings).unwrap();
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
    fn rates_merge_compatible_changes_and_refuse_ambiguous_or_concurrent_values() {
        let rate = |input: f64, output: f64| json!([{"modelId":"gpt-5.4","inputPerM":input,"outputPerM":output}]);
        let kind = Kind::CustomPricing;
        assert_eq!(
            replay(kind, &rate(1.0, 4.0), &rate(0.0, 4.0), &rate(1.0, 9.0)),
            Ok(rate(0.0, 9.0))
        );
        assert_eq!(
            replay(kind, &rate(1.0, 4.0), &rate(0.0, 4.0), &rate(2.0, 4.0)),
            Err(CONFLICT)
        );
        assert_eq!(
            replay(kind, &rate(1.0, 4.0), &rate(0.0, 4.0), &json!([])),
            Err(CONFLICT)
        );
        assert_eq!(
            seed(
                kind,
                &json!([]),
                &json!([
                    {"modelId":"gpt-5.4","inputPerM":0.0}, {"modelId":"GPT-5.4","outputPerM":2.0}
                ])
            ),
            Err(AMBIGUOUS)
        );
    }

    #[test]
    fn saved_consent_applies_only_to_the_selected_destination() {
        let dir = tempfile::tempdir().unwrap();
        let mut sync = Automatic::open(dir.path());
        sync.store(Some(Enabled {
            destination: "first".into(),
            first: First::Hub,
            initial: BTreeMap::new(),
            paused: BTreeSet::new(),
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
