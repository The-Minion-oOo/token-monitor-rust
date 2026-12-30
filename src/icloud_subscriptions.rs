//! One list of subscriptions for the Macs that share an iCloud Drive folder, in the documents of
//! Javis v0.113.0. The app reads and changes it as it does the list of a Hub.
//!
//! Each Mac writes only its own file and the newest document counts. Nothing decides between two
//! Macs that write at the same moment, so a record from here that no other Mac has seen yet is
//! remembered. If the list then loses it, the app sets it aside until I decide.

use crate::hub::subscriptions::{self as list, Exchange, Refused, normalize, stamp};
use crate::profile_json;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// The name that stands for the shared folder where a list otherwise names its Hub.
pub(crate) const ICLOUD: &str = "icloud";
const KIND: &str = "subscriptions";
/// Version 1 has no plan history. It is read, but any version 2 document counts before it.
const VERSIONS: std::ops::RangeInclusive<u64> = 1..=2;
const MAX_DOCUMENTS: usize = 256;
pub(crate) const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The largest number JavaScript also reads exactly.
const MAX_COUNTER: u64 = (1 << 53) - 1;
/// Nobody changes a list this often, so a higher counter is damaged.
const MAX_CHANGES: u64 = 1 << 40;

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
    /// The last document that the app was given.
    given: Option<Revision>,
    /// Records from this Mac that no document of another Mac has had yet.
    unseen: Vec<Value>,
    /// Those of them that another Mac's list replaced, until the app has set them aside.
    lost: Vec<Value>,
}

fn find<'a>(list: &'a [Value], id: &Value) -> Option<&'a Value> {
    list.iter().find(|record| record["id"] == *id)
}

fn updated(record: &Value) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(record["updatedAt"].as_str()?).ok()
}

/// Whether another Mac knew this version of a record, or a later one.
fn seen(record: &Value, list: &[Value]) -> bool {
    find(list, &record["id"])
        .is_some_and(|known| known == record || updated(known) > updated(record))
}

/// What the folder says about the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Look {
    /// Names the list that counts now. It is empty until a Mac has written one.
    pub(crate) version: String,
    pub(crate) readable: bool,
    /// Records from this Mac that a list of another one replaced.
    pub(crate) lost: Vec<Value>,
}

