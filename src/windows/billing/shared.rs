//! One list of subscriptions for every device on a Hub, as Javis v0.113.0 shares it.
//!
//! The file on this computer then holds the last list the Hub confirmed. Records that were made
//! here, or came from another Hub, and are not in it are set aside, because adding the same plan on two devices would count
//! it twice. What a Hub does not store, such as a balance written down here, stays in this file.

use super::*;
use crate::hub::subscriptions::{self as wire, Exchange, Refused};
use crate::windows::subscriptions::SetAside;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

const QUESTION: &str = "Share your subscriptions with this Hub? Every device that has its secret can then read and change the list: plans, prices, dates, notes and account names.";
const KEPT: &str = "Your subscriptions stay on this device.";
const SHARE: &str = "Share the list";
const KEEP: &str = "Keep it on this device";
const UNREACHABLE: &str =
    "Could not reach the hub, so nothing was saved. Your records are unchanged.";
const REJECTED: &str =
    "The hub refused the write, so nothing was saved. Check the hub secret in Multi-device Sync.";
const OUTDATED: &str =
    "This subscription update requires a newer Hub. Update the Hub and try saving again.";
const HUB_CHANGED: &str =
    "The hub changed. Check the subscription list on the previous hub before trying again.";
/// How long the same version waits after a failed read. Every further failure doubles it, up to an
/// hour.
const RETRY: Duration = Duration::from_secs(60);
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// The Hub that holds the list, as it is now.
#[derive(Default)]
pub(in crate::windows) struct Link {
    /// Tells one Hub from another. Empty without one.
    pub hub: String,
    /// The version of its list, if it says so.
    pub version: Option<Arc<str>>,
    pub online: bool,
    /// Moves on with every connection.
    pub epoch: u64,
}

impl Link {
    /// The Hub that this app runs.
    pub(in crate::windows) fn hosted(version: Option<Arc<str>>) -> Self {
        Self {
            hub: "desktop".into(),
            version,
            online: true,
            epoch: 0,
        }
    }
}

/// A question about the list in a box of its own. Returns whether the second answer was chosen.
fn decision(
    ui: &mut Ui,
    text: &str,
    answers: [(icons::Icon, &str); 2],
    ready: bool,
) -> Option<bool> {
    let amber = |strength| egui::Color32::from_rgb(255, 176, 46).gamma_multiply(strength);
    ui.add_space(3.0);
    let pressed = egui::Frame::new()
        .fill(amber(0.08))
        .stroke(egui::Stroke::new(1.0, amber(0.32)))
        .corner_radius(6)
        .inner_margin(7)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            note(ui, text);
            ui.add_space(3.0);
            ui.add_enabled_ui(ready, |ui| {
                ui.spacing_mut().interact_size.y = 22.0;
                let font = egui::TextStyle::Small.resolve(ui.style());
                ui.horizontal_wrapped(|ui| {
                    let press = |(icon, label): (_, &str)| {
                        rows::outlined_button(ui, icon, label, font.clone(), None).clicked()
                    };
                    answers.map(press)
                })
                .inner
            })
            .inner
        });
    ui.add_space(8.0);
    pressed.inner.iter().position(|&hit| hit).map(|at| at == 1)
}

/// How a change was taken.
#[derive(Debug, PartialEq)]
pub(super) enum Saved {
    Done,
    /// The Hub has it, and hasn't answered yet.
    Sent,
}

struct Change {
    records: Vec<Record>,
    /// The version the change was made from.
    base: String,
    /// The records that were set aside and join the list.
    adopted: Vec<Record>,
    /// Closes the editor once it is saved.
    editing: bool,
}

enum Purpose {
    Read,
    /// The first list of a Hub that has none.
    Seed,
    Save(Change),
}

struct Job {
    purpose: Purpose,
    answer: Receiver<Result<wire::Document, Refused>>,
}

#[derive(Default)]
pub(super) struct Shared {
    link: Link,
    /// The version of the Hub's list that is shown, once it has answered.
    held: Option<String>,
    /// The records kept here haven't been compared with the Hub's list yet.
    first: bool,
    /// The last version that was asked for.
    asked: Option<(Option<Arc<str>>, Instant)>,
    /// How often that was in vain.
    failures: u32,
    /// The Hub can't share a list, so it isn't asked again until it reconnects.
    outdated: bool,
    change: Option<Change>,
    job: Option<Job>,
}

