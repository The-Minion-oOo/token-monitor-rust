//! One list of subscriptions for the Macs that share an iCloud Drive folder, in the documents of
//! Javis v0.113.0.
//!
//! Each Mac writes only its own file and the newest document counts. Nothing decides between two
//! Macs that write at the same moment, so a record from here that no other Mac has seen yet is
//! remembered. If the list then loses it, it is set aside until I decide, as with a Hub.

use crate::hub::subscriptions::{VERSION, normalize, stamp};
use crate::profile_json;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// The name that stands for the shared folder where a list otherwise names its Hub.
const ICLOUD: &str = "icloud";
const KIND: &str = "subscriptions";
/// Version 1 has no plan history. It is read, but any version 2 document counts before it.
const VERSIONS: std::ops::RangeInclusive<u64> = 1..=2;
const MAX_DOCUMENTS: usize = 256;
pub(crate) const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The largest number JavaScript also reads exactly.
const MAX_COUNTER: u64 = (1 << 53) - 1;
/// Nobody changes a list this often, so a higher counter is damaged.
const MAX_CHANGES: u64 = 1 << 40;

pub(crate) const CHANGED: &str =
    "The shared subscriptions changed on another Mac. Check the list and try again.";
pub(crate) const UNAVAILABLE: &str =
    "The shared subscriptions can't be fully read yet, so nothing was changed.";
const UNFIT: &str = "A record can't be shared as it was entered.";
const DAMAGED: &str = "The subscriptions saved on this Mac can't be read, so they are not shared.";

/// The folder of the documents. iCloud Drive can show a file it hasn't downloaded yet.
pub(crate) trait Folder {
    fn names(&self) -> io::Result<Vec<String>>;
    fn read(&self, name: &str) -> io::Result<Vec<u8>>;
    /// Replaces the whole file or leaves it as it was.
    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()>;
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Revision {
    counter: u64,
    writer_id: String,
}

impl Revision {
    fn order(&self) -> (u64, &str) {
        (counted(self.counter), &self.writer_id)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    schema_version: u64,
    kind: String,
    writer_id: String,
    revision: Revision,
    updated_at: String,
    subscriptions: Vec<Value>,
}

impl Document {
    /// The document in a file, or `None` if any part of it can't be read.
    fn parse(bytes: &[u8], name: &str) -> Option<Self> {
        let mut document: Self = serde_json::from_slice(bytes).ok()?;
        let Revision { counter, writer_id } = &document.revision;
        let ids = document.subscriptions.iter().map(|entry| {
            let id = entry["id"].as_str().map(str::trim).unwrap_or_default();
            (!id.is_empty()).then_some(id)
        });
        let ids: Vec<_> = ids.collect::<Option<_>>()?;
        let valid = VERSIONS.contains(&document.schema_version)
            && document.kind == KIND
            && !document.writer_id.is_empty()
            && *writer_id == document.writer_id
            && file_name(writer_id) == name
            && (1..=MAX_COUNTER).contains(counter)
            && !document.updated_at.trim().is_empty();
        // One record that can't be kept refuses the document, so that a later write can't lose it.
        let list = normalize(&document.subscriptions).ok()?;
        if !valid || list.len() != ids.len() {
            return None;
        }
        document.subscriptions = list;
        Some(document)
    }

    fn rank(&self) -> (u64, u64, &str) {
        let (counter, writer) = self.revision.order();
        (self.schema_version, counter, writer)
    }

