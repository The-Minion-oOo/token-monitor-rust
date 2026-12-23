//! Local copies of one Linux home's databases and other home-only files.
//!
//! The scanner opens a copy instead of the original, so SQLite never creates a lock or
//! shared-memory file inside a distribution.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use super::reports::Reports;
use super::sources::{self, Source, is_database};
use super::{STAGING, safe_dir, safe_folders};
use crate::transcripts::{claims_claude_sessions, ordinary};
use crate::usage::Tool;

pub(super) const PREFIX: &str = "home-";
/// Marks a folder as a copy. It stays open while the copy is in use, which keeps another
/// collector from cleaning or reusing the folder.
const MARKER: &str = ".token-monitor-copy";
const COPY_ATTEMPTS: usize = 3;
const HOT_JOURNAL: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];

pub(super) struct Limits {
    /// For all tools in one home.
    pub bytes: u64,
    /// Files and folders looked at for each tool.
    pub entries: usize,
}

pub(super) const LIMITS: Limits = Limits {
    bytes: 1024 * 1024 * 1024,
    entries: 65_536,
};

/// The scan was cancelled or the distribution stopped, so its files can't be touched.
#[derive(Debug)]
pub(super) struct Halted;

pub(super) struct Guard<'a> {
    cancelled: &'a dyn Fn() -> bool,
    running: &'a dyn Fn() -> bool,
    checked: Cell<Instant>,
}

impl<'a> Guard<'a> {
    pub(super) fn new(cancelled: &'a dyn Fn() -> bool, running: &'a dyn Fn() -> bool) -> Self {
        Self {
            cancelled,
            running,
            checked: Cell::new(Instant::now()),
        }
    }

    /// Opening a file in a stopped distribution would start it again.
    pub(super) fn check(&self) -> Result<(), Halted> {
        if (self.cancelled)() || !(self.running)() {
            return Err(Halted);
        }
        self.checked.set(Instant::now());
        Ok(())
    }

    /// Between many small files, asks whether the distribution runs once a second.
    pub(super) fn tick(&self) -> Result<(), Halted> {
        if self.checked.get().elapsed() >= Duration::from_secs(1) {
            return self.check();
        }
        if (self.cancelled)() {
            return Err(Halted);
        }
        Ok(())
    }
}

type FileStamp = (u64, SystemTime);

#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    file: FileStamp,
    /// The SQLite header holds a change counter, and the WAL header a new salt after
    /// each reset. They catch a write that leaves the size and time unchanged.
    header: Vec<u8>,
    wal: Option<(FileStamp, Vec<u8>)>,
}

impl Stamp {
    /// Whether a copy taken between these stamps is one consistent database. Rows added
    /// to the same WAL are fine, because SQLite ignores a partly copied transaction.
    fn allows(&self, after: &Self) -> bool {
        (&self.file, &self.header) == (&after.file, &after.header)
            && match (&self.wal, &after.wal) {
                (None, _) => true,
                (Some(((old, _), header)), Some(((new, _), after))) => {
                    header == after && new >= old
                }
                (Some(_), None) => false,
            }
    }
}

struct Copied {
    target: PathBuf,
    stamp: Stamp,
}

enum Problem {
    /// A write is in progress. The last good copy stays in use until the next check.
    Busy,
    /// Not a database, or not readable.
    Unusable,
    Halted,
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::Interrupted => Self::Halted,
            // SQLite removed its WAL during the copy.
            io::ErrorKind::NotFound => Self::Busy,
            _ => Self::Unusable,
        }
    }
}

impl From<Halted> for Problem {
    fn from(_: Halted) -> Self {
        Self::Halted
    }
}

struct Found {
    path: PathBuf,
    target: PathBuf,
    file: FileStamp,
}

struct Wanted {
    path: PathBuf,
    target: PathBuf,
    /// Unset while a write is in progress.
    stamp: Option<Stamp>,
}

#[derive(Eq, PartialEq)]
enum Added {
    Nothing,
    Files,
    TooLarge,
}

