//! Metadata-only checks for Windows sources that may miss a native notification.

use super::{source_paths::relevant_change, title_name, watch_shm};
use crate::platform::{FileStamp, local_directory, open_ordinary, ordinary};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, Metadata, ReadDir};
use std::io;
#[cfg(not(windows))]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WAL_INTERVAL: Duration = Duration::from_secs(1);
const DISCOVERY_INTERVAL: Duration = Duration::from_secs(30);
const FAILED_INTERVAL: Duration = Duration::from_secs(2);
const SLICE: Duration = Duration::from_millis(8);
const YIELD: Duration = Duration::from_millis(16);
const BATCH: usize = 128;
const ENTRY_LIMIT: usize = 20_000;
const WAL_LIMIT: usize = 1_024;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Root {
    pub path: PathBuf,
    scope: Scope,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Scope {
    Tree,
    Direct,
    Titles,
}

impl Root {
    pub(super) fn tree(path: PathBuf) -> Self {
        Self {
            path,
            scope: Scope::Tree,
        }
    }

    pub(super) fn direct(path: PathBuf) -> Self {
        Self {
            path,
            scope: Scope::Direct,
        }
    }

    pub(super) fn titles(path: PathBuf) -> Self {
        Self {
            path,
            scope: Scope::Titles,
        }
    }

    fn includes(&self, path: &Path) -> bool {
        if self.scope == Scope::Titles {
            return path.parent() == Some(&self.path) && title_name(path);
        }
        relevant_change(&self.path, path)
    }
}

type FileMark = (u64, u64, u64);
type Files = BTreeMap<PathBuf, FileMark>;

#[derive(Clone, Copy)]
enum Purpose {
    Wal,
    Usage,
}

pub(super) fn is_wal(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with("-wal"))
}

pub(super) fn database_wal(path: &Path) -> Option<PathBuf> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(extension.as_str(), "db" | "sqlite" | "sqlite3" | "vscdb") {
        return None;
    }
    Some(append_wal(path))
}

pub(super) fn append_wal(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push("-wal");
    name.into()
}

#[derive(Default)]
pub(super) struct NativeWals(BTreeSet<PathBuf>);

impl NativeWals {
    /// A reader can create a zero-byte WAL and remove it when it closes.
    pub(super) fn keep(&mut self, path: &Path, removal: bool) -> bool {
        if !is_wal(path) {
            return true;
        }
        if removal {
            return !self.0.remove(path);
        }
        let empty = path
            .parent()
            .is_some_and(|parent| local_directory(parent) == Some(true))
            && fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_file() && ordinary(&meta) && meta.len() == 0);
        if empty {
            if self.0.len() < WAL_LIMIT {
                self.0.insert(path.to_path_buf());
            }
        } else {
            self.0.remove(path);
        }
        !empty
    }
}

fn file_mark(meta: &Metadata) -> FileMark {
    #[cfg(windows)]
    let changes = (meta.creation_time(), meta.last_write_time());
    #[cfg(not(windows))]
    let changes = (
        meta.ino(),
        meta.ctime_nsec() as u64 ^ (meta.ctime() as u64) << 30,
    );
    (changes.0, changes.1, meta.len())
}

struct Listing {
    root: usize,
    entries: ReadDir,
}

struct Walk {
    purpose: Purpose,
    roots: Vec<Root>,
    queue: VecDeque<(usize, PathBuf)>,
    listing: Option<Listing>,
    files: Files,
    observed: usize,
    incomplete: bool,
}

impl Walk {
    fn new(roots: &[Root], purpose: Purpose) -> Self {
        let roots = roots.to_vec();
        Self {
            purpose,
            queue: roots
                .iter()
                .enumerate()
                .map(|(index, root)| (index, root.path.clone()))
                .collect(),
            roots,
            listing: None,
            files: Files::new(),
            observed: 0,
            incomplete: false,
        }
    }