    fn token(&self) -> String {
        let Revision { counter, writer_id } = &self.revision;
        format!("{counter}:{writer_id}")
    }
}

/// A damaged counter says nothing about the order. Its document counts after all others, and the
/// next change goes on from theirs.
fn counted(counter: u64) -> u64 {
    if counter > MAX_CHANGES { 0 } else { counter }
}

fn file_name(writer: &str) -> String {
    format!("writer-{:x}.json", Sha256::digest(writer))
}

/// Whether a file belongs to a writer, and whether it is only online so far.
fn writer_file(name: &str) -> Option<bool> {
    let online = name
        .strip_prefix('.')
        .and_then(|name| name.strip_suffix(".icloud"));
    let hash = online
        .unwrap_or(name)
        .strip_prefix("writer-")?
        .strip_suffix(".json")?;
    let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    (hash.len() == 64 && hash.bytes().all(hex)).then_some(online.is_some())
}

/// What this Mac has written. A write that was interrupted is finished from here.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
struct Ledger {
    counter: u64,
    published: u64,
    pending: Option<Document>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct SetAside {
    hub: String,
    records: Vec<Value>,
}

/// The same file as in the Windows app.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    version: u64,
    #[serde(default)]
    updated_at: String,
    subscriptions: Vec<Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    hub: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    set_aside: Vec<SetAside>,
    /// Records from this Mac that no document of another Mac has had yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unseen: Vec<Value>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            version: VERSION,
            updated_at: String::new(),
            subscriptions: Vec::new(),
            hub: String::new(),
            set_aside: Vec::new(),
            unseen: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl Kept {
    fn aside(&self) -> &[Value] {
        let aside = self.set_aside.iter().find(|aside| aside.hub == ICLOUD);
        aside.map_or(&[], |aside| &aside.records)
    }

    /// Which document this list came from.
    fn revision(&self) -> Option<Revision> {
        let (counter, writer_id) = self.updated_at.split_once(':')?;
        Some(Revision {
            counter: counter.parse().ok()?,
            writer_id: writer_id.into(),
        })
    }

    /// Keeps records beside those that already wait. A newer copy replaces its record.
    fn set_aside(&mut self, records: Vec<Value>) {
        if records.is_empty() {
            return;
        }
        let mut waiting = self.aside().to_vec();
        waiting.retain(|record| find(&records, &record["id"]).is_none());
        waiting.extend(records);
        self.forget_aside();
        self.set_aside.push(SetAside {
            hub: ICLOUD.into(),
            records: waiting,
        });
    }

    fn forget_aside(&mut self) {
        self.set_aside.retain(|aside| aside.hub != ICLOUD);
    }
}

fn find<'a>(list: &'a [Value], id: &Value) -> Option<&'a Value> {
    list.iter().find(|record| record["id"] == *id)
}

/// The records that are not in the list, or differ from it.
fn missing(records: &[Value], list: &[Value]) -> Vec<Value> {
    let differs = |record: &&Value| {
        let one = std::slice::from_ref(*record);
        let Some(mut shared) = normalize(one).ok().and_then(|mut one| one.pop()) else {
            return true;
        };
        find(list, &shared["id"]).is_none_or(|known| {
            if record["updatedAt"].as_str().is_none_or(str::is_empty) {
                shared["updatedAt"] = known["updatedAt"].clone();
            }
            *known != shared
        })
    };
    records.iter().filter(differs).cloned().collect()
}

fn updated(record: &Value) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(record["updatedAt"].as_str()?).ok()
}

/// Whether another Mac knew this version of a record, or a later one.
fn seen(record: &Value, list: &[Value]) -> bool {
    find(list, &record["id"])
        .is_some_and(|known| known == record || updated(known) > updated(record))
}

/// What the settings show.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Summary {
    pub(crate) names: Vec<String>,
    /// How many records wait for a decision.
    pub(crate) aside: usize,
    pub(crate) notice: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Choice {
    /// Adds the records that were set aside to the shared list.
    Add,
    Discard,
}

pub(crate) struct Subscriptions {
    writer: String,
    kept_path: PathBuf,
    ledger_path: PathBuf,
    /// The newest document of each file, while iCloud Drive shows an older one or none.
    documents: BTreeMap<String, Document>,
}

struct Found {
    /// The document that counts, or `None` if nobody has written one.
    newest: Option<Document>,
    ledger: Ledger,
    /// Whether every file could be read. Otherwise a newer document may exist, so nothing may be
    /// written.
    complete: bool,
}

impl Subscriptions {
    pub(crate) fn new(profile: &Path, writer: &str) -> Self {
        Self {
            writer: writer.into(),
            kept_path: profile.join("billing.json"),
            ledger_path: profile.join("icloud-subscriptions.json"),
            documents: BTreeMap::new(),
        }
    }