/// The files a copy should hold, by the name Windows compares.
struct Plan {
    tools: Vec<Tool>,
    files: BTreeMap<String, Wanted>,
    left_out: Vec<Tool>,
    bytes: u64,
}

impl Plan {
    fn add(
        &mut self,
        home: &Path,
        sources: &[Source],
        entries: usize,
        guard: &Guard,
    ) -> Result<Added, Halted> {
        guard.check()?;
        let tool = sources[0].tool;
        let mut remaining = entries;
        let mut found = BTreeMap::new();
        for source in sources {
            collect(home, source, &mut remaining, guard, &mut found)?;
        }
        if remaining == 0 {
            self.left_out.push(tool);
            return Ok(Added::TooLarge);
        }
        if found.is_empty() {
            return Ok(Added::Nothing);
        }
        let size = found
            .values()
            .map(|found| found.file.0 + wal_size(&found.path))
            .fold(0, u64::saturating_add);
        if size > self.bytes {
            self.left_out.push(tool);
            return Ok(Added::TooLarge);
        }
        self.bytes -= size;
        self.tools.push(tool);
        for (key, Found { path, target, file }) in found {
            let stamp = if is_database(&path) {
                match database_stamp(&path) {
                    Ok(stamp) => Some(stamp),
                    Err(Problem::Busy) => None,
                    Err(_) => {
                        guard.check()?;
                        continue;
                    }
                }
            } else {
                Some(Stamp {
                    file,
                    header: Vec::new(),
                    wal: None,
                })
            };
            let wanted = Wanted {
                path,
                target,
                stamp,
            };
            self.files.insert(key, wanted);
        }
        Ok(Added::Files)
    }

    fn opencode(&self) -> impl Iterator<Item = (&String, &Wanted)> {
        self.files
            .iter()
            .filter(|(_, file)| opencode_database(&file.target))
    }

    fn drop_opencode(&mut self) {
        self.tools.retain(|&tool| tool != Tool::OpenCode);
        self.files
            .retain(|_, file| !file.target.starts_with(OPENCODE));
        self.left_out.push(Tool::OpenCode);
    }
}

const OPENCODE: &str = ".local/share/opencode";

fn opencode_database(target: &Path) -> bool {
    target.starts_with(OPENCODE) && is_database(target)
}

/// One finished copy. It is never edited while a scan can read it.
pub(super) struct Snapshot {
    pub id: u64,
    pub tools: Vec<Tool>,
    slot: Slot,
}

impl Snapshot {
    pub(super) fn path(&self) -> &Path {
        &self.slot.folder
    }

    pub(super) fn clients(&self) -> String {
        let clients: Vec<_> = self
            .tools
            .iter()
            .map(|&tool| sources::scanner_clients(tool))
            .collect();
        clients.join(",")
    }

    fn matches(&self, plan: &Plan) -> bool {
        self.tools == plan.tools
            && self
                .slot
                .files
                .keys()
                .all(|key| plan.files.contains_key(key))
            && plan.files.iter().all(|(key, wanted)| {
                wanted
                    .stamp
                    .as_ref()
                    .is_none_or(|stamp| self.slot.holds(key, stamp))
            })
    }
}

/// The copies for one Linux home. Two folders take turns, so the scanner sees the same
/// paths again and can keep what it already parsed.
pub(super) struct Home {
    pub path: PathBuf,
    pub current: Option<Arc<Snapshot>>,
    pub reports: Arc<Reports>,
    /// Tools with too much data to copy.
    pub left_out: Vec<Tool>,
    previous: Option<Arc<Snapshot>>,
    spare: Option<Slot>,
    /// Whether an OpenCode database lists sessions that Claude Code also saved.
    claims: BTreeMap<String, (Stamp, bool)>,
}