impl Shared {
    fn selected(&self) -> bool {
        !self.link.hub.is_empty()
    }

    fn version(&self) -> &str {
        self.held.as_deref().unwrap_or_default()
    }
}

/// A record as a Hub stores it. `None` if a Hub can't keep it.
fn shared(record: &Record) -> Option<Value> {
    let value = serde_json::to_value(record).ok()?;
    wire::normalize(&[value]).ok()?.pop()
}

/// The records that are not in the list, or differ from it.
fn missing(records: &[Record], list: &[Value]) -> Vec<Record> {
    let differs = |record: &&Record| {
        let Some(mut value) = shared(record) else {
            return true;
        };
        let known = list.iter().find(|known| known["id"] == value["id"]);
        known.is_none_or(|known| {
            if record.updated_at.is_empty() {
                // The older files didn't say when. The Hub's answer does.
                value["updatedAt"] = known["updatedAt"].clone();
            }
            *known != value
        })
    };
    records.iter().filter(differs).cloned().collect()
}

/// The Hub's records, with what only this computer knows about them.
fn received<'a>(
    list: &wire::Document,
    here: impl Iterator<Item = &'a Record> + Clone,
) -> Option<Vec<Record>> {
    let document = serde_json::json!({
        "version": list.version, "subscriptions": list.subscriptions,
    });
    let mut records = Document::parse(document).ok()?.subscriptions;
    for record in &mut records {
        let Some(known) = here.clone().find(|known| known.id == record.id) else {
            continue;
        };
        record.balances.clone_from(&known.balances);
        for plan in &mut record.periods {
            let same = known.periods.iter().find(|same| {
                same.id == plan.id
                    && same.start_date == plan.start_date
                    && same.terms.next_renewal_override == plan.terms.next_renewal_override
            });
            if let Some(same) = same {
                plan.terms.renewal_move = same.terms.renewal_move;
            }
        }
        record.settle();
    }
    Some(records)
}

impl Billing {
    /// Whether the list on this computer belongs to another Hub than the selected one.
    pub(super) fn foreign(&self) -> bool {
        let hub = &self.document.hub;
        self.shared.selected() && !hub.is_empty() && *hub != self.shared.link.hub
    }

    /// Whether a Hub may get the list and give it. `None` until that was decided.
    fn may_share(&self, hub: &str) -> Option<bool> {
        self.document.shares.get(hub).copied()
    }

    /// The records made here that the selected Hub's list doesn't have.
    pub(super) fn set_aside(&self) -> &[Record] {
        let hub = &self.shared.link.hub;
        let mut aside = self.document.set_aside.iter();
        let aside = aside.find(|aside| self.shared.selected() && aside.hub == *hub);
        aside.map_or(&[], |aside| &aside.records)
    }

    /// Whether a change waits for the Hub.
    pub(super) fn saving(&self) -> bool {
        let job = self.shared.job.as_ref();
        self.shared.change.is_some()
            || job.is_some_and(|job| matches!(job.purpose, Purpose::Save(_)))
    }