    fn kept(&self) -> Result<Kept, &'static str> {
        let kept: Kept = profile_json::read(&self.kept_path).map_err(|_| DAMAGED)?;
        let aside = kept.set_aside.iter().flat_map(|aside| &aside.records);
        let mut records = kept.subscriptions.iter().chain(aside);
        if kept.version > VERSION || !records.all(|record| record["id"].is_string()) {
            return Err(DAMAGED);
        }
        Ok(kept)
    }

    fn save(&self, kept: &Kept) -> Result<(), &'static str> {
        profile_json::write(&self.kept_path, kept)
            .map_err(|_| "Could not save the subscriptions on this Mac.")
    }

    fn save_ledger(&self, ledger: &Ledger) -> Result<(), &'static str> {
        profile_json::write(&self.ledger_path, ledger).map_err(|_| UNAVAILABLE)
    }

    /// Reads every document. `Err` means that none can be trusted to be the newest.
    fn discover(&mut self, folder: &impl Folder) -> Result<Found, &'static str> {
        let mut ledger: Ledger = profile_json::read(&self.ledger_path).map_err(|_| UNAVAILABLE)?;
        let names = folder.names().map_err(|_| UNAVAILABLE)?;
        let files: Vec<_> = names
            .iter()
            .filter_map(|name| Some((name, writer_file(name)?)))
            .collect();
        if files.len() > MAX_DOCUMENTS {
            return Err(UNAVAILABLE);
        }
        let mut complete = true;
        for (name, online) in files {
            let document = (!online)
                .then(|| folder.read(name).ok())
                .flatten()
                .and_then(|bytes| Document::parse(&bytes, name));
            let Some(document) = document else {
                complete = false;
                continue;
            };
            let known = self.documents.get(name);
            if known.is_none_or(|known| document.rank() > known.rank()) {
                self.documents.insert(name.clone(), document);
            }
        }
        if !complete {
            let documents = self.documents.values();
            return Ok(Found {
                newest: documents.max_by_key(|document| document.rank()).cloned(),
                ledger,
                complete,
            });
        }
        let own = file_name(&self.writer);
        if let Some(pending) = ledger.pending.clone() {
            // The write was interrupted. It either landed or is written again as it was.
            let landed = self.documents.get(&own);
            if landed.is_none_or(|landed| landed.rank() < pending.rank()) {
                put(folder, &own, &pending)?;
                self.documents.insert(own.clone(), pending.clone());
            }
            ledger.published = counted(ledger.published).max(pending.revision.counter);
            ledger.pending = None;
            self.save_ledger(&ledger)?;
        }
        let newest = self
            .documents
            .values()
            .max_by_key(|document| document.rank());
        // This Mac wrote a list that iCloud Drive doesn't show now. An older one isn't the newest.
        let mine = self.documents.get(&own);
        let mine = mine.map_or(0, |mine| counted(mine.revision.counter));
        let published = counted(ledger.published);
        if mine < published {
            let lost = (*VERSIONS.end(), published, self.writer.as_str());
            if newest.is_none_or(|newest| newest.rank() < lost) {
                return Err(UNAVAILABLE);
            }
        }
        Ok(Found {
            newest: newest.cloned(),
            ledger,
            complete,
        })
    }

    /// Writes a list after everything that is known. The caller has just read all documents.
    fn publish(
        &mut self,
        folder: &impl Folder,
        mut ledger: Ledger,
        list: Vec<Value>,
    ) -> Result<Document, &'static str> {
        let known = self.documents.values().map(|known| known.revision.counter);
        let known = known.chain([ledger.counter, ledger.published]);
        let counter = known.map(counted).max().unwrap_or_default() + 1;
        if counter > MAX_CHANGES {
            return Err(UNAVAILABLE);
        }
        let document = Document {
            schema_version: *VERSIONS.end(),
            kind: KIND.into(),
            writer_id: self.writer.clone(),
            revision: Revision {
                counter,
                writer_id: self.writer.clone(),
            },
            updated_at: stamp(""),
            subscriptions: list,
        };
        ledger.counter = counter;
        ledger.pending = Some(document.clone());
        self.save_ledger(&ledger)?;
        let own = file_name(&self.writer);
        let written = put(folder, &own, &document);
        ledger.pending = None;
        if written.is_ok() {
            ledger.published = counter;
            self.documents.insert(own, document.clone());
        }
        // Without this, the next look finds the same document and marks it as written then.
        let _ = self.save_ledger(&ledger);
        written.map(|()| document)
    }

    /// Makes a document the list on this Mac. Records that only exist here are set aside first.
    fn install(&self, mut kept: Kept, document: &Document) -> Result<Kept, &'static str> {
        let list = &document.subscriptions;
        if kept.hub != ICLOUD {
            let own = missing(&kept.subscriptions, list);
            kept.set_aside(own);
        }
        let others = || {
            let documents = self.documents.values();
            documents.filter(|other| other.writer_id != self.writer)
        };
        kept.unseen
            .retain(|record| !others().any(|other| seen(record, &other.subscriptions)));
        if document.writer_id != self.writer {
            // Another Mac wrote its list without knowing about these.
            let lost = std::mem::take(&mut kept.unseen);
            kept.set_aside(lost);
        }
        kept.subscriptions.clone_from(list);
        kept.updated_at = document.token();
        kept.hub = ICLOUD.into();
        Ok(kept)
    }

    /// Follows the shared list and carries out a choice about the records that were set aside.
    pub(crate) fn sync(&mut self, folder: &impl Folder, choice: Option<Choice>) -> Summary {
        let mut notice = self.follow(folder, choice).err();
        let kept = self.kept().unwrap_or_else(|problem| {
            notice = Some(problem);
            Kept::default()
        });
        Summary {
            names: kept.subscriptions.iter().map(name).collect(),
            aside: kept.aside().len(),
            notice,
        }
    }

    fn follow(&mut self, folder: &impl Folder, choice: Option<Choice>) -> Result<(), &'static str> {
        let mut kept = self.kept()?;
        if choice == Some(Choice::Discard) {
            kept.forget_aside();
            self.save(&kept)?;
        }
        let Found {
            newest,
            ledger,
            complete,
        } = self.discover(folder)?;
        if !complete {
            // A readable list still counts, unless a newer one was already here or a list of
            // version 2 can be in the unreadable file.
            let known = kept.revision().filter(|_| kept.hub == ICLOUD);
            let newest = newest.filter(|newest| {
                let known = known.as_ref().map(Revision::order);
                newest.schema_version == *VERSIONS.end() && known <= Some(newest.revision.order())
            });
            if let Some(newest) = newest {
                let next = self.install(kept.clone(), &newest)?;
                if next != kept {
                    self.save(&next)?;
                }
            }
            return Err(UNAVAILABLE);
        }
        let current = match newest {
            Some(newest) => {
                let next = self.install(kept.clone(), &newest)?;
                if next != kept {
                    self.save(&next)?;
                }
                // The records were offered beside a list that another Mac has replaced.
                if choice == Some(Choice::Add) && next.updated_at != kept.updated_at {
                    return Err(CHANGED);
                }
                next
            }
            // Nobody has written a list yet, so this Mac starts it with its own.
            None => {
                let list = normalize(&kept.subscriptions).map_err(|_| UNFIT)?;
                if !kept.hub.is_empty() || list.is_empty() {
                    return Ok(());
                }
                let own = kept.subscriptions.clone();
                return self.add(folder, ledger, kept, list, own);
            }
        };
        let aside = current.aside().to_vec();
        if choice != Some(Choice::Add) || aside.is_empty() {
            return Ok(());
        }
        let mut list = current.subscriptions.clone();
        for record in &aside {
            match list.iter_mut().find(|known| known["id"] == record["id"]) {
                Some(known) => known.clone_from(record),
                None => list.push(record.clone()),
            }
        }
        let list = normalize(&list)
            .ok()
            .filter(|all| missing(&aside, all).is_empty())
            .ok_or(UNFIT)?;
        self.add(folder, ledger, current, list, aside)
    }

    /// Publishes a list with records from this Mac, and remembers them until another Mac has them.
    fn add(
        &mut self,
        folder: &impl Folder,
        ledger: Ledger,
        mut kept: Kept,
        list: Vec<Value>,
        own: Vec<Value>,
    ) -> Result<(), &'static str> {
        // Saved before the list is written, because another Mac can replace it right away.
        kept.unseen
            .retain(|record| find(&own, &record["id"]).is_none());
        let own = list
            .iter()
            .filter(|record| find(&own, &record["id"]).is_some());
        kept.unseen.extend(own.cloned());
        self.save(&kept)?;
        let document = self.publish(folder, ledger, list)?;
        kept.forget_aside();
        let kept = self.install(kept, &document)?;
        self.save(&kept)
    }
}