impl Home {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            current: None,
            reports: Arc::default(),
            left_out: Vec::new(),
            previous: None,
            spare: None,
            claims: BTreeMap::new(),
        }
    }

    pub(super) fn copies(&self, tool: Tool) -> bool {
        self.current
            .as_ref()
            .is_some_and(|copy| copy.tools.contains(&tool))
    }

    /// Copies what changed since the last call.
    pub(super) fn refresh(
        &mut self,
        cache: &Path,
        limits: &Limits,
        guard: &Guard,
    ) -> Result<(), Halted> {
        let mut plan = Plan {
            tools: Vec::new(),
            files: BTreeMap::new(),
            left_out: Vec::new(),
            bytes: limits.bytes,
        };
        let all = sources::all();
        let (others, claude) = all.split_at(all.partition_point(|row| row.tool != Tool::Claude));
        for group in others.chunk_by(|a, b| a.tool == b.tool) {
            plan.add(&self.path, group, limits.entries, guard)?;
        }
        // The scanner drops Claude Code's copy of a session that OpenCode ran, but only
        // when it reads both in one scan.
        let claimed = self.claimed(cache, &plan, guard)?;
        let mut desktop = BTreeMap::new();
        let mut entries = limits.entries;
        guard.check()?;
        for source in claude.iter().filter(|source| !source.claude_code) {
            collect(&self.path, source, &mut entries, guard, &mut desktop)?;
        }
        if claimed || !desktop.is_empty() {
            let added = plan.add(&self.path, claude, limits.entries, guard)?;
            if added == Added::TooLarge && claimed {
                // Claude Code's logs are then read in place, and already include them.
                plan.drop_opencode();
                if desktop.is_empty() {
                    plan.left_out.retain(|&tool| tool != Tool::Claude);
                }
            }
        }
        if plan.files.is_empty() {
            self.current = None;
        } else if !self
            .current
            .as_ref()
            .is_some_and(|copy| copy.matches(&plan))
        {
            self.fill(cache, &plan, guard)?;
            self.publish(plan.tools);
        }
        self.left_out = plan.left_out;
        Ok(())
    }

    fn publish(&mut self, tools: Vec<Tool>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let same = |slot: &Slot| {
            self.current.as_ref().is_some_and(|copy| {
                copy.tools == tools
                    && copy.slot.files.len() == slot.files.len()
                    && slot
                        .files
                        .iter()
                        .all(|(key, file)| copy.slot.holds(key, &file.stamp))
            })
        };
        // A busy file can leave the new copy equal to the old one.
        if let Some(slot) = self.spare.take_if(|slot| !same(slot)) {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let copy = Snapshot { id, tools, slot };
            self.previous = self.current.replace(Arc::new(copy));
        }
    }

    /// Brings the unused folder up to date. An interrupted copy continues next time.
    fn fill(&mut self, cache: &Path, plan: &Plan, guard: &Guard) -> Result<(), Halted> {
        if self.spare.is_none() {
            self.spare = self
                .previous
                .take()
                .and_then(|copy| Arc::try_unwrap(copy).ok())
                .map(|copy| copy.slot);
        }
        for _ in 0..2 {
            if self.spare.is_none() {
                self.spare = Slot::claim(cache, &self.path);
            }
            let Some(slot) = &mut self.spare else {
                return Ok(());
            };
            if slot.fill(plan, self.current.as_deref(), guard)? {
                return Ok(());
            }
            // Something still has an old file open, so use another folder.
            self.spare = None;
        }
        Ok(())
    }

    fn claimed(&mut self, cache: &Path, plan: &Plan, guard: &Guard) -> Result<bool, Halted> {
        let known = |claims: &BTreeMap<String, (Stamp, bool)>, key: &str, stamp: &Stamp| {
            claims
                .get(key)
                .filter(|(old, _)| old == stamp)
                .map(|(_, claimed)| *claimed)
        };
        let answers: Option<Vec<_>> = plan
            .opencode()
            .map(|(key, file)| known(&self.claims, key, file.stamp.as_ref()?))
            .collect();
        if let Some(answers) = answers {
            return Ok(answers.contains(&true));
        }
        self.fill(cache, plan, guard)?;
        let mut claimed = false;
        let mut claims = BTreeMap::new();
        let copied = self.spare.iter().flat_map(|slot| {
            slot.files
                .iter()
                .filter(|(_, file)| opencode_database(&file.target))
                .map(|(key, file)| (key, slot.folder.join(&file.target), &file.stamp))
        });
        for (key, path, stamp) in copied {
            let answer = known(&self.claims, key, stamp)
                .unwrap_or_else(|| claims_claude_sessions(&path, guard.cancelled));
            if (guard.cancelled)() {
                return Err(Halted);
            }
            claimed |= answer;
            claims.insert(key.clone(), (stamp.clone(), answer));
        }
        self.claims = claims;
        Ok(claimed)
    }
}