    /// Hands a new list to the Hub, if one holds it.
    pub(super) fn send(&mut self, records: &[Record]) -> Option<Result<Saved, &'static str>> {
        if !self.shared.selected() {
            return None;
        }
        Some(self.queue(records.to_vec(), Vec::new()))
    }

    fn queue(&mut self, records: Vec<Record>, adopted: Vec<Record>) -> Result<Saved, &'static str> {
        if let Some(problem) = self.problem {
            return Err(problem);
        }
        if !self.shared.link.online || self.saving() {
            return Err(UNREACHABLE);
        }
        self.message = None;
        self.shared.change = Some(Change {
            records,
            base: self.shared.version().to_owned(),
            adopted,
            editing: false,
        });
        Ok(Saved::Sent)
    }

    /// The change that was just sent is the one in the editor.
    pub(super) fn sent_from_editor(&mut self) {
        if let Some((change, editor)) = self.shared.change.as_mut().zip(self.editor.as_mut()) {
            change.editing = true;
            editor.busy = true;
            editor.error = None;
        }
    }

    /// Follows the selected Hub. `send` hands it a request, or returns false if it can't.
    pub(in crate::windows) fn sync(
        &mut self,
        link: Option<Link>,
        ctx: &Context,
        send: impl Fn(Exchange) -> bool,
    ) {
        let mut link = link.unwrap_or_default();
        let mut unshared = None;
        if !link.hub.is_empty() && self.may_share(&link.hub) != Some(true) {
            // Nothing is sent or read before a yes. The list here goes on as without a Hub.
            unshared = Some(std::mem::take(&mut link).hub);
        }
        if self.unshared != unshared {
            self.unshared = unshared;
            repaint(ctx);
        }
        if link.hub != self.shared.link.hub {
            self.follow(&link.hub);
            repaint(ctx);
        }
        let earlier = &self.shared.link;
        if link.online && (!earlier.online || link.epoch != earlier.epoch) {
            self.shared.asked = None;
            self.shared.failures = 0;
            self.shared.outdated = false;
        }
        self.shared.link = link;
        // What can't be read is never replaced by what a Hub has.
        if !self.shared.selected() || self.problem.is_some() {
            return;
        }
        if let Some((purpose, answer)) = self.answered() {
            self.receive(purpose, answer, &send);
            repaint(ctx);
        }
        if self.shared.job.is_some() {
            return;
        }
        if let Some(change) = self.shared.change.take() {
            self.dispatch(change, &send);
            if self.shared.job.is_none() {
                repaint(ctx);
            }
            return;
        }
        let link = &self.shared.link;
        let behind = self.shared.first
            || (link.version.as_deref()).is_some_and(|version| version != self.shared.version());
        if !link.online || !behind || self.shared.outdated {
            return;
        }
        if let Some((version, at)) = &self.shared.asked
            && *version == link.version
            && let Some(wait) = (RETRY * (1 << self.shared.failures.saturating_sub(1).min(6)))
                .min(LONGEST)
                .checked_sub(at.elapsed())
        {
            return ctx.request_repaint_after(wait);
        }
        self.shared.asked = Some((link.version.clone(), Instant::now()));
        self.request(Purpose::Read, None, &send);
    }

    fn follow(&mut self, hub: &str) {
        let change = match self.shared.job.take().map(|job| job.purpose) {
            Some(Purpose::Save(change)) => Some(change),
            _ => self.shared.change.take(),
        };
        self.shared = Shared {
            first: !hub.is_empty(),
            ..Shared::default()
        };
        self.shared.link.hub = hub.into();
        self.reload();
        if let Some(change) = change {
            self.fail(&change, HUB_CHANGED);
        }
    }

    fn answered(&mut self) -> Option<(Purpose, Result<wire::Document, Refused>)> {
        let answer = match self.shared.job.as_ref()?.answer.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(Refused::Unreachable),
            Ok(answer) => answer,
        };
        Some((self.shared.job.take()?.purpose, answer))
    }

    /// Returns false if the Hub can't take the request.
    fn request(
        &mut self,
        purpose: Purpose,
        edit: Option<(Vec<Value>, String)>,
        send: &impl Fn(Exchange) -> bool,
    ) -> bool {
        let (reply, answer) = channel();
        let sent = send(Exchange {
            edit,
            answer: reply,
        });
        if sent {
            self.shared.job = Some(Job { purpose, answer });
        }
        sent
    }

    fn dispatch(&mut self, change: Change, send: &impl Fn(Exchange) -> bool) {
        if !self.shared.link.online {
            return self.fail(&change, UNREACHABLE);
        }
        // Another device's change arrived after this one was made.
        if change.base != self.shared.version() {
            return self.fail(&change, STALE);
        }
        let list: Option<Vec<_>> = change.records.iter().map(shared).collect();
        let Some(list) = list else {
            return self.fail(&change, UNFIT);
        };
        let base = change.base.clone();
        let failed = Change {
            records: Vec::new(),
            base: String::new(),
            adopted: Vec::new(),
            editing: change.editing,
        };
        if !self.request(Purpose::Save(change), Some((list, base)), send) {
            self.fail(&failed, UNREACHABLE);
        }
    }

    fn receive(
        &mut self,
        purpose: Purpose,
        answer: Result<wire::Document, Refused>,
        send: &impl Fn(Exchange) -> bool,
    ) {
        let change = match purpose {
            Purpose::Save(change) => change,
            purpose => {
                match answer {
                    Ok(list) => self.compare(purpose, list, send),
                    // Another device wrote the first list at the same time.
                    Err(Refused::Stale(Some(list))) => self.install(list, None),
                    Err(Refused::Outdated) => self.shared.outdated = true,
                    // Until the Hub confirms a list, the records here stay as they are.
                    Err(_) => self.shared.failures += 1,
                }
                return;
            }
        };
        let problem = match answer {
            Ok(list) if missing(&change.adopted, &list.subscriptions).is_empty() => {
                self.install(list, Some(&change));
                return self.finished(&change);
            }
            Ok(list) | Err(Refused::Stale(Some(list))) => {
                self.install(list, None);
                STALE
            }
            Err(Refused::Stale(None)) => STALE,
            Err(Refused::Outdated) => OUTDATED,
            Err(Refused::Rejected) => REJECTED,
            Err(Refused::Unreachable | Refused::Unconfirmed) => UNREACHABLE,
        };
        self.fail(&change, problem);
    }

    /// Shows a list that was read. One that was never written gets the records made here.
    fn compare(
        &mut self,
        purpose: Purpose,
        list: wire::Document,
        send: &impl Fn(Exchange) -> bool,
    ) {
        let (mut kept, _) = read(&self.directory);
        // An empty list with a version was cleared on purpose, so nothing is put back in it.
        let seeds = matches!(purpose, Purpose::Read)
            && list.updated_at.is_empty()
            && kept.hub.is_empty()
            && !kept.subscriptions.is_empty();
        if seeds {
            self.drop_names(&mut kept.subscriptions, true);
            let list: Vec<_> = kept.subscriptions.iter().filter_map(shared).collect();
            if !list.is_empty() {
                self.request(Purpose::Seed, Some((list, String::new())), send);
                return;
            }
        }
        self.install(list, None);
    }

    /// Makes the Hub's list the one that is shown and kept.
    fn install(&mut self, list: wire::Document, saved: Option<&Change>) {
        let (mut kept, problem) = read(&self.directory);
        if problem.is_some() {
            self.problem = problem;
            return;
        }
        let hub = self.shared.link.hub.clone();
        let own = kept.hub.is_empty();
        if own {
            // As they were sent.
            self.drop_names(&mut kept.subscriptions, true);
        }
        let aside = kept.set_aside.iter().filter(|aside| aside.hub == hub);
        let here = saved
            .into_iter()
            .flat_map(|change| &change.records)
            .chain(kept.subscriptions.iter().filter(|_| own || kept.hub == hub))
            .chain(aside.flat_map(|aside| &aside.records));
        let Some(records) = received(&list, here) else {
            return;
        };
        self.shared.failures = 0;
        let first = std::mem::take(&mut self.shared.first);
        let known = !first && self.shared.version() == list.updated_at;
        self.shared.held = Some(list.updated_at.clone());
        if known && !own && kept == self.document {
            return;
        }
        self.revision += 1;
        // This is the only copy of a list from another Hub, or of one that this Hub lost.
        let only = !own && (kept.hub != hub || list.updated_at.is_empty());
        if only || own && saved.is_none() {
            set_aside(&mut kept.set_aside, &hub, kept.subscriptions);
        }
        for aside in kept.set_aside.iter_mut().filter(|aside| aside.hub == hub) {
            aside.records = missing(&aside.records, &list.subscriptions);
        }
        kept.set_aside.retain(|aside| !aside.records.is_empty());
        kept.subscriptions = records;
        kept.updated_at = list.updated_at;
        kept.hub = hub;
        if let Err(problem) = write(&self.directory, &kept) {
            // The Hub has the list either way.
            self.message = Some(problem);
        }
        self.document = kept;
    }

    fn finished(&mut self, change: &Change) {
        if change.editing && self.editor.as_ref().is_some_and(|editor| editor.busy) {
            self.close();
        }
    }

    fn fail(&mut self, change: &Change, problem: &'static str) {
        let editor = self.editor.as_mut();
        match editor.filter(|editor| change.editing && editor.busy) {
            // What was typed stays until it is saved.
            Some(editor) => {
                editor.busy = false;
                editor.error = Some(problem.into());
            }
            None => self.message = Some(problem),
        }
    }

    /// Asks what to do with the records that were set aside.
    pub(super) fn ask_about_set_aside(&mut self, ui: &mut Ui) {
        let count = self.set_aside().len();
        if count == 0 {
            return;
        }
        let text = "{count} record(s) on this device are missing from the shared list or differ from it. Adding the same plan on two devices would count it twice, so this is yours to decide.";
        let text = fill(ui, text, &[("count", &count)]);
        let ready = self.shared.link.online && !self.saving();
        let choices = [
            (icons::PLUS, "Add them to the shared list"),
            (icons::REMOVE, "Discard"),
        ];
        if let Some(discard) = decision(ui, &text, choices, ready) {
            let done = if discard {
                self.discard()
            } else {
                self.adopt().map(|_| ())
            };
            self.message = done.err();
            repaint(ui.ctx());
        }
    }

    pub(super) fn adopt(&mut self) -> Result<Saved, &'static str> {
        let mut adopted = self.set_aside().to_vec();
        self.drop_names(&mut adopted, true);
        let mut records = self.records().to_vec();
        for record in &adopted {
            match records.iter_mut().find(|known| known.id == record.id) {
                Some(known) => known.clone_from(record),
                None => records.push(record.clone()),
            }
        }
        self.drop_names(&mut records, false);
        self.queue(records, adopted)
    }

    pub(super) fn discard(&mut self) -> Result<(), &'static str> {
        let hub = self.shared.link.hub.clone();
        self.note_down(|document| document.set_aside.retain(|aside| aside.hub != hub))
    }

    /// Asks once whether this Hub may share the list. A no can be changed later.
    pub(super) fn ask_to_share(&mut self, ui: &mut Ui) {
        let Some(hub) = self.unshared.as_ref().filter(|_| self.problem.is_none()) else {
            return;
        };
        let share = if self.may_share(hub).is_some() {
            note(ui, KEPT);
            ui.button(phrase(ui, SHARE)).clicked().then_some(true)
        } else {
            let choices = [(icons::SYNC, SHARE), (icons::DEVICE, KEEP)];
            decision(ui, phrase(ui, QUESTION), choices, true).map(|keep| !keep)
        };
        if let Some(share) = share {
            self.message = self.decide(share).err();
            repaint(ui.ctx());
        }
    }

    pub(super) fn decide(&mut self, share: bool) -> Result<(), &'static str> {
        let Some(hub) = self.unshared.clone() else {
            return Ok(());
        };
        self.note_down(|document| {
            document.shares.insert(hub.clone(), share);
        })
    }

    /// Follows the list that Macs share, once that is switched on in its own settings.
    #[cfg(any(target_os = "macos", test))]
    pub(in crate::windows) fn agree(&mut self, hub: &str) {
        if self.may_share(hub) != Some(true) {
            let _ = self.note_down(|document| {
                document.shares.insert(hub.to_owned(), true);
            });
        }
    }

    /// Sets records aside that were made here and that the shared list lost since. Returns whether
    /// they are saved.
    #[cfg(any(target_os = "macos", test))]
    pub(in crate::windows) fn keep_lost(&mut self, hub: &str, lost: &[Value]) -> bool {
        let document = serde_json::json!({"version": wire::VERSION, "subscriptions": lost});
        let Ok(lost) = Document::parse(document) else {
            return false;
        };
        self.revision += 1;
        let kept = |document: &mut Document| {
            set_aside(&mut document.set_aside, hub, lost.subscriptions.clone());
        };
        self.note_down(kept).is_ok()
    }

    /// Saves a change beside the records, here and in the file.
    fn note_down(&mut self, change: impl Fn(&mut Document)) -> Result<(), &'static str> {
        let (mut kept, problem) = read(&self.directory);
        if let Some(problem) = problem {
            self.problem = Some(problem);
            return Err(problem);
        }
        change(&mut kept);
        write(&self.directory, &kept)?;
        change(&mut self.document);
        Ok(())
    }
}

/// Keeps records for a Hub beside those that already wait for it. A newer copy replaces its record.
fn set_aside(all: &mut Vec<SetAside>, hub: &str, records: Vec<Record>) {
    if records.is_empty() {
        return;
    }
    let place = all.iter().position(|aside| aside.hub == hub);
    let place = place.unwrap_or_else(|| {
        all.push(SetAside {
            hub: hub.into(),
            records: Vec::new(),
        });
        all.len() - 1
    });
    let kept = &mut all[place].records;
    kept.retain(|record| records.iter().all(|newer| newer.id != record.id));
    kept.extend(records);
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