    fn advance(&mut self) -> bool {
        let until = Instant::now() + SLICE;
        for _ in 0..BATCH {
            if self.observed >= ENTRY_LIMIT {
                self.incomplete = true;
                return true;
            }
            if let Some(listing) = &mut self.listing {
                match listing.entries.next() {
                    Some(Ok(item)) => {
                        let root = listing.root;
                        let path = item.path();
                        self.observed += 1;
                        match item.file_type() {
                            Ok(kind) if kind.is_dir() && self.roots[root].scope == Scope::Tree => {
                                self.queue.push_back((root, path));
                            }
                            Ok(kind) if kind.is_file() && self.includes(root, &path) => {
                                match item.metadata() {
                                    Ok(meta) if ordinary(&meta) => {
                                        self.files.insert(path, file_mark(&meta));
                                    }
                                    Err(error) if error.kind() != io::ErrorKind::NotFound => {
                                        self.incomplete = true;
                                    }
                                    _ => {}
                                }
                            }
                            Err(_) => self.incomplete = true,
                            _ => {}
                        }
                    }
                    Some(Err(_)) => {
                        self.observed += 1;
                        self.incomplete = true;
                    }
                    None => self.listing = None,
                }
            } else if let Some((index, path)) = self.queue.pop_front() {
                self.observed += 1;
                match local_directory(&path) {
                    Some(true) => match path.read_dir() {
                        Ok(entries) => {
                            self.listing = Some(Listing {
                                root: index,
                                entries,
                            })
                        }
                        Err(_) => self.incomplete = true,
                    },
                    Some(false) => {}
                    None if path == self.roots[index].path && self.includes(index, &path) => {
                        self.record(path);
                    }
                    None => self.incomplete = true,
                }
            } else {
                return true;
            }
            if Instant::now() >= until {
                break;
            }
        }
        false
    }

    fn includes(&self, root: usize, path: &Path) -> bool {
        match self.purpose {
            Purpose::Wal => is_wal(path) && self.roots[root].includes(path),
            Purpose::Usage => !watch_shm(path) && self.roots[root].includes(path),
        }
    }