/// A folder in the staging area and the files copied to it.
struct Slot {
    folder: PathBuf,
    files: BTreeMap<String, Copied>,
    marker: Option<File>,
}

impl Slot {
    fn claim(cache: &Path, home: &Path) -> Option<Self> {
        let parent = cache.join(STAGING);
        fs::create_dir_all(&parent).ok()?;
        if !safe_dir(&parent) {
            return None;
        }
        let mut hash = DefaultHasher::new();
        home.hash(&mut hash);
        let name = hash.finish();
        (0..8).find_map(|index| {
            let folder = parent.join(format!("{PREFIX}{name:016x}-{index}"));
            // Only an empty folder can be replaced without its marker.
            let _ = fs::remove_dir(&folder);
            let new = fs::create_dir(&folder).is_ok();
            let mut slot = Self::open(folder, new)?;
            slot.clear().then_some(slot)
        })
    }

    fn open(folder: PathBuf, new: bool) -> Option<Self> {
        let path = folder.join(MARKER);
        if !new {
            let meta = fs::symlink_metadata(&path).ok()?;
            if !safe_dir(&folder) || !meta.is_file() || !ordinary(&meta) || meta.len() != 0 {
                return None;
            }
        }
        let marker = OpenOptions::new()
            .write(true)
            .create_new(new)
            .share_mode(0)
            .open(path)
            .ok()?;
        Some(Self {
            folder,
            files: BTreeMap::new(),
            marker: Some(marker),
        })
    }

    /// Removes everything but the marker.
    fn clear(&mut self) -> bool {
        self.files.clear();
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return false;
        };
        entries.fold(true, |cleared, entry| {
            let Ok(entry) = entry else {
                return false;
            };
            let removed = if entry.file_name() == MARKER {
                Ok(())
            } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                fs::remove_dir_all(entry.path())
            } else {
                fs::remove_file(entry.path())
            };
            cleared && removed.is_ok()
        })
    }

    fn holds(&self, key: &str, stamp: &Stamp) -> bool {
        self.files
            .get(key)
            .is_some_and(|file| file.stamp == *stamp && self.folder.join(&file.target).is_file())
    }

    /// Returns false when an old file couldn't be removed.
    fn remove(&mut self, key: &str) -> bool {
        self.files.remove(key).is_none_or(|file| {
            let path = self.folder.join(file.target);
            let suffixes: &[&str] = if is_database(&path) {
                &["", "-wal", "-shm", "-journal"]
            } else {
                &[""]
            };
            suffixes.iter().all(|suffix| gone(&sidecar(&path, suffix)))
        })
    }

    fn fill(
        &mut self,
        plan: &Plan,
        current: Option<&Snapshot>,
        guard: &Guard,
    ) -> Result<bool, Halted> {
        let stale: Vec<_> = self
            .files
            .keys()
            .filter(|key| !plan.files.contains_key(*key))
            .cloned()
            .collect();
        if !stale.iter().all(|key| self.remove(key)) {
            return Ok(false);
        }
        for (key, wanted) in &plan.files {
            guard.tick()?;
            let old = current.and_then(|copy| {
                let file = copy.slot.files.get(key)?;
                Some((copy.path().join(&file.target), &file.stamp))
            });
            // A busy database keeps the copy that is in use now.
            let stamp = wanted.stamp.as_ref().or(old.as_ref().map(|old| old.1));
            if stamp.is_some_and(|stamp| self.holds(key, stamp)) {
                continue;
            }
            if !self.remove(key) {
                return Ok(false);
            }
            let target = self.folder.join(&wanted.target);
            if target
                .parent()
                .is_none_or(|parent| fs::create_dir_all(parent).is_err())
            {
                continue;
            }
            let link = || {
                let (path, stamp) = old.as_ref()?;
                link(path, &target, stamp).ok()
            };
            let copied = match &wanted.stamp {
                Some(stamp) if old.as_ref().is_none_or(|old| old.1 != stamp) => {
                    match copy_wanted(wanted, stamp, &target, guard) {
                        Ok(stamp) => Some(stamp),
                        Err(Problem::Halted) => return Err(Halted),
                        // The last good copy stays in use, for example on a full disk.
                        Err(_) => {
                            guard.check()?;
                            link()
                        }
                    }
                }
                _ => link(),
            };
            if let Some(stamp) = copied {
                let target = wanted.target.clone();
                self.files.insert(key.clone(), Copied { target, stamp });
            }
        }
        Ok(true)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // The marker goes last, so a later run tries again if anything is still open.
        if self.clear() {
            self.marker = None;
            let _ = fs::remove_file(self.folder.join(MARKER));
            let _ = fs::remove_dir(&self.folder);
        }
    }
}