pub(crate) struct Subscriptions {
    writer: String,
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
            ledger_path: profile.join("icloud-subscriptions.json"),
            documents: BTreeMap::new(),
        }
    }

    fn save_ledger(&self, ledger: &Ledger) -> Result<(), Refused> {
        profile_json::write(&self.ledger_path, ledger).map_err(|_| Refused::Unreachable)
    }

    /// Reads every document. `Err` means that none can be trusted to be the newest.
    fn discover(&mut self, folder: &impl Folder) -> Result<Found, Refused> {
        let mut ledger: Ledger =
            profile_json::read(&self.ledger_path).map_err(|_| Refused::Unreachable)?;
        let names = folder.names().map_err(|_| Refused::Unreachable)?;
        let files: Vec<_> = names
            .iter()
            .filter_map(|name| Some((name, writer_file(name)?)))
            .collect();
        if files.len() > MAX_DOCUMENTS {
            return Err(Refused::Unreachable);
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
                return Err(Refused::Unreachable);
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
    ) -> Result<Document, Refused> {
        let known = self.documents.values().map(|known| known.revision.counter);
        let known = known.chain([ledger.counter, ledger.published]);
        let counter = known.map(counted).max().unwrap_or_default() + 1;
        if counter > MAX_CHANGES {
            return Err(Refused::Unreachable);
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
            ledger.given = Some(document.revision.clone());
            self.documents.insert(own, document.clone());
        }
        // Without this, the next look finds the same document and marks it as written then.
        let _ = self.save_ledger(&ledger);
        written.map(|()| document)
    }

    /// The document that counts, for reading. A readable list still counts beside a file that can't
    /// be read, unless a newer one was given before or a list of version 2 can be in that file.
    fn current(found: &Found) -> Result<Option<&Document>, Refused> {
        let newest = found.newest.as_ref();
        if found.complete {
            return Ok(newest);
        }
        let given = found.ledger.given.as_ref().map(Revision::order);
        let known = newest.filter(|newest| {
            newest.schema_version == *VERSIONS.end() && given <= Some(newest.revision.order())
        });
        known.map(Some).ok_or(Refused::Unreachable)
    }

    /// Notes which records of this Mac the others have, and which a list of theirs replaced.
    fn follow(&self, found: &mut Found) -> Result<(), Refused> {
        let (newest, before) = (Self::current(found)?.cloned(), found.ledger.clone());
        let ledger = &mut found.ledger;
        let theirs = |record: &Value| {
            let others = self.documents.values();
            others
                .filter(|other| other.writer_id != self.writer)
                .any(|other| seen(record, &other.subscriptions))
        };
        ledger.unseen.retain(|record| !theirs(record));
        if let Some(newest) = &newest {
            if newest.writer_id != self.writer {
                let lost = std::mem::take(&mut ledger.unseen);
                ledger
                    .lost
                    .retain(|record| find(&lost, &record["id"]).is_none());
                ledger.lost.extend(lost);
            }
            ledger.given = Some(newest.revision.clone());
        }
        if *ledger != before {
            self.save_ledger(ledger)?;
        }
        Ok(())
    }

    pub(crate) fn look(&mut self, folder: &impl Folder) -> Look {
        let mut found = match self.discover(folder) {
            Ok(found) => found,
            Err(_) => return Look::default(),
        };
        let readable = self.follow(&mut found).is_ok();
        let newest = Self::current(&found).ok().flatten();
        Look {
            version: newest.map(Document::token).unwrap_or_default(),
            readable,
            lost: found.ledger.lost,
        }
    }

    /// The app has set these records aside.
    pub(crate) fn kept(&mut self, records: &[Value]) {
        if let Ok(mut ledger) = profile_json::read::<Ledger>(&self.ledger_path) {
            ledger.lost.retain(|record| !records.contains(record));
            let _ = self.save_ledger(&ledger);
        }
    }

    /// Answers the app as a Hub does.
    pub(crate) fn exchange(&mut self, folder: &impl Folder, exchange: Exchange) {
        let answer = match exchange.edit {
            Some((records, base)) => self.change(folder, &records, &base),
            None => self.read(folder),
        };
        let _ = exchange.answer.send(answer);
    }

    fn read(&mut self, folder: &impl Folder) -> Result<list::Document, Refused> {
        let mut found = self.discover(folder)?;
        self.follow(&mut found)?;
        Ok(given(Self::current(&found)?))
    }

    fn change(
        &mut self,
        folder: &impl Folder,
        records: &[Value],
        base: &str,
    ) -> Result<list::Document, Refused> {
        let mut found = self.discover(folder)?;
        // An unread file can hold a newer list, so nothing is written beside it.
        if !found.complete {
            return Err(Refused::Unreachable);
        }
        self.follow(&mut found)?;
        let current = given(found.newest.as_ref());
        if current.updated_at != base {
            return Err(Refused::Stale(Some(current)));
        }
        let normal = normalize(records).ok();
        // A record that the list can't keep stops the change instead of getting lost.
        let normal = normal.filter(|normal| normal.len() == records.len());
        let records = normal.ok_or(Refused::Rejected)?;
        let mut ledger = found.ledger;
        let before = ledger.unseen.clone();
        ledger.unseen.retain(|record| records.contains(record));
        let new = records
            .iter()
            .filter(|record| !current.subscriptions.contains(record));
        for record in new {
            ledger.unseen.retain(|known| known["id"] != record["id"]);
            ledger.unseen.push(record.clone());
        }
        match self.publish(folder, ledger, records) {
            Ok(document) => Ok(given(Some(&document))),
            Err(problem) => {
                // The app keeps showing the list without these.
                if let Ok(mut ledger) = profile_json::read::<Ledger>(&self.ledger_path) {
                    ledger.unseen = before;
                    let _ = self.save_ledger(&ledger);
                }
                Err(problem)
            }
        }
    }
}