fn put(folder: &impl Folder, name: &str, document: &Document) -> Result<(), &'static str> {
    let bytes = serde_json::to_vec(document)
        .ok()
        .filter(|bytes| bytes.len() as u64 <= MAX_BYTES)
        .ok_or("The subscriptions are too large to share.")?;
    folder.write(name, &bytes).map_err(|_| UNAVAILABLE)
}

fn name(record: &Value) -> String {
    let text = |key: &str| record[key].as_str().unwrap_or_default().trim();
    let service = match text("customName") {
        "" => text("provider"),
        name => name,
    };
    [service, text("planName")]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    /// A folder that shows its files to each Mac when the test says so.
    #[derive(Clone, Default)]
    struct Drive {
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        broken: bool,
    }

    impl Folder for Drive {
        fn names(&self) -> io::Result<Vec<String>> {
            Ok(self.files.borrow().keys().cloned().collect())
        }

        fn read(&self, name: &str) -> io::Result<Vec<u8>> {
            let files = self.files.borrow();
            files
                .get(name)
                .cloned()
                .ok_or(io::ErrorKind::NotFound.into())
        }

        fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
            if self.broken {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            self.files.borrow_mut().insert(name.into(), bytes.into());
            Ok(())
        }
    }

    impl Drive {
        /// iCloud Drive brings the files of one folder to the other.
        fn deliver(&self, to: &Self) {
            let mut files = to.files.borrow_mut();
            files.extend(self.files.borrow().clone());
        }
    }

    struct Mac {
        profile: tempfile::TempDir,
        app: Subscriptions,
    }

    impl Mac {
        fn new(writer: &str, records: &[Value]) -> Self {
            let profile = tempfile::tempdir().unwrap();
            if !records.is_empty() {
                let file = json!({"version": 2, "subscriptions": records});
                profile_json::write(&profile.path().join("billing.json"), &file).unwrap();
            }
            let app = Subscriptions::new(profile.path(), writer);
            Self { profile, app }
        }

        fn sync(&mut self, drive: &Drive) -> Summary {
            self.app.sync(drive, None)
        }

        fn restart(&mut self) {
            self.app = Subscriptions::new(self.profile.path(), &self.app.writer.clone());
        }

        fn file(&self) -> Vec<u8> {
            std::fs::read(self.profile.path().join("billing.json")).unwrap_or_default()
        }
    }

    fn plan(id: &str, name: &str, time: &str) -> Value {
        let record = json!({
            "id": id, "provider": "custom", "customName": name, "amountMinor": 2000,
            "currency": "USD", "startDate": "2026-01-05", "updatedAt": time,
        });
        normalize(&[record]).unwrap().pop().unwrap()
    }

    const EARLY: &str = "2026-01-05T00:00:00.000Z";
    const LATE: &str = "2026-02-05T00:00:00.000Z";

    /// What another Mac writes when it changes the newest list.
    fn write_as(drive: &Drive, writer: &str, counter: u64, version: u64, list: &[Value]) {
        let document = json!({
            "schemaVersion": version, "kind": "subscriptions", "writerId": writer,
            "revision": {"counter": counter, "writerId": writer},
            "updatedAt": LATE, "subscriptions": list,
        });
        let bytes = serde_json::to_vec(&document).unwrap();
        drive.write(&file_name(writer), &bytes).unwrap();
    }

    fn newest(drive: &Drive) -> Document {
        let files = drive.files.borrow();
        let documents = files
            .iter()
            .map(|(name, bytes)| Document::parse(bytes, name).unwrap());
        documents.max_by(|a, b| a.rank().cmp(&b.rank())).unwrap()
    }

    #[test]
    fn the_first_mac_starts_the_list_and_the_next_one_is_asked_about_its_own() {
        let drive = Drive::default();
        let mut empty = Mac::new("mac-0", &[]);
        assert_eq!(empty.sync(&drive), Summary::default());
        assert!(drive.files.borrow().is_empty() && empty.file().is_empty());

        let shared = plan("sub_1", "Generated plan", EARLY);
        let mut first = Mac::new("mac-1", std::slice::from_ref(&shared));
        assert_eq!(first.sync(&drive).names, ["Generated plan"]);
        let written = newest(&drive);
        assert_eq!((written.schema_version, written.revision.counter), (2, 1));
        // The same list isn't written again.
        let before = drive.files.borrow().clone();
        first.sync(&drive);
        first.restart();
        first.sync(&drive);
        assert_eq!(*drive.files.borrow(), before);

        let own = plan("sub_2", "Second plan", EARLY);
        let mut second = Mac::new("mac-2", &[own, shared.clone()]);
        let seen = second.sync(&drive);
        assert_eq!((seen.names.len(), seen.aside, seen.notice), (1, 1, None));
        assert_eq!(*drive.files.borrow(), before);
        // The question survives a restart, and an answer shares the record.
        second.restart();
        assert_eq!(second.sync(&drive).aside, 1);
        let added = second.app.sync(&drive, Some(Choice::Add));
        assert_eq!((added.names.len(), added.aside, added.notice), (2, 0, None));
        assert_eq!(newest(&drive).revision.counter, 2);
        assert_eq!(first.sync(&drive).names, ["Generated plan", "Second plan"]);
        assert_eq!(first.sync(&drive).aside, 0);
    }

    #[test]
    fn two_macs_that_start_a_list_at_once_lose_nothing() {
        let (one, two) = (Drive::default(), Drive::default());
        let mut first = Mac::new("mac-1", &[plan("sub_1", "First", EARLY)]);
        let mut second = Mac::new("mac-2", &[plan("sub_2", "Second", EARLY)]);
        first.sync(&one);
        second.sync(&two);
        one.deliver(&two);
        two.deliver(&one);
        // The same revision number: the writer decides on both Macs.
        assert_eq!(second.sync(&two).names, ["Second"]);
        let kept = first.sync(&one);
        assert_eq!(
            (kept.names.as_slice(), kept.aside),
            (&["Second".to_owned()][..], 1)
        );
        first.restart();
        assert_eq!(first.sync(&one).aside, 1);
        assert_eq!(
            first.app.sync(&one, Some(Choice::Add)).names,
            ["Second", "First"]
        );
        one.deliver(&two);
        assert_eq!(second.sync(&two).names, ["Second", "First"]);
        assert_eq!(second.sync(&two).aside, 0);

        // Now that the other Mac has the record, it can also delete it.
        write_as(&two, "mac-2", 3, 2, &newest(&two).subscriptions);
        two.deliver(&one);
        first.sync(&one);
        write_as(&one, "mac-2", 4, 2, &[]);
        let cleared = first.sync(&one);
        assert_eq!((cleared.names.len(), cleared.aside), (0, 0));
    }

    #[test]
    fn a_discarded_record_is_gone_and_an_old_answer_changes_nothing() {
        let drive = Drive::default();
        write_as(&drive, "mac-1", 5, 2, &[plan("sub_1", "Shared", LATE)]);
        let mut mac = Mac::new("mac-2", &[plan("sub_1", "Mine", EARLY)]);
        // The same record with other details also waits.
        assert_eq!(mac.sync(&drive).aside, 1);
        write_as(&drive, "mac-1", 6, 2, &[plan("sub_1", "Renamed", LATE)]);
        let late = mac.app.sync(&drive, Some(Choice::Add));
        assert_eq!((late.aside, late.notice), (1, Some(CHANGED)));
        assert_eq!(late.names, ["Renamed"]);
        assert_eq!(drive.files.borrow().len(), 1);
        let left = mac.app.sync(&drive, Some(Choice::Discard));
        assert_eq!((left.aside, left.names.len(), left.notice), (0, 1, None));
    }

    #[test]
    fn a_list_from_a_hub_is_set_aside_before_the_shared_one_replaces_it() {
        let drive = Drive::default();
        write_as(&drive, "mac-1", 1, 2, &[plan("sub_1", "Shared", LATE)]);
        let mut mac = Mac::new("mac-2", &[]);
        let own = [plan("sub_1", "Shared", LATE), plan("sub_2", "Mine", EARLY)];
        let file = json!({"version": 2, "hub": "a", "updatedAt": "v1", "subscriptions": own});
        profile_json::write(&mac.profile.path().join("billing.json"), &file).unwrap();
        let view = mac.sync(&drive);
        assert_eq!(
            (view.names.as_slice(), view.aside),
            (&["Shared".to_owned()][..], 1)
        );
        assert_eq!(mac.app.kept().unwrap().aside()[0]["id"], "sub_2");
    }

    #[test]
    fn an_unreadable_file_does_not_hold_the_others_back() {
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2", &[]);
        write_as(&drive, "mac-1", 3, 2, &[plan("sub_1", "Shared", LATE)]);
        mac.sync(&drive);
        let broken = file_name("mac-3");
        drive.write(&broken, b"{").unwrap();
        write_as(&drive, "mac-1", 4, 2, &[plan("sub_1", "Renamed", LATE)]);
        let view = mac.sync(&drive);
        assert_eq!(view.names, ["Renamed"]);
        // It can hold a newer list, so nothing is written yet.
        assert_eq!(view.notice, Some(UNAVAILABLE));
        // An older list never comes back in place of one that can't be read now.
        write_as(&drive, "mac-3", 5, 2, &[plan("sub_1", "Newest", LATE)]);
        assert_eq!(mac.sync(&drive).names, ["Newest"]);
        drive.write(&broken, b"{").unwrap();
        mac.restart();
        assert_eq!(mac.sync(&drive).names, ["Newest"]);
        // A damaged counter makes no list newer.
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2", &[]);
        let damaged = [plan("sub_1", "Damaged", LATE)];
        write_as(&drive, "mac-3", MAX_COUNTER, 2, &damaged);
        assert_eq!(mac.sync(&drive).names, ["Damaged"]);
        drive.write(&broken, b"{").unwrap();
        write_as(&drive, "mac-1", 1, 2, &[plan("sub_1", "Shared", LATE)]);
        mac.restart();
        assert_eq!(mac.sync(&drive).names, ["Shared"]);
    }

    #[test]
    fn a_file_that_is_missing_or_unreadable_stops_every_write() {
        let shared = plan("sub_1", "Shared", LATE);
        let own = || Mac::new("mac-2", &[plan("sub_2", "Mine", EARLY)]);
        let name = file_name("mac-1");
        // A file that is only online counts as unread, so no second list is started.
        let online = Drive::default();
        online.write(&format!(".{name}.icloud"), b"").unwrap();
        let cut = Drive::default();
        cut.write(&name, br#"{"schemaVersion":2,"kind":"subscriptions""#)
            .unwrap();
        let newer = Drive::default();
        write_as(&newer, "mac-1", 1, 3, std::slice::from_ref(&shared));
        let odd = Drive::default();
        let mut foreign = shared.clone();
        foreign["currency"] = "XYZ".into();
        write_as(&odd, "mac-1", 1, 2, &[foreign]);
        let twice = Drive::default();
        write_as(&twice, "mac-1", 1, 2, &[shared.clone(), shared.clone()]);
        for drive in [online, cut, newer, odd, twice] {
            let mut mac = own();
            let (files, kept) = (drive.files.borrow().clone(), mac.file());
            for choice in [None, Some(Choice::Add)] {
                let view = mac.app.sync(&drive, choice);
                assert_eq!(view.notice, Some(UNAVAILABLE));
                assert_eq!(
                    (view.names.as_slice(), view.aside),
                    (&["Mine".to_owned()][..], 0)
                );
            }
            assert_eq!(*drive.files.borrow(), files);
            assert_eq!(mac.file(), kept);
        }

        // The newest list vanished for a moment. What is kept here stays.
        let drive = Drive::default();
        let mut mac = own();
        mac.sync(&drive);
        drive.files.borrow_mut().clear();
        mac.restart();
        let view = mac.sync(&drive);
        assert_eq!((view.names.len(), view.notice), (1, Some(UNAVAILABLE)));
        // Also when only a list from an older version is left.
        write_as(&drive, "mac-1", 90, 1, &[]);
        assert_eq!(mac.sync(&drive).notice, Some(UNAVAILABLE));
        write_as(&drive, "mac-1", 91, 2, &[]);
        assert_eq!(mac.sync(&drive).notice, None);
    }

    #[test]
    fn an_interrupted_write_is_finished_and_a_failed_one_is_not() {
        let mut drive = Drive::default();
        let mut mac = Mac::new("mac-1", &[plan("sub_1", "Plan", EARLY)]);
        drive.broken = true;
        let failed = mac.sync(&drive);
        assert_eq!((failed.names.len(), failed.notice), (1, Some(UNAVAILABLE)));
        let ledger = |mac: &Mac| profile_json::read::<Ledger>(&mac.app.ledger_path).unwrap();
        assert!(ledger(&mac).pending.is_none() && ledger(&mac).published == 0);
        drive.broken = false;
        assert_eq!(mac.sync(&drive).notice, None);
        let document = newest(&drive);
        assert_eq!(document.revision.counter, 2);

        // The app stopped between its own note and the file.
        let interrupted = Ledger {
            counter: 2,
            published: 0,
            pending: Some(document.clone()),
        };
        for landed in [true, false] {
            if !landed {
                drive.files.borrow_mut().clear();
            }
            profile_json::write(&mac.app.ledger_path, &interrupted).unwrap();
            mac.restart();
            assert_eq!(mac.sync(&drive).notice, None);
            assert_eq!(newest(&drive), document);
            assert_eq!((ledger(&mac).published, ledger(&mac).pending), (2, None));
        }
    }

    #[test]
    fn a_damaged_list_on_this_mac_is_never_replaced() {
        let drive = Drive::default();
        write_as(&drive, "mac-1", 1, 2, &[plan("sub_1", "Shared", LATE)]);
        for text in ["{", r#"{"version":3,"subscriptions":[]}"#] {
            let mut mac = Mac::new("mac-2", &[]);
            let path = mac.profile.path().join("billing.json");
            std::fs::write(&path, text).unwrap();
            let view = mac.app.sync(&drive, Some(Choice::Add));
            assert_eq!((view.names.len(), view.notice), (0, Some(DAMAGED)));
            assert_eq!(mac.file(), text.as_bytes());
        }
    }

    #[test]
    fn a_list_from_before_plan_history_is_read_until_a_newer_one_exists() {
        let drive = Drive::default();
        let older = json!({
            "id": "sub_1", "provider": "Claude", "planName": "Pro", "amountMinor": 2000,
            "currency": "USD", "interval": "month", "startDate": "2026-01-05",
            "updatedAt": EARLY,
        });
        write_as(&drive, "mac-1", 40, 1, &[older]);
        let mut mac = Mac::new("mac-2", &[]);
        assert_eq!(mac.sync(&drive).names, ["claude · Pro"]);
        write_as(&drive, "mac-3", 2, 2, &[plan("sub_1", "New", LATE)]);
        assert_eq!(mac.sync(&drive).names, ["New"]);
    }

    #[test]
    fn only_files_of_a_writer_count() {
        let name = file_name("mac-1");
        assert_eq!(writer_file(&name), Some(false));
        assert_eq!(writer_file(&format!(".{name}.icloud")), Some(true));
        for other in [
            "writer-1.json",
            "device-1.json",
            ".pending-1",
            &name.to_uppercase(),
        ] {
            assert_eq!(writer_file(other), None);
        }
        // A document in another writer's file is refused.
        let drive = Drive::default();
        write_as(&drive, "mac-1", 1, 2, &[]);
        let bytes = drive.read(&name).unwrap();
        assert!(Document::parse(&bytes, &name).is_some());
        assert!(Document::parse(&bytes, &file_name("mac-2")).is_none());
    }

    #[test]
    fn a_damaged_counter_stops_no_mac_and_loses_no_record() {
        for counter in [MAX_COUNTER, MAX_COUNTER - 1] {
            let drive = Drive::default();
            write_as(
                &drive,
                "mac-1",
                counter,
                2,
                &[plan("sub_1", "Shared", LATE)],
            );
            let mut mac = Mac::new("mac-2", &[plan("sub_2", "Mine", EARLY)]);
            assert_eq!(mac.sync(&drive).names, ["Shared"]);
            let added = mac.app.sync(&drive, Some(Choice::Add));
            assert_eq!((added.names.len(), added.notice), (2, None), "{counter}");
            // The Mac with the damaged counter follows, and can write again too.
            let mut first = Mac::new("mac-1", &[plan("sub_3", "Third", EARLY)]);
            let ledger = json!({"counter": counter, "published": counter, "pending": null});
            profile_json::write(&first.app.ledger_path, &ledger).unwrap();
            assert_eq!(first.sync(&drive).names, ["Shared", "Mine"]);
            let added = first.app.sync(&drive, Some(Choice::Add));
            assert_eq!((added.names.len(), added.notice), (3, None));
            assert_eq!(mac.sync(&drive).names.len(), 3);
        }
    }

    #[test]
    fn a_record_is_seen_by_its_time_and_not_by_its_text() {
        let known = |time: &str| {
            let mut other = plan("sub_1", "Other", LATE);
            other["updatedAt"] = time.into();
            [other]
        };
        let record = plan("sub_1", "Mine", LATE);
        for (time, later) in [
            // Half an hour earlier, the same moment, and half an hour later.
            ("2026-02-05T01:30:00+02:00", false),
            ("2026-02-05T00:00:00Z", false),
            ("2026-02-04T22:30:00-02:00", true),
        ] {
            assert_eq!(seen(&record, &known(time)), later, "{time}");
        }
    }
}