/// Removes a copy that an earlier run left behind, unless it is in use.
pub(super) fn clean(folder: PathBuf) {
    drop(Slot::open(folder, false));
}

/// Removes the numbered folders that earlier versions used for Hermes exports.
pub(super) fn clean_numbered(folder: &Path) {
    for index in 0..8 {
        let slot = folder.join(index.to_string());
        if safe_dir(&slot) {
            for suffix in ["", "-journal", "-wal", "-shm"] {
                let _ = fs::remove_file(slot.join(format!("state.db{suffix}")));
            }
            let _ = fs::remove_dir(&slot);
        }
    }
    let _ = fs::remove_dir(folder);
}

fn collect(
    home: &Path,
    source: &Source,
    entries: &mut usize,
    guard: &Guard,
    found: &mut BTreeMap<String, Found>,
) -> Result<(), Halted> {
    let mut folders = safe_folders(home, &source.root, entries);
    while let Some(folder) = folders.pop() {
        let Ok(listed) = fs::read_dir(home.join(&folder)) else {
            guard.check()?;
            continue;
        };
        for entry in listed {
            guard.tick()?;
            if *entries == 0 {
                return Ok(());
            }
            *entries -= 1;
            let Some((entry, meta)) = entry.ok().and_then(|entry| {
                let meta = entry.metadata().ok()?;
                ordinary(&meta).then_some((entry, meta))
            }) else {
                continue;
            };
            let below = folder.join(entry.file_name());
            if meta.is_dir() {
                if source.dedicated {
                    folders.push(below);
                }
            } else if meta.is_file()
                && (source.matches)(&below)
                && let Ok(modified) = meta.modified()
            {
                let target = match source.target {
                    Some(target) => {
                        let rest = below.strip_prefix(&source.root).unwrap_or(&below);
                        Path::new(target).join(rest)
                    }
                    None => below,
                };
                // Windows folders ignore case, and an earlier source comes first.
                let key = target.to_string_lossy().replace('\\', "/").to_lowercase();
                found.entry(key).or_insert(Found {
                    path: entry.path(),
                    target,
                    file: (meta.len(), modified),
                });
            }
        }
    }
    Ok(())
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

fn gone(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

fn wal_size(path: &Path) -> u64 {
    if !is_database(path) {
        return 0;
    }
    fs::symlink_metadata(sidecar(path, "-wal")).map_or(0, |meta| meta.len())
}

/// Reads a file's size, time and first bytes, or `None` when it doesn't exist.
fn read_stamp(path: &Path, header: u64) -> Result<Option<(FileStamp, Vec<u8>)>, Problem> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && ordinary(&meta) => (),
        Ok(_) => return Err(Problem::Unusable),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    let mut bytes = Vec::new();
    file.take(header).read_to_end(&mut bytes)?;
    Ok(Some(((meta.len(), meta.modified()?), bytes)))
}

fn database_stamp(path: &Path) -> Result<Stamp, Problem> {
    let journal = read_stamp(&sidecar(path, "-journal"), 8)?;
    if journal.is_some_and(|(_, header)| header == HOT_JOURNAL) {
        // Part of a transaction is still in the journal.
        return Err(Problem::Busy);
    }
    let (file, header) = read_stamp(path, 100)?.ok_or(Problem::Unusable)?;
    if header.len() != 100 || !header.starts_with(b"SQLite format 3\0") {
        return Err(Problem::Unusable);
    }
    let wal = read_stamp(&sidecar(path, "-wal"), 32)?.filter(|((len, _), _)| *len > 0);
    Ok(Stamp { file, header, wal })
}

fn copy_wanted(
    wanted: &Wanted,
    stamp: &Stamp,
    target: &Path,
    guard: &Guard,
) -> Result<Stamp, Problem> {
    if !is_database(&wanted.path) {
        copy(&wanted.path, target, stamp.file, guard)?;
        return Ok(stamp.clone());
    }
    let mut result = Err(Problem::Busy);
    for _ in 0..COPY_ATTEMPTS {
        guard.check()?;
        result = copy_database(&wanted.path, target, guard);
        if result.is_err() {
            // A WAL left beside another copy of the database would be applied to it.
            if !(gone(target) && gone(&sidecar(target, "-wal"))) {
                return Err(Problem::Unusable);
            }
        }
        if !matches!(result, Err(Problem::Busy)) {
            break;
        }
    }
    result
}

/// Copies the database before its WAL, which then holds every page a checkpoint could
/// have moved in between.
fn copy_database(source: &Path, target: &Path, guard: &Guard) -> Result<Stamp, Problem> {
    let before = database_stamp(source)?;
    copy(source, target, before.file, guard)?;
    if let Some((wal, _)) = before.wal {
        copy(
            &sidecar(source, "-wal"),
            &sidecar(target, "-wal"),
            wal,
            guard,
        )?;
    }
    if before.allows(&database_stamp(source)?) {
        Ok(before)
    } else {
        Err(Problem::Busy)
    }
}

/// Copies the part of a file that `stamp` covers, since a busy file can keep growing.
fn copy(
    source: &Path,
    target: &Path,
    (size, modified): FileStamp,
    guard: &Guard,
) -> io::Result<()> {
    let mut input = File::open(source)?.take(size);
    let mut output = File::create_new(target)?;
    let mut buffer = vec![0; 256 * 1024];
    let result = loop {
        if (guard.cancelled)() {
            break Err(io::ErrorKind::Interrupted.into());
        }
        match input.read(&mut buffer) {
            // The scanner falls back to a file's time when a record has none.
            Ok(0) => break output.set_modified(modified),
            Ok(read) => {
                if let Err(error) = output.write_all(&buffer[..read]) {
                    break Err(error);
                }
            }
            Err(error) => break Err(error),
        }
    };
    drop(output);
    if result.is_err() {
        let _ = fs::remove_file(target);
    }
    result
}

/// Reuses an earlier copy, including the WAL it was taken with.
fn link(source: &Path, target: &Path, stamp: &Stamp) -> io::Result<Stamp> {
    let one = |source: &Path, target: &Path| {
        fs::hard_link(source, target).or_else(|_| fs::copy(source, target).map(|_| ()))
    };
    one(source, target)?;
    if stamp.wal.is_some()
        && let Err(error) = one(&sidecar(source, "-wal"), &sidecar(target, "-wal"))
    {
        let _ = fs::remove_file(target);
        return Err(error);
    }
    Ok(stamp.clone())
}