/// A document as the app knows the list of a Hub.
fn given(document: Option<&Document>) -> list::Document {
    document.map_or_else(list::Document::default, |document| list::Document {
        version: list::VERSION,
        updated_at: document.token(),
        subscriptions: document.subscriptions.clone(),
    })
}

fn put(folder: &impl Folder, name: &str, document: &Document) -> Result<(), Refused> {
    let bytes = serde_json::to_vec(document)
        .ok()
        .filter(|bytes| bytes.len() as u64 <= MAX_BYTES)
        .ok_or(Refused::Rejected)?;
    folder.write(name, &bytes).map_err(|_| Refused::Unreachable)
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
        /// What the app shows, and which version that is.
        list: list::Document,
    }

    impl Mac {
        fn new(writer: &str) -> Self {
            let profile = tempfile::tempdir().unwrap();
            let app = Subscriptions::new(profile.path(), writer);
            Self {
                profile,
                app,
                list: list::Document::default(),
            }
        }

        /// Reads the list if there is a newer one. Returns the names in it.
        fn sync(&mut self, drive: &Drive) -> Vec<&str> {
            let look = self.app.look(drive);
            if look.readable && look.version != self.list.updated_at {
                self.list = self.ask(drive, None).unwrap();
            }
            let records = self.list.subscriptions.iter();
            records
                .map(|record| record["customName"].as_str().unwrap())
                .collect()
        }

        fn ask(
            &mut self,
            drive: &Drive,
            edit: Option<(Vec<Value>, String)>,
        ) -> Result<list::Document, Refused> {
            let (answer, answers) = std::sync::mpsc::channel();
            self.app.exchange(drive, Exchange { edit, answer });
            answers.try_recv().unwrap()
        }

        fn save(&mut self, drive: &Drive, records: &[Value]) -> Result<(), Refused> {
            let base = self.list.updated_at.clone();
            self.list = self.ask(drive, Some((records.to_vec(), base)))?;
            Ok(())
        }

        fn restart(&mut self) {
            self.app = Subscriptions::new(self.profile.path(), &self.app.writer.clone());
        }

        fn ledger(&self) -> Ledger {
            profile_json::read(&self.app.ledger_path).unwrap()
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
    fn a_change_reaches_the_other_mac_and_comes_back() {
        let drive = Drive::default();
        let (mut first, mut second) = (Mac::new("mac-1"), Mac::new("mac-2"));
        assert!(first.sync(&drive).is_empty());
        let look = first.app.look(&drive);
        assert_eq!((look.version.as_str(), look.readable), ("", true));
        assert!(drive.files.borrow().is_empty());

        let one = plan("sub_1", "One", EARLY);
        first.save(&drive, std::slice::from_ref(&one)).unwrap();
        let written = newest(&drive);
        assert_eq!((written.schema_version, written.revision.counter), (2, 1));
        assert_eq!(second.sync(&drive), ["One"]);
        // An edit, a second plan and a deletion, each from the list that the other one made.
        let edited = plan("sub_1", "Edited", LATE);
        second
            .save(&drive, &[edited, plan("sub_2", "Two", EARLY)])
            .unwrap();
        assert_eq!(first.sync(&drive), ["Edited", "Two"]);
        let left = first.list.subscriptions[1..].to_vec();
        first.save(&drive, &left).unwrap();
        second.restart();
        assert_eq!(second.sync(&drive), ["Two"]);
        assert_eq!(newest(&drive).revision.counter, 3);
        // Nothing says that the first Mac knew the edit it deleted, so I am asked about it.
        assert!(first.app.look(&drive).lost.is_empty());
        let lost = second.app.look(&drive).lost;
        assert_eq!(lost, [plan("sub_1", "Edited", LATE)]);
        second.app.kept(&lost);
        // Nothing is written while nothing changes.
        let before = drive.files.borrow().clone();
        first.restart();
        first.sync(&drive);
        second.sync(&drive);
        assert_eq!(*drive.files.borrow(), before);
    }

    #[test]
    fn a_change_to_an_older_list_is_refused_with_the_newer_one() {
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2");
        write_as(&drive, "mac-1", 5, 2, &[plan("sub_1", "Shared", LATE)]);
        mac.sync(&drive);
        write_as(&drive, "mac-1", 6, 2, &[plan("sub_1", "Renamed", LATE)]);
        let Err(Refused::Stale(Some(newer))) = mac.save(&drive, &[]) else {
            panic!("It was saved");
        };
        assert_eq!(newer.subscriptions[0]["customName"], "Renamed");
        assert_eq!(drive.files.borrow().len(), 1);
        // A record that no Mac could read stops the change, not the list.
        mac.sync(&drive);
        assert_eq!(
            mac.save(&drive, &[json!({"id": "x"})]),
            Err(Refused::Rejected)
        );
        assert_eq!(drive.files.borrow().len(), 1);
    }

    #[test]
    fn two_macs_that_write_at_once_lose_nothing() {
        let (one, two) = (Drive::default(), Drive::default());
        let (mut first, mut second) = (Mac::new("mac-1"), Mac::new("mac-2"));
        first.save(&one, &[plan("sub_1", "First", EARLY)]).unwrap();
        second
            .save(&two, &[plan("sub_2", "Second", EARLY)])
            .unwrap();
        one.deliver(&two);
        two.deliver(&one);
        // The same revision number: the writer decides on both Macs.
        assert_eq!(second.sync(&two), ["Second"]);
        assert!(second.app.look(&two).lost.is_empty());
        assert_eq!(first.sync(&one), ["Second"]);
        first.restart();
        let lost = first.app.look(&one).lost;
        assert_eq!(lost, [plan("sub_1", "First", EARLY)]);
        // The app set it aside, and then I add it again.
        first.app.kept(&lost);
        assert!(first.app.look(&one).lost.is_empty());
        let both = [first.list.subscriptions.clone(), lost].concat();
        first.save(&one, &both).unwrap();
        one.deliver(&two);
        assert_eq!(second.sync(&two), ["Second", "First"]);

        // Now that the other Mac has the record, it can also delete it.
        write_as(&two, "mac-2", 3, 2, &newest(&two).subscriptions);
        two.deliver(&one);
        first.sync(&one);
        write_as(&one, "mac-2", 4, 2, &[]);
        assert!(first.sync(&one).is_empty());
        assert!(first.app.look(&one).lost.is_empty());
    }

    #[test]
    fn an_unreadable_file_does_not_hold_the_others_back() {
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2");
        write_as(&drive, "mac-1", 3, 2, &[plan("sub_1", "Shared", LATE)]);
        mac.sync(&drive);
        let broken = file_name("mac-3");
        drive.write(&broken, b"{").unwrap();
        write_as(&drive, "mac-1", 4, 2, &[plan("sub_1", "Renamed", LATE)]);
        assert_eq!(mac.sync(&drive), ["Renamed"]);
        // It can hold a newer list, so nothing is written yet.
        assert_eq!(mac.save(&drive, &[]), Err(Refused::Unreachable));
        // An older list never comes back in place of one that can't be read now.
        write_as(&drive, "mac-3", 5, 2, &[plan("sub_1", "Newest", LATE)]);
        assert_eq!(mac.sync(&drive), ["Newest"]);
        drive.write(&broken, b"{").unwrap();
        mac.restart();
        assert_eq!(mac.sync(&drive), ["Newest"]);
        // A damaged counter makes no list newer.
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2");
        let damaged = [plan("sub_1", "Damaged", LATE)];
        write_as(&drive, "mac-3", MAX_COUNTER, 2, &damaged);
        assert_eq!(mac.sync(&drive), ["Damaged"]);
        drive.write(&broken, b"{").unwrap();
        write_as(&drive, "mac-1", 1, 2, &[plan("sub_1", "Shared", LATE)]);
        mac.restart();
        assert_eq!(mac.sync(&drive), ["Shared"]);
    }

    #[test]
    fn a_file_that_is_missing_or_unreadable_stops_every_write() {
        let shared = plan("sub_1", "Shared", LATE);
        let own = [plan("sub_2", "Mine", EARLY)];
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
            let mut mac = Mac::new("mac-2");
            let files = drive.files.borrow().clone();
            assert!(!mac.app.look(&drive).readable);
            assert_eq!(mac.ask(&drive, None), Err(Refused::Unreachable));
            assert_eq!(mac.save(&drive, &own), Err(Refused::Unreachable));
            assert_eq!(*drive.files.borrow(), files);
        }

        // The newest list vanished for a moment. What the app shows stays.
        let drive = Drive::default();
        let mut mac = Mac::new("mac-2");
        mac.save(&drive, &own).unwrap();
        drive.files.borrow_mut().clear();
        mac.restart();
        assert_eq!(mac.sync(&drive), ["Mine"]);
        assert!(!mac.app.look(&drive).readable);
        // Also when only a list from an older version is left.
        write_as(&drive, "mac-1", 90, 1, &[]);
        assert!(!mac.app.look(&drive).readable);
        write_as(&drive, "mac-1", 91, 2, &[]);
        assert!(mac.app.look(&drive).readable);
    }

    #[test]
    fn an_interrupted_write_is_finished_and_a_failed_one_is_not() {
        let mut drive = Drive::default();
        let mut mac = Mac::new("mac-1");
        let own = [plan("sub_1", "Plan", EARLY)];
        drive.broken = true;
        assert_eq!(mac.save(&drive, &own), Err(Refused::Unreachable));
        let ledger = mac.ledger();
        assert!(ledger.pending.is_none() && ledger.published == 0 && ledger.unseen.is_empty());
        drive.broken = false;
        mac.save(&drive, &own).unwrap();
        let document = newest(&drive);
        assert_eq!(document.revision.counter, 2);

        // The app stopped between its own note and the file.
        let interrupted = Ledger {
            counter: 2,
            pending: Some(document.clone()),
            ..Ledger::default()
        };
        for landed in [true, false] {
            if !landed {
                drive.files.borrow_mut().clear();
            }
            profile_json::write(&mac.app.ledger_path, &interrupted).unwrap();
            mac.restart();
            assert!(mac.app.look(&drive).readable);
            assert_eq!(newest(&drive), document);
            assert_eq!((mac.ledger().published, mac.ledger().pending), (2, None));
        }
    }

    #[test]
    fn a_list_from_before_plan_history_is_read_until_a_newer_one_exists() {
        let drive = Drive::default();
        let older = json!({
            "id": "sub_1", "provider": "custom", "customName": "Older", "planName": "Pro",
            "amountMinor": 2000, "currency": "USD", "interval": "month",
            "startDate": "2026-01-05", "updatedAt": EARLY,
        });
        write_as(&drive, "mac-1", 40, 1, &[older]);
        let mut mac = Mac::new("mac-2");
        assert_eq!(mac.sync(&drive), ["Older"]);
        write_as(&drive, "mac-3", 2, 2, &[plan("sub_1", "New", LATE)]);
        assert_eq!(mac.sync(&drive), ["New"]);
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
            let shared = plan("sub_1", "Shared", LATE);
            write_as(&drive, "mac-1", counter, 2, std::slice::from_ref(&shared));
            let mut mac = Mac::new("mac-2");
            assert_eq!(mac.sync(&drive), ["Shared"]);
            let both = [shared, plan("sub_2", "Mine", EARLY)];
            mac.save(&drive, &both).unwrap();
            // The Mac with the damaged counter follows, and can write again too.
            let mut first = Mac::new("mac-1");
            let ledger = json!({"counter": counter, "published": counter, "pending": null});
            profile_json::write(&first.app.ledger_path, &ledger).unwrap();
            assert_eq!(first.sync(&drive), ["Shared", "Mine"], "{counter}");
            let all = [&both[..], &[plan("sub_3", "Third", EARLY)]].concat();
            first.save(&drive, &all).unwrap();
            assert_eq!(mac.sync(&drive).len(), 3);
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
