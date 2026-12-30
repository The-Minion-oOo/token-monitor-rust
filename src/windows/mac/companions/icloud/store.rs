use super::super::Reports;
use crate::hub_wire::usage_window_ends;
use crate::icloud_device::{Claim, Device};
use crate::icloud_subscriptions;
use crate::profile_json;
use chrono::{DateTime, Duration, Utc};
use objc2_foundation::{NSFileManager, NSString, NSURL};
use rustix::fd::OwnedFd;
use rustix::fs::{self as at, AtFlags, Dir, Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use super::super::usage_totals::Totals;

const SCHEMA: u8 = 1;
const FILE_LIMIT: u64 = 8192;
const MAX_DOCUMENTS: usize = 256;
/// iCloud Drive uploads every version of a file, and usage changes all the time while an agent works.
const WRITE_GAP: Duration = Duration::minutes(1);
const HEARTBEAT: Duration = Duration::minutes(5);
const STALE: Duration = Duration::minutes(10);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) struct Folder {
    path: PathBuf,
    device: u64,
    inode: u64,
}

const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

impl Folder {
    pub(super) fn select(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let folder = File::from(at::open(&path, DIR_FLAGS, Mode::empty())?);
        let meta = folder.metadata()?;
        Ok(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    pub(super) fn name(&self) -> Option<&str> {
        self.path.file_name()?.to_str()
    }

    /// Asks iCloud Drive for a file that is only online. It arrives later, for another look.
    fn fetch(&self, name: &str) {
        let path = self.path.join("Token Monitor Rust/sync-v1").join(name);
        let Some(path) = path.to_str() else {
            return;
        };
        objc2::rc::autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(path));
            // Without a connection the next look asks again.
            let _ = NSFileManager::defaultManager().startDownloadingUbiquitousItemAtURL_error(&url);
        });
    }

    fn open(&self) -> io::Result<File> {
        let root = File::from(at::open(&self.path, DIR_FLAGS, Mode::empty())?);
        let meta = root.metadata()?;
        if (meta.dev(), meta.ino()) != (self.device, self.inode) {
            return Err(io::Error::other("Select the sync folder again."));
        }
        let app = subdirectory(&root, "Token Monitor Rust")?;
        subdirectory(&app, "sync-v1")
    }
}