    fn record(&mut self, path: PathBuf) {
        let Some(parent) = path.parent() else { return };
        match local_directory(parent) {
            Some(true) => {}
            Some(false) => return,
            None => {
                self.incomplete = true;
                return;
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && ordinary(&meta) => {
                self.files.insert(path, file_mark(&meta));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => self.incomplete = true,
            _ => {}
        }
    }
}

struct Survey {
    roots: Vec<Root>,
    walk: Option<Walk>,
    due: Instant,
    interval: Duration,
    purpose: Purpose,
}

impl Survey {
    fn new(now: Instant, interval: Duration, purpose: Purpose) -> Self {
        Self {
            roots: Vec::new(),
            walk: None,
            due: now,
            interval,
            purpose,
        }
    }

    fn configure(&mut self, mut roots: Vec<Root>, now: Instant) -> bool {
        roots.sort_unstable();
        roots.dedup();
        if roots == self.roots {
            return false;
        }
        self.roots = roots;
        self.walk = None;
        self.due = now;
        true
    }

    fn next(&self) -> Option<Instant> {
        (!self.roots.is_empty()).then_some(self.due)
    }

    fn poll(&mut self, now: Instant) -> Option<Walk> {
        if now < self.next()? {
            return None;
        }
        let walk = self
            .walk
            .get_or_insert_with(|| Walk::new(&self.roots, self.purpose));
        if walk.advance() {
            let interval = if walk.observed >= ENTRY_LIMIT {
                self.interval.max(DISCOVERY_INTERVAL)
            } else {
                self.interval
            };
            self.due = Instant::now() + interval;
            self.walk.take()
        } else {
            self.due = Instant::now() + YIELD;
            None
        }
    }
}

/// Runs beside the collector so a long history read can see a pending Live update.
struct PollRoots {
    failed: Vec<Root>,
    rediscover: bool,
}

pub(super) struct PollWorker {
    sender: Option<Sender<PollRoots>>,
    thread: Option<JoinHandle<()>>,
    failed: Vec<Root>,
    ready: Arc<AtomicBool>,
}

impl PollWorker {
    pub(super) fn start(
        wal_roots: Vec<Root>,
        stopped: Arc<AtomicBool>,
        changed: impl Fn(&[PathBuf]) + Send + 'static,
    ) -> Self {
        let (sender, receiver) = mpsc::channel::<PollRoots>();
        let ready = Arc::new(AtomicBool::new(false));
        let worker_ready = Arc::clone(&ready);
        let thread = thread::spawn(move || {
            let now = Instant::now();
            let mut poller = Poller::new(now);
            poller.configure(&wal_roots, Vec::new(), now);
            while !stopped.load(Ordering::Relaxed) {
                let now = Instant::now();
                let wait = poller.next().map_or(WAL_INTERVAL, |due| {
                    due.saturating_duration_since(now).min(WAL_INTERVAL)
                });
                let request = receiver.recv_timeout(wait);
                let now = Instant::now();
                if stopped.load(Ordering::Relaxed) {
                    break;
                }
                match request {
                    Ok(PollRoots { failed, rediscover }) => {
                        let recovered = poller
                            .fallback
                            .roots
                            .iter()
                            .any(|root| failed.binary_search(root).is_err());
                        poller.configure(&wal_roots, failed, now);
                        if rediscover {
                            poller.rediscover(now);
                        }
                        if recovered {
                            // Cover the handoff from the last snapshot to the new subscription.
                            changed(&[]);
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                let changes = poller.poll(now);
                worker_ready.store(poller.covers_failed(), Ordering::Relaxed);
                if !stopped.load(Ordering::Relaxed) && !changes.is_empty() {
                    changed(&changes);
                }
            }
        });
        Self {
            sender: Some(sender),
            thread: Some(thread),
            failed: Vec::new(),
            ready,
        }
    }

    pub(super) fn update(&mut self, mut failed: Vec<Root>, rediscover: bool) -> bool {
        failed.sort_unstable();
        failed.dedup();
        let changed = failed != self.failed;
        if changed || rediscover {
            self.failed.clone_from(&failed);
            if self
                .sender
                .as_ref()
                .expect("poll worker is open")
                .send(PollRoots { failed, rediscover })
                .is_err()
            {
                return false;
            }
        }
        !changed && self.ready.load(Ordering::Relaxed)
    }
}

impl Drop for PollWorker {
    fn drop(&mut self) {
        // Closing the channel also wakes the worker while it is waiting on its next deadline.
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Poller {
    discovery: Survey,
    fallback: Survey,
    files: Files,
    // The outer option is absent before a newly tracked path has been probed.
    wal: BTreeMap<PathBuf, Option<Option<FileStamp>>>,
    direct: Vec<PathBuf>,
    next_wal: Option<Instant>,
    cursor: Option<PathBuf>,
    fallback_ready: bool,
    discovery_ready: bool,
    unreadable_wal: bool,
    sweep_unreadable: bool,
}

impl Poller {
    fn new(now: Instant) -> Self {
        Self {
            discovery: Survey::new(now, DISCOVERY_INTERVAL, Purpose::Wal),
            fallback: Survey::new(now, FAILED_INTERVAL, Purpose::Usage),
            files: Files::new(),
            wal: BTreeMap::new(),
            direct: Vec::new(),
            next_wal: None,
            cursor: None,
            fallback_ready: false,
            discovery_ready: false,
            unreadable_wal: false,
            sweep_unreadable: false,
        }
    }

    fn configure(&mut self, wal_roots: &[Root], failed: Vec<Root>, now: Instant) {
        let (mut direct, mut discovery) = (Vec::new(), Vec::new());
        for root in wal_roots {
            if is_wal(&root.path) {
                direct.push(root.path.clone());
            } else if let Some(path) = database_wal(&root.path) {
                direct.push(path);
            } else {
                discovery.push(root.clone());
            }
        }
        direct.sort_unstable();
        direct.dedup();
        direct.truncate(WAL_LIMIT);
        if direct != self.direct {
            self.wal.retain(|path, _| {
                self.direct.binary_search(path).is_err() || direct.binary_search(path).is_ok()
            });
            for path in &direct {
                self.wal.entry(path.clone()).or_insert(None);
            }
            let mut remaining = WAL_LIMIT - direct.len();
            self.wal.retain(|path, _| {
                direct.binary_search(path).is_ok()
                    || match remaining.checked_sub(1) {
                        Some(left) => {
                            remaining = left;
                            true
                        }
                        None => false,
                    }
            });
            self.direct = direct;
            self.next_wal = (!self.wal.is_empty()).then_some(now);
        }
        self.discovery.configure(discovery, now);
        if self.fallback.configure(failed, now) {
            self.files.retain(|path, _| {
                self.fallback
                    .roots
                    .iter()
                    .any(|root| path.starts_with(&root.path))
            });
            self.fallback_ready = false;
        }
    }

    fn rediscover(&mut self, now: Instant) {
        self.discovery.due = self.discovery.due.min(now);
    }

    fn next(&self) -> Option<Instant> {
        [self.discovery.next(), self.fallback.next(), self.next_wal]
            .into_iter()
            .flatten()
            .min()
    }

    fn poll(&mut self, now: Instant) -> Vec<PathBuf> {
        let mut changes = Vec::new();
        if let Some(discovered) = self.discovery.poll(now) {
            if !discovered.incomplete {
                // The short probes still see a removed WAL before the next inventory drops it.
                self.wal.retain(|path, stamp| {
                    self.direct.binary_search(path).is_ok()
                        || discovered.files.contains_key(path)
                        || stamp.flatten().is_some()
                });
            }
            for path in discovered.files.into_keys() {
                if self.wal.len() >= WAL_LIMIT {
                    break;
                }
                if let std::collections::btree_map::Entry::Vacant(entry) = self.wal.entry(path) {
                    entry.insert(self.discovery_ready.then_some(None));
                }
            }
            self.discovery_ready = true;
            if !self.wal.is_empty() {
                self.next_wal.get_or_insert(now + WAL_INTERVAL);
            }
        }
        if let Some(walk) = self.fallback.poll(now) {
            let mut covered = !walk.incomplete;
            if covered {
                changes.extend(
                    self.files
                        .keys()
                        .filter(|path| !walk.files.contains_key(*path))
                        .cloned(),
                );
                self.files.retain(|path, _| walk.files.contains_key(path));
            }
            for (path, mark) in walk.files {
                if is_wal(&path) {
                    if self.wal.len() < WAL_LIMIT || self.wal.contains_key(&path) {
                        self.wal.entry(path).or_insert(Some(None));
                        self.next_wal.get_or_insert(now);
                        continue;
                    }
                    // Keep coarse metadata for overflow, and let Smart reconcile it.
                    covered = false;
                }
                if self.files.get(&path) != Some(&mark)
                    && (self.files.contains_key(&path) || self.files.len() < ENTRY_LIMIT)
                {
                    changes.push(path.clone());
                    self.files.insert(path, mark);
                }
            }
            self.fallback_ready = covered;
        }
        if self.next_wal.is_some_and(|due| now >= due) {
            let until = Instant::now() + SLICE;
            self.next_wal = (!self.wal.is_empty()).then_some(now + WAL_INTERVAL);
            let range = (
                self.cursor
                    .take()
                    .map_or(std::ops::Bound::Unbounded, std::ops::Bound::Excluded),
                std::ops::Bound::Unbounded,
            );
            let mut more = false;
            let mut parents = BTreeMap::new();
            for (index, (path, previous)) in self.wal.range_mut(range).enumerate() {
                if index >= BATCH || (index > 0 && Instant::now() >= until) {
                    // Include the unvisited item in the next slice.
                    self.next_wal = Some(Instant::now() + YIELD);
                    more = true;
                    break;
                }
                let parent = path.parent().unwrap_or(path);
                let local = *parents
                    .entry(parent)
                    .or_insert_with(|| local_directory(parent));
                if let Ok(current) = wal_stamp(path, local) {
                    if previous.is_some_and(|previous| previous != current) {
                        changes.push(path.clone());
                    }
                    *previous = Some(current);
                } else {
                    self.sweep_unreadable |=
                        self.fallback.roots.iter().any(|root| root.includes(path));
                }
                self.cursor = Some(path.clone());
            }
            if !more {
                self.cursor = None;
                self.unreadable_wal = std::mem::take(&mut self.sweep_unreadable);
            }
        }
        changes.sort_unstable();
        changes.dedup();
        changes
    }

    fn covers_failed(&self) -> bool {
        !self.fallback.roots.is_empty()
            && self.fallback_ready
            && !self.unreadable_wal
            && !self.sweep_unreadable
    }
}

fn wal_stamp(path: &Path, local: Option<bool>) -> io::Result<Option<FileStamp>> {
    match local {
        Some(true) => {}
        Some(false) => return Ok(None),
        None => return Err(io::ErrorKind::PermissionDenied.into()),
    }
    match open_ordinary(path) {
        Ok(file) => {
            let meta = file.metadata()?;
            if !meta.is_file() || !ordinary(&meta) || meta.len() == 0 {
                return Ok(None);
            }
            FileStamp::read(&file).map(Some)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::Sqlite;
    use notify::{EventHandler, RecursiveMode, Watcher, WatcherKind};
    use std::io::Write;

    /// Polls until the round is finished. A slow computer needs more than one slice for it.
    fn tick(poller: &mut Poller) -> Vec<PathBuf> {
        let mut changes = poller.poll(poller.next().unwrap());
        while poller.discovery.walk.is_some()
            || poller.fallback.walk.is_some()
            || poller.cursor.is_some()
        {
            changes.extend(poller.poll(poller.next().unwrap()));
        }
        changes
    }

    #[test]
    fn catches_an_open_sqlite_wal_without_native_events() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("sessions.db");
        let wal = append_wal(&db);
        let mut poller = Poller::new(Instant::now());
        poller.configure(&[Root::direct(db.clone())], vec![], Instant::now());
        assert!(tick(&mut poller).is_empty());

        let writer = Sqlite::wal(&db);
        writer.run("PRAGMA synchronous=NORMAL; CREATE TABLE t(id TEXT);");
        assert_eq!(tick(&mut poller), std::slice::from_ref(&wal));
        assert!(tick(&mut poller).is_empty());
        writer.run("INSERT INTO t VALUES ('example');");
        assert_eq!(tick(&mut poller), std::slice::from_ref(&wal));
        assert_eq!(writer.rows(), ["example"]);
        writer.run("PRAGMA wal_checkpoint(TRUNCATE)");
        assert_eq!(tick(&mut poller), std::slice::from_ref(&wal));
        assert_eq!(fs::metadata(&wal).unwrap().len(), 0);
        drop(writer);
        assert!(tick(&mut poller).is_empty());
        let writer = Sqlite::wal(&db);
        writer.run("INSERT INTO t VALUES ('reopened');");
        assert_eq!(tick(&mut poller), std::slice::from_ref(&wal));
        drop(writer);
        assert_eq!(tick(&mut poller), [wal]);
    }

    #[test]
    fn live_polling_signals_a_waiting_collector() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("working");
        fs::create_dir(&path).unwrap();
        let (changes, observed) = mpsc::channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let mut worker = PollWorker::start(Vec::new(), Arc::clone(&stopped), move |paths| {
            let _ = changes.send(paths.to_vec());
        });
        assert!(!worker.update(vec![Root::tree(path.clone())], false));
        let log = path.join("session.jsonl");
        // Creating and filling it can count as two changes.
        let written = root.path().join("written");
        fs::write(&written, "{}").unwrap();
        fs::rename(written, &log).unwrap();
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(6)).unwrap(),
            std::slice::from_ref(&log)
        );
        assert_eq!(
            observed.recv_timeout(FAILED_INTERVAL + Duration::from_millis(100)),
            Err(RecvTimeoutError::Timeout)
        );
        fs::write(log, "changed just before the native watch opened").unwrap();
        worker.update(Vec::new(), false);
        // A last look can still find the change itself before that.
        let signal = || observed.recv_timeout(Duration::from_secs(30)).unwrap();
        while !signal().is_empty() {}

        // The collector can be stuck while it still owns the polling handle.
        stopped.store(true, Ordering::Relaxed);
        assert_eq!(
            observed.recv_timeout(Duration::from_secs(4)),
            Err(RecvTimeoutError::Disconnected)
        );
        drop(worker);
    }

    #[test]
    fn native_sidecar_noise_does_not_start_a_scan() {
        let root = tempfile::tempdir().unwrap();
        let wal = root.path().join("session.db-wal");
        let mut native = NativeWals::default();
        fs::File::create(&wal).unwrap();
        assert!(!native.keep(&wal, false));
        fs::remove_file(&wal).unwrap();
        assert!(!native.keep(&wal, true));

        fs::write(&wal, "committed data").unwrap();
        assert!(native.keep(&wal, false));
        fs::remove_file(&wal).unwrap();
        assert!(native.keep(&wal, true));
    }

    #[test]
    fn failed_watch_stays_uncertain_when_the_wal_budget_is_full() {
        let root = tempfile::tempdir().unwrap();
        let failed = root.path().join("sessions");
        fs::create_dir(&failed).unwrap();
        let overflow = failed.join("additional.db-wal");
        fs::write(&overflow, "first").unwrap();
        let mut poller = Poller::new(Instant::now());
        poller.configure(&[], vec![Root::tree(failed)], Instant::now());
        for i in 0..WAL_LIMIT {
            poller
                .wal
                .insert(root.path().join(format!("{i}.db-wal")), None);
        }
        assert_eq!(tick(&mut poller), std::slice::from_ref(&overflow));
        assert!(!poller.covers_failed());
        fs::write(&overflow, "second").unwrap();
        assert_eq!(tick(&mut poller), [overflow]);
        assert!(!poller.covers_failed());
    }

    #[test]
    fn recognizes_same_size_wal_replacement() {
        use std::fs::FileTimes;

        let root = tempfile::tempdir().unwrap();
        let wal = root.path().join("data.sqlite-wal");
        let old = fs::File::create(&wal).unwrap();
        (&old).write_all(b"old").unwrap();
        let time = old.metadata().unwrap().modified().unwrap();
        let mut poller = Poller::new(Instant::now());
        poller.configure(&[Root::direct(wal.clone())], vec![], Instant::now());
        assert!(tick(&mut poller).is_empty());

        // Keep the old file alive under another name so its identity cannot be recycled.
        fs::rename(&wal, root.path().join("old")).unwrap();
        let mut new = fs::File::create(&wal).unwrap();
        new.write_all(b"new").unwrap();
        new.set_times(FileTimes::new().set_modified(time)).unwrap();
        drop(new);
        assert_eq!(tick(&mut poller), [wal]);
        assert!(tick(&mut poller).is_empty());
    }

    struct NativeWatch {
        denied: Option<PathBuf>,
    }

    impl Watcher for NativeWatch {
        fn new<F: EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            Ok(Self { denied: None })
        }

        fn watch(&mut self, path: &Path, _: RecursiveMode) -> notify::Result<()> {
            if self.denied.as_deref() == Some(path) {
                Err(notify::Error::generic("fixture registration failed"))
            } else {
                Ok(())
            }
        }

        fn unwatch(&mut self, _: &Path) -> notify::Result<()> {
            Ok(())
        }

        fn kind() -> WatcherKind {
            WatcherKind::NullWatcher
        }
    }

    #[test]
    fn polls_the_failed_usage_root_until_its_registration_recovers() {
        let root = tempfile::tempdir().unwrap();
        let paths = [root.path().join("failed"), root.path().join("healthy")];
        for path in &paths {
            fs::create_dir(path).unwrap();
        }
        let mut watcher = NativeWatch {
            denied: Some(paths[0].clone()),
        };
        let mut watched = BTreeMap::new();
        let coverage =
            super::super::update_watches(Some(&mut watcher), &paths, None, &mut watched, false);
        assert_eq!(coverage.missed, [Root::tree(paths[0].clone())]);
        let mut poller = Poller::new(Instant::now());
        poller.configure(&[], coverage.missed, Instant::now());
        assert!(tick(&mut poller).is_empty());
        assert!(poller.covers_failed());

        let log = paths[0].join("session.jsonl");
        fs::write(&log, "{}").unwrap();
        fs::write(paths[0].join("sessions.db-shm"), "ignored").unwrap();
        fs::write(paths[1].join("session.jsonl"), "ignored").unwrap();
        assert_eq!(tick(&mut poller), std::slice::from_ref(&log));
        assert!(tick(&mut poller).is_empty());
        fs::write(&log, "{\"id\":1}").unwrap();
        assert_eq!(tick(&mut poller), std::slice::from_ref(&log));
        fs::remove_file(&log).unwrap();
        assert_eq!(tick(&mut poller), [log]);

        watcher.denied = None;
        let coverage =
            super::super::update_watches(Some(&mut watcher), &paths, None, &mut watched, false);
        assert!(coverage.missed.is_empty());
        poller.configure(&[], coverage.missed, Instant::now());
        assert!(poller.next().is_none());
    }

    #[test]
    fn does_not_try_to_read_a_non_local_watch_root() {
        let path = PathBuf::from(r"\\wsl.localhost\Stopped\home\example");
        let mut poller = Poller::new(Instant::now());
        poller.configure(&[], vec![Root::tree(path)], Instant::now());
        assert!(tick(&mut poller).is_empty());
        assert!(!poller.covers_failed());
    }

    #[test]
    fn codex_title_poll_skips_other_databases_and_shm() {
        let profile = tempfile::tempdir().unwrap();
        let mut poller = Poller::new(Instant::now());
        poller.configure(
            &[],
            vec![Root::titles(profile.path().to_path_buf())],
            Instant::now(),
        );
        assert!(tick(&mut poller).is_empty());
        let title_index = profile.path().join("session_index.jsonl");
        fs::write(&title_index, "{}").unwrap();
        fs::write(profile.path().join("logs_1.sqlite-wal"), "unrelated").unwrap();
        fs::write(profile.path().join("state_1.sqlite-shm"), "ignored").unwrap();
        assert_eq!(tick(&mut poller), [title_index]);
    }
}