fn subdirectory(parent: &File, name: &str) -> io::Result<File> {
    match at::openat(parent, name, DIR_FLAGS, Mode::empty()) {
        Ok(folder) => Ok(folder.into()),
        Err(rustix::io::Errno::NOENT) => {
            match at::mkdirat(parent, name, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            Ok(at::openat(parent, name, DIR_FLAGS, Mode::empty())?.into())
        }
        Err(error) => Err(error.into()),
    }
}

/// The documents of the shared subscriptions. They stop being written with the consent.
pub(super) struct Shelf<Active> {
    root: Folder,
    folder: File,
    active: Active,
}

impl<Permit, Active: Fn() -> Option<Permit>> icloud_subscriptions::Folder for Shelf<Active> {
    fn names(&self) -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(&self.folder)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let missing = online_name(name).or_else(|| {
                let online = name.ends_with(".json") && online_only(&self.folder, name);
                online.then_some(name)
            });
            names.push(match missing {
                Some(name) => {
                    self.root.fetch(&format!("subscriptions/{name}"));
                    format!(".{name}.icloud")
                }
                None => name.to_owned(),
            });
        }
        Ok(names)
    }

    fn read(&self, name: &str) -> io::Result<Vec<u8>> {
        read_file(&self.folder, name, icloud_subscriptions::MAX_BYTES)
    }

    fn write(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        if write_file(&self.folder, name, bytes, &self.active)? {
            Ok(())
        } else {
            Err(io::ErrorKind::Interrupted.into())
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Usage {
    expires: [Option<DateTime<Utc>>; 2],
    totals: [Totals; 3],
}

impl From<&Reports> for Usage {
    fn from([today, month, all_time]: &Reports) -> Self {
        Self {
            expires: usage_window_ends(today.day),
            totals: [today.into(), month.into(), all_time.into()],
        }
    }
}

impl Usage {
    fn valid(&self, updated: DateTime<Utc>) -> bool {
        self.totals.iter().all(|total| total.counts().is_some())
            && self
                .expires
                .iter()
                .zip([Duration::hours(28), Duration::days(33)])
                .all(|(end, limit)| {
                    end.is_none_or(|end| end.signed_duration_since(updated) <= limit)
                })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    schema_version: u8,
    writer: Uuid,
    revision: u64,
    updated_at: DateTime<Utc>,
    usage: Usage,
}

impl Record {
    fn valid(&self, now: DateTime<Utc>) -> bool {
        self.schema_version == SCHEMA
            && !self.writer.is_nil()
            && self.revision > 0
            && self.updated_at.timestamp() > 0
            && !self.ahead(now)
            && self.usage.valid(self.updated_at)
    }

    /// A clock is wrong, here or on the other Mac.
    fn ahead(&self, now: DateTime<Utc>) -> bool {
        self.updated_at.signed_duration_since(now) > Duration::minutes(5)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Cache {
    folder: Option<Folder>,
    records: BTreeMap<Uuid, Record>,
}

/// The hardware ID of this Mac. Only a hash of it is ever saved.
pub(super) fn machine() -> Option<[u8; 16]> {
    #[repr(C)]
    struct Wait {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn gethostuuid(id: *mut [u8; 16], wait: *const Wait) -> std::ffi::c_int;
    }
    let mut id = [0; 16];
    let wait = Wait {
        seconds: 1,
        nanoseconds: 0,
    };
    // SAFETY: Both pointers are valid for the call, which writes 16 bytes to the first.
    let found = unsafe { gethostuuid(&mut id, &wait) } == 0;
    (found && id != [0; 16]).then_some(id)
}

pub(super) struct Store {
    device: Device,
    machine: Option<[u8; 16]>,
    /// What this session wrote last.
    written: Option<Record>,
    device_path: PathBuf,
    /// What this Mac wrote about subscriptions. It belongs to the device ID.
    ledger_path: PathBuf,
    cache_path: PathBuf,
    cache: Cache,
    cache_dirty: bool,
}

impl Store {
    pub(super) fn open(
        profile: &Path,
        folder: Folder,
        machine: Option<[u8; 16]>,
    ) -> io::Result<Self> {
        let device_path = profile.join("icloud-device.json");
        let ledger_path = profile.join("icloud-subscriptions.json");
        let device: Option<Device> = profile_json::read(&device_path)?;
        if device.as_ref().is_some_and(|device| device.id.is_nil()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let (device, claim) = Device::claim(device, machine.as_ref());
        match claim {
            Claim::Unchanged => {}
            Claim::Save => profile_json::write(&device_path, &Some(&device))?,
            Claim::New => save_new(&device_path, &ledger_path, &device)?,
        }
        let cache_path = profile.join("icloud-received.json");
        let mut cache: Cache = profile_json::read(&cache_path).unwrap_or_default();
        if cache.folder.as_ref() != Some(&folder) || cache.records.len() > MAX_DOCUMENTS {
            cache = Cache {
                folder: Some(folder),
                ..Cache::default()
            };
        } else {
            let now = Utc::now();
            cache
                .records
                .retain(|id, record| *id == record.writer && record.valid(now));
        }
        Ok(Self {
            device,
            machine,
            written: None,
            device_path,
            ledger_path,
            cache_path,
            cache,
            cache_dirty: false,
        })
    }

    /// Leaves the ID to the other Mac that writes under it. Its totals stay in the list.
    fn renew(&mut self) -> io::Result<()> {
        let mut device = Device::new(self.machine.as_ref());
        device.replaced = self.device.replaced.clone();
        save_new(&self.device_path, &self.ledger_path, &device)?;
        self.device = device;
        self.written = None;
        Ok(())
    }

    /// The name this Mac writes under. Another Mac with the same one gives this Mac a new name.
    pub(super) fn writer(&self) -> String {
        self.device.id.simple().to_string()
    }

    pub(super) fn shelf<Permit, Active: Fn() -> Option<Permit>>(
        &self,
        active: Active,
    ) -> io::Result<Shelf<Active>> {
        let root = self.cache.folder.clone().expect("sync folder");
        let folder = root.open()?;
        Ok(Shelf {
            folder: subdirectory(&folder, "subscriptions")?,
            root,
            active,
        })
    }

    pub(super) fn sync<Permit>(
        &mut self,
        local: Option<&Usage>,
        now: DateTime<Utc>,
        active: impl Fn() -> Option<Permit>,
    ) -> io::Result<Summary> {
        if active().is_none() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let root = self.cache.folder.clone().expect("sync folder");
        let folder = root.open()?;
        let mut files = 0;
        let mut delayed = false;
        let mut ahead = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut present = BTreeSet::new();
        for entry in Dir::read_from(&folder)? {
            if active().is_none() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            let online = online_name(name);
            let name = online.unwrap_or(name);
            let Some(writer) = writer_from_name(name) else {
                continue;
            };
            present.insert(writer);
            if online.is_some() || online_only(&folder, name) {
                root.fetch(name);
                delayed = true;
                continue;
            }
            files += 1;
            if files > MAX_DOCUMENTS {
                return Err(io::Error::other("The sync folder has too many records."));
            }
            match read_record(&folder, name) {
                Ok(record) if record.writer == writer && record.valid(now) => {
                    delayed |= self.cache.records.get(&writer).is_some_and(|old| {
                        old.revision > record.revision
                            || (old.revision == record.revision && old != &record)
                    });
                    seen.insert(writer);
                    if self.device.saw(writer, record.revision) {
                        profile_json::write(&self.device_path, &Some(&self.device))?;
                    }
                    // Only another Mac can be ahead of what this one wrote since it started.
                    let mine = self.written.as_ref();
                    if writer == self.device.id && mine.is_some_and(|mine| preferred(&record, mine))
                    {
                        self.renew()?;
                    }
                    self.remember(record);
                }
                record => {
                    delayed = true;
                    if record.is_ok_and(|record| record.writer == writer && record.ahead(now)) {
                        ahead.insert(writer);
                    }
                }
            }
        }
        // A Mac whose file was deleted no longer counts. A recent one may still be in transfer.
        let known = self.cache.records.len();
        let device = self.device.id;
        self.cache.records.retain(|id, record| {
            *id == device
                || present.contains(id)
                || now.signed_duration_since(record.updated_at) < STALE
        });
        self.cache_dirty |= self.cache.records.len() != known;
        delayed |= self
            .cache
            .records
            .keys()
            .any(|id| *id != self.device.id && !seen.contains(id));

        if let Some(local) = local {
            self.publish(&folder, local, now, active)?;
        }
        if self.cache_dirty {
            profile_json::write(&self.cache_path, &self.cache)?;
            self.cache_dirty = false;
        }
        // This Mac replaces its own file, so only another one can stay ahead.
        ahead.remove(&self.device.id);
        Ok(Summary {
            ahead: ahead.len(),
            ..self.summary(local, now, delayed)
        })
    }

    fn remember(&mut self, record: Record) {
        if self
            .cache
            .records
            .get(&record.writer)
            .is_none_or(|old| preferred(&record, old))
            && (self.cache.records.contains_key(&record.writer)
                || self.cache.records.len() < MAX_DOCUMENTS)
        {
            self.cache.records.insert(record.writer, record);
            self.cache_dirty = true;
        }
    }

    fn publish<Permit>(
        &mut self,
        folder: &File,
        usage: &Usage,
        now: DateTime<Utc>,
        active: impl Fn() -> Option<Permit>,
    ) -> io::Result<()> {
        let previous = self.cache.records.get(&self.device.id);
        let name = format!("device-{}.json", self.device.id.simple());
        let on_disk = read_record(folder, &name)
            .ok()
            .filter(|record| record.writer == self.device.id && record.valid(now));
        // A file from the future is written again, because the clock was corrected since.
        let recent = |record: &Record, limit| {
            let age = now.signed_duration_since(record.updated_at);
            (Duration::zero()..limit).contains(&age)
        };
        if on_disk.as_ref().is_some_and(|record| {
            &record.usage == usage
                && recent(record, HEARTBEAT)
                && previous.is_none_or(|prior| !preferred(prior, record))
        }) {
            return Ok(());
        }
        // The next look at the folder after that minute writes the newest usage.
        if on_disk
            .as_ref()
            .is_some_and(|record| recent(record, WRITE_GAP))
        {
            return Ok(());
        }
        if active().is_none() || !usage.valid(now) {
            return Ok(());
        }
        let revision = previous
            .into_iter()
            .chain(on_disk.as_ref())
            .map(|record| record.revision)
            .fold(self.device.revision, u64::max)
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.device.revision = revision;
        profile_json::write(&self.device_path, &Some(&self.device))?;
        let record = Record {
            schema_version: SCHEMA,
            writer: self.device.id,
            revision,
            updated_at: now,
            usage: usage.clone(),
        };
        if write_record(folder, &name, &record, active)? {
            self.written = Some(record.clone());
            self.remember(record);
        }
        Ok(())
    }

    pub(super) fn summary(
        &self,
        local: Option<&Usage>,
        now: DateTime<Utc>,
        delayed: bool,
    ) -> Summary {
        let records = self
            .cache
            .records
            .values()
            .filter(|record| local.is_none() || record.writer != self.device.id)
            .filter(|record| !self.device.replaces(record.writer, record.revision));
        let mut summary = Summary {
            delayed,
            ..Summary::default()
        };
        for record in records {
            summary.add(&record.usage, now);
            summary.delayed |= now.signed_duration_since(record.updated_at) >= STALE;
        }
        if let Some(local) = local {
            summary.add(local, now);
        }
        summary
    }
}

/// Saves a new ID. The other file goes first, so that it can never belong to the new one.
fn save_new(device_path: &Path, ledger_path: &Path, device: &Device) -> io::Result<()> {
    match std::fs::remove_file(ledger_path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    profile_json::write(device_path, &Some(device))
}

fn preferred(candidate: &Record, existing: &Record) -> bool {
    let primary =
        (candidate.revision, candidate.updated_at).cmp(&(existing.revision, existing.updated_at));
    match primary {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal if candidate == existing => false,
        std::cmp::Ordering::Equal => {
            let digest =
                |record: &Record| Sha256::digest(serde_json::to_vec(record).unwrap_or_default());
            digest(candidate) > digest(existing)
        }
    }
}

/// The real name of a file that iCloud Drive renamed because it is only online.
fn online_name(name: &str) -> Option<&str> {
    name.strip_prefix('.')?.strip_suffix(".icloud")
}

/// Whether macOS 14 or later shows a file that is only online. Reading it would wait for the
/// download.
fn online_only(folder: &File, name: &str) -> bool {
    const SF_DATALESS: u32 = 0x4000_0000;
    at::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW)
        .is_ok_and(|file| file.st_flags & SF_DATALESS != 0)
}

fn writer_from_name(name: &str) -> Option<Uuid> {
    let basename = name.strip_prefix("device-")?.strip_suffix(".json")?;
    let (id, suffix) = basename.split_at_checked(32)?;
    if !suffix.is_empty() && !suffix.starts_with(' ') {
        return None;
    }
    Uuid::parse_str(id).ok()
}

fn read_record(folder: &File, name: &str) -> io::Result<Record> {
    let bytes = read_file(folder, name, FILE_LIMIT)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn read_file(folder: &File, name: &str, limit: u64) -> io::Result<Vec<u8>> {
    if online_only(folder, name) {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(at::openat(folder, name, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn write_record<Permit>(
    folder: &File,
    name: &str,
    record: &Record,
    active: impl Fn() -> Option<Permit>,
) -> io::Result<bool> {
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    write_file(folder, name, &bytes, active)
}

fn write_file<Permit>(
    folder: &File,
    name: &str,
    bytes: &[u8],
    active: impl Fn() -> Option<Permit>,
) -> io::Result<bool> {
    // Keep the caller's consent guard through creation and writing, and again through the rename.
    let Some(permit) = active() else {
        return Ok(false);
    };
    let temp = format!(".pending-{}", Uuid::new_v4().simple());
    let fd: OwnedFd = at::openat(
        folder,
        temp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    let result = (|| {
        let mut file = File::from(fd);
        file.write_all(bytes)?;
        drop(permit);
        file.sync_all()?;
        let Some(_permit) = active() else {
            return Ok(false);
        };
        at::renameat(folder, temp.as_str(), folder, name)?;
        Ok(true)
    })();
    if !matches!(result, Ok(true)) {
        let _ = at::unlinkat(folder, temp.as_str(), AtFlags::empty());
    }
    result
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Summary {
    pub(super) devices: usize,
    pub(super) delayed: bool,
    /// Macs whose newest totals don't count because one of the clocks is wrong.
    pub(super) ahead: usize,
    pub(super) periods: [Sum; 3],
}

impl Summary {
    fn add(&mut self, usage: &Usage, now: DateTime<Utc>) {
        self.devices += 1;
        for (index, total) in usage.totals.iter().enumerate() {
            if index == 2 || usage.expires[index].is_some_and(|end| now < end) {
                self.periods[index].add(total);
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Sum {
    pub(super) tokens: u128,
    pub(super) unpriced: u128,
    pub(super) cost: f64,
}

impl Sum {
    fn add(&mut self, totals: &Totals) {
        if let Some((tokens, unpriced)) = totals.counts() {
            self.tokens += tokens;
            if let Some(cost) = totals.estimated_usd {
                self.unpriced += unpriced;
                self.cost += cost;
            } else {
                self.unpriced += tokens;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn totals_expire_at_the_producers_day_and_month_boundaries() {
        let now = Utc::now();
        let month = now + Duration::days(10);
        let usage = Usage {
            expires: [Some(now), Some(month)],
            totals: [1, 2, 3].map(|n| Totals::new(n, 0.0, 0)),
        };
        let mut summary = Summary::default();
        summary.add(&usage, now - Duration::seconds(1));
        summary.add(&usage, now);
        summary.add(&usage, month);
        assert_eq!(summary.periods.map(|period| period.tokens), [1, 4, 9]);
    }

    #[test]
    fn a_deleted_record_stops_counting_once_it_is_stale() {
        let work = tempfile::tempdir().unwrap();
        let shared = work.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let folder = Folder::select(&shared).unwrap();
        let now = Utc::now();
        let open = |name: &str| {
            let profile = work.path().join(name);
            fs::create_dir_all(&profile).unwrap();
            Store::open(&profile, folder.clone(), None).unwrap()
        };
        let usage = |tokens| Usage {
            expires: [None, None],
            totals: [tokens; 3].map(|n| Totals::new(n, 0.0, 0)),
        };
        let active = || Some(());
        let mut retired = open("retired");
        retired.sync(Some(&usage(5)), now, active).unwrap();
        let mut current = open("current");
        let mut sync = |now| {
            let summary = current.sync(Some(&usage(2)), now, active).unwrap();
            (summary.devices, summary.periods[2].tokens)
        };
        assert_eq!(sync(now), (2, 7));

        let sync_folder = shared.join("Token Monitor Rust/sync-v1");
        let name = format!("device-{}.json", retired.device.id.simple());
        let offloaded = sync_folder.join(format!(".{name}.icloud"));
        let later = now + STALE;
        assert_eq!(sync(later), (2, 7), "an idle Mac still counts");
        fs::rename(sync_folder.join(&name), &offloaded).unwrap();
        assert_eq!(sync(later), (2, 7), "a file kept online still counts");
        assert_eq!(online_name(&format!(".{name}.icloud")), Some(&*name));
        assert_eq!(online_name(&name), None);
        fs::remove_file(offloaded).unwrap();
        assert_eq!(sync(now), (2, 7), "a recent file may be in transfer");
        assert_eq!(sync(later), (1, 2));
        let saved = open("current").cache.records;
        assert!(!saved.contains_key(&retired.device.id));
    }

    #[test]
    fn new_usage_reaches_the_folder_at_most_once_a_minute() {
        let work = tempfile::tempdir().unwrap();
        let shared = work.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let folder = Folder::select(&shared).unwrap();
        let mut store = Store::open(work.path(), folder, None).unwrap();
        let name = format!("device-{}.json", store.device.id.simple());
        let now = Utc::now();
        let mut written = |seconds, tokens| {
            let usage = Usage {
                expires: [None, None],
                totals: [tokens; 3].map(|n| Totals::new(n, 0.0, 0)),
            };
            let now = now + Duration::seconds(seconds);
            let shown = store.sync(Some(&usage), now, || Some(())).unwrap();
            assert_eq!(shown.periods[2].tokens, u128::from(tokens));
            let folder = store.cache.folder.as_ref().unwrap().open().unwrap();
            read_record(&folder, &name).unwrap().usage.totals[2].clone() == usage.totals[2]
        };
        assert!(written(0, 1), "the first usage is written at once");
        assert!(!written(10, 2));
        assert!(!written(59, 3));
        assert!(written(60, 3), "nothing is lost while it waits");
        assert!(!written(70, 4));
    }

    #[test]
    fn two_macs_share_one_list_of_subscriptions_until_consent_ends() {
        use crate::hub::subscriptions::{Document, Exchange, Refused};
        use crate::icloud_subscriptions::Subscriptions;

        let work = tempfile::tempdir().unwrap();
        let shared = work.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let folder = Folder::select(&shared).unwrap();
        let open = |name: &str| {
            let profile = work.path().join(name);
            fs::create_dir_all(&profile).unwrap();
            let store = Store::open(&profile, folder.clone(), None).unwrap();
            let list = Subscriptions::new(&profile, &store.writer());
            (store, list)
        };
        let (first, mut list) = open("first");
        let record = serde_json::json!({
            "id": "sub_1", "provider": "claude", "planName": "Pro", "amountMinor": 2000,
            "currency": "USD", "startDate": "2026-01-05",
        });
        fn ask(
            list: &mut Subscriptions,
            shelf: &impl icloud_subscriptions::Folder,
            edit: Option<(Vec<serde_json::Value>, String)>,
        ) -> Result<Document, Refused> {
            let (answer, answers) = std::sync::mpsc::channel();
            list.exchange(shelf, Exchange { edit, answer });
            answers.try_recv().unwrap()
        }
        let documents = shared.join("Token Monitor Rust/sync-v1/subscriptions");
        let save = || Some((vec![record.clone()], String::new()));
        let ended = first.shelf(|| None::<()>).unwrap();
        assert!(ask(&mut list, &ended, save()).is_err());
        assert_eq!(fs::read_dir(&documents).unwrap().count(), 0);

        let active = || Some(());
        let saved = ask(&mut list, &first.shelf(active).unwrap(), save()).unwrap();
        assert_eq!(fs::read_dir(&documents).unwrap().count(), 1);
        let (second, mut list) = open("second");
        assert_eq!(
            ask(&mut list, &second.shelf(active).unwrap(), None),
            Ok(saved)
        );
    }

    #[test]
    fn two_macs_with_one_device_id_do_not_replace_each_others_file() {
        let work = tempfile::tempdir().unwrap();
        let shared = work.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let folder = Folder::select(&shared).unwrap();
        let open = |name: &str, machine| {
            let profile = work.path().join(name);
            Store::open(&profile, folder.clone(), machine).unwrap()
        };
        let copy = |name: &str| {
            let (from, to) = (work.path().join("first"), work.path().join(name));
            fs::create_dir_all(&to).unwrap();
            for file in ["icloud-device.json", "icloud-received.json"] {
                fs::copy(from.join(file), to.join(file)).unwrap();
            }
            fs::write(to.join("icloud-subscriptions.json"), "{}").unwrap();
        };
        let usage = |tokens| Usage {
            expires: [None, None],
            totals: [tokens; 3].map(|n| Totals::new(n, 0.0, 0)),
        };
        let sync = |store: &mut Store, tokens, now| {
            let summary = store.sync(Some(&usage(tokens)), now, || Some(())).unwrap();
            (summary.devices, summary.periods[2].tokens)
        };
        let now = Utc::now();
        fs::create_dir(work.path().join("first")).unwrap();
        let mut first = open("first", Some([1; 16]));
        assert_eq!(sync(&mut first, 5, now), (1, 5));

        copy("copy");
        let mut second = open("copy", Some([2; 16]));
        assert_ne!(first.writer(), second.writer());
        assert!(!work.path().join("copy/icloud-subscriptions.json").exists());
        // The history of the first Mac came with the copy, until that Mac has something new.
        assert_eq!(sync(&mut second, 2, now), (1, 2));
        assert_eq!(sync(&mut first, 5, now), (2, 7));
        assert_eq!(sync(&mut second, 2, now), (1, 2));
        let mut second = open("copy", Some([2; 16]));
        assert_eq!(sync(&mut second, 2, now), (1, 2));

        // Two Macs whose copy is from an earlier version notice each other in the folder.
        copy("old");
        let old = Device {
            machine: None,
            ..first.device.clone()
        };
        profile_json::write(&work.path().join("old/icloud-device.json"), &Some(&old)).unwrap();
        let mut third = open("old", Some([3; 16]));
        assert_eq!(first.writer(), third.writer());
        let later = now + WRITE_GAP;
        assert_eq!(sync(&mut third, 1, later), (2, 3));
        assert_eq!(sync(&mut first, 6, later + WRITE_GAP), (3, 9));
        assert_ne!(first.writer(), third.writer());
        assert_eq!(sync(&mut third, 1, later + WRITE_GAP), (3, 9));
        assert_eq!(sync(&mut second, 2, later + WRITE_GAP), (3, 9));
        let kept = open("first", Some([1; 16]));
        assert_eq!(kept.writer(), first.writer());
    }

    #[test]
    fn a_mac_with_a_wrong_clock_is_counted_as_ignored() {
        let work = tempfile::tempdir().unwrap();
        let shared = work.path().join("shared");
        fs::create_dir(&shared).unwrap();
        let folder = Folder::select(&shared).unwrap();
        let open = |name: &str| {
            let profile = work.path().join(name);
            fs::create_dir(&profile).unwrap();
            Store::open(&profile, folder.clone(), None).unwrap()
        };
        let usage = Usage {
            expires: [None, None],
            totals: [1; 3].map(|n| Totals::new(n, 0.0, 0)),
        };
        let (mut fast, mut right) = (open("fast"), open("right"));
        let now = Utc::now();
        let mut sync = |minutes| {
            let clock = now + Duration::minutes(minutes);
            fast.sync(Some(&usage), clock, || Some(())).unwrap();
            let shown = right.sync(Some(&usage), now, || Some(())).unwrap();
            (shown.devices, shown.ahead, shown.delayed)
        };
        assert_eq!(sync(6), (1, 1, true));
        assert_eq!(sync(5), (2, 0, false));
    }

    #[test]
    fn equal_revision_conflicts_have_one_stable_winner() {
        let now = Utc::now();
        let initial = Record {
            schema_version: SCHEMA,
            writer: Uuid::new_v4(),
            revision: 3,
            updated_at: now,
            usage: Usage {
                expires: [None, None],
                totals: [1, 2, 3].map(|n| Totals::new(n, 0.0, 0)),
            },
        };
        let mut conflict = initial.clone();
        conflict.usage.totals[2] = Totals::new(8, 0.0, 0);
        assert_ne!(
            preferred(&initial, &conflict),
            preferred(&conflict, &initial)
        );
        conflict.revision = 4;
        assert!(preferred(&conflict, &initial));
        assert!(!preferred(&initial, &conflict));
    }

    #[test]
    fn a_selected_folder_cannot_be_redirected_through_a_link() {
        let work = tempfile::tempdir().unwrap();
        let original = work.path().join("original");
        let target = work.path().join("target");
        fs::create_dir(&original).unwrap();
        fs::create_dir(&target).unwrap();
        let folder = Folder::select(&original).unwrap();
        fs::rename(&original, work.path().join("old")).unwrap();
        std::os::unix::fs::symlink(&target, &original).unwrap();
        assert!(folder.open().is_err());
        assert!(!target.join("Token Monitor Rust").exists());
    }

    #[test]
    fn cancellation_leaves_no_shared_record_or_temporary_file() {
        let temp = tempfile::tempdir().unwrap();
        let folder = File::open(temp.path()).unwrap();
        let record = Record {
            schema_version: SCHEMA,
            writer: Uuid::new_v4(),
            revision: 1,
            updated_at: Utc::now(),
            usage: Usage {
                expires: [None, None],
                totals: [1, 2, 3].map(|n| Totals::new(n, 0.0, 0)),
            },
        };
        assert!(!write_record(&folder, "device.json", &record, || None::<()>).unwrap());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        let calls = std::cell::Cell::new(0);
        let active = || {
            let call = calls.replace(calls.get() + 1);
            (call == 0).then_some(())
        };
        assert!(!write_record(&folder, "device.json", &record, active).unwrap());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}
