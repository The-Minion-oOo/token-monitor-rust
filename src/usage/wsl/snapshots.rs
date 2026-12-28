//! Local copies of one Linux home's databases and other home-only files.
//!
//! The scanner opens a copy instead of the original, so SQLite never creates a lock or
//! shared-memory file inside a distribution.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use super::reports::Reports;
use super::sources::{self, Source, is_database, is_log};
use super::{NoAnswer, STAGING, safe_dir, safe_folders};
use crate::transcripts::{ClaudeSession, claude_sessions, ordinary};
use crate::usage::{Config, Tool};

/// Marks a folder as a copy. It stays open while the copy is in use, which keeps another
/// collector from cleaning or reusing the folder.
const MARKER: &str = ".token-monitor-copy";
const COPY_ATTEMPTS: usize = 3;
/// How long a check of the running distributions lasts between files.
const CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// SQLite can't open a path past the usual Windows limit, and it adds `-journal`.
const MAX_DATABASE_PATH: usize = 259 - "-journal".len();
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

/// Why reading a distribution ended early.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum Halted {
    Cancelled,
    /// Opening another file would start the distribution again.
    Stopped,
    /// WSL didn't say what is running.
    NoAnswer,
}

pub(super) struct Guard<'a> {
    cancelled: &'a dyn Fn() -> bool,
    running: &'a dyn Fn() -> Result<bool, NoAnswer>,
    checked: Cell<Instant>,
    pub interval: Duration,
}

impl<'a> Guard<'a> {
    /// `checked` is when the distribution was last seen running.
    pub(super) fn new(
        cancelled: &'a dyn Fn() -> bool,
        running: &'a dyn Fn() -> Result<bool, NoAnswer>,
        checked: Instant,
    ) -> Self {
        Self {
            cancelled,
            running,
            checked: Cell::new(checked),
            interval: CHECK_INTERVAL,
        }
    }

    /// Asks WSL, for the start of a home and after a failed read.
    pub(super) fn check(&self) -> Result<(), Halted> {
        if (self.cancelled)() {
            return Err(Halted::Cancelled);
        }
        match (self.running)() {
            Ok(true) => self.checked.set(Instant::now()),
            Ok(false) => return Err(Halted::Stopped),
            Err(NoAnswer) => return Err(Halted::NoAnswer),
        }
        Ok(())
    }

    /// Runs before each file, and asks WSL again only after a while.
    pub(super) fn tick(&self) -> Result<(), Halted> {
        if self.checked.get().elapsed() >= self.interval {
            return self.check();
        }
        if (self.cancelled)() {
            return Err(Halted::Cancelled);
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
    /// A write is in progress, or the file can't be read now. The last good copy stays.
    Unread,
    NotDatabase,
    Halted(Halted),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::Interrupted => Self::Halted(Halted::Cancelled),
            _ => Self::Unread,
        }
    }
}

impl From<Halted> for Problem {
    fn from(halted: Halted) -> Self {
        Self::Halted(halted)
    }
}

struct Found {
    root: &'static str,
    path: PathBuf,
    target: PathBuf,
    file: FileStamp,
    /// Its folder can't be listed now, so the last good copy stays.
    unlisted: bool,
}

/// One tool's files, by the name Windows compares.
struct Search<'a> {
    current: Option<&'a Snapshot>,
    files: BTreeMap<String, Found>,
    entries: usize,
    /// Linux allows names that Windows can't hold side by side, and some files only have an
    /// earlier copy because their folder can't be listed.
    incomplete: bool,
}

impl<'a> Search<'a> {
    fn run(
        home: &Path,
        sources: impl Iterator<Item = &'static Source>,
        current: Option<&'a Snapshot>,
        entries: usize,
        guard: &Guard,
    ) -> Result<Self, Halted> {
        let mut search = Self {
            current,
            files: BTreeMap::new(),
            entries,
            incomplete: false,
        };
        for source in sources {
            search.collect(home, source, guard)?;
        }
        Ok(search)
    }

    fn collect(
        &mut self,
        home: &Path,
        source: &'static Source,
        guard: &Guard,
    ) -> Result<(), Halted> {
        let mut unread = Vec::new();
        let tick = || guard.tick();
        let mut folders = safe_folders(home, &source.root, &mut self.entries, &mut unread, &tick)?;
        while let Some(folder) = folders.pop() {
            guard.tick()?;
            let listed = match fs::read_dir(home.join(&folder)) {
                Ok(listed) => listed,
                Err(error) => {
                    guard.check()?;
                    if error.kind() != io::ErrorKind::NotFound {
                        unread.push(folder);
                    }
                    continue;
                }
            };
            for entry in listed {
                guard.tick()?;
                if self.entries == 0 {
                    return Ok(());
                }
                self.entries -= 1;
                let Ok((entry, meta)) = entry.and_then(|entry| {
                    let meta = entry.metadata()?;
                    Ok((entry, meta))
                }) else {
                    unread.push(folder.clone());
                    continue;
                };
                if !ordinary(&meta) {
                    continue;
                }
                let name = entry.file_name();
                let below = folder.join(&name);
                let wanted = if meta.is_dir() {
                    source.dedicated
                } else {
                    meta.is_file() && (source.matches)(&below)
                };
                if !wanted {
                    continue;
                }
                if name.to_string_lossy().ends_with(['.', ' ']) {
                    self.incomplete = true;
                } else if meta.is_dir() {
                    folders.push(below);
                } else if let Ok(modified) = meta.modified() {
                    let target = match source.target {
                        Some(target) => {
                            let rest = below.strip_prefix(&source.root).unwrap_or(&below);
                            Path::new(target).join(rest)
                        }
                        None => below,
                    };
                    let key = target.to_string_lossy().replace('\\', "/").to_lowercase();
                    match self.files.entry(key) {
                        // An earlier source comes first.
                        Entry::Occupied(old) => self.incomplete |= old.get().root == source.root,
                        Entry::Vacant(new) => {
                            new.insert(Found {
                                root: &source.root,
                                path: entry.path(),
                                target,
                                file: (meta.len(), modified),
                                unlisted: false,
                            });
                        }
                    }
                }
            }
        }
        self.keep(home, source, &unread);
        Ok(())
    }

    /// Files copied before from a folder that can't be listed now aren't deleted files.
    fn keep(&mut self, home: &Path, source: &'static Source, unread: &[PathBuf]) {
        let copied = self.current.filter(|_| !unread.is_empty());
        for (key, file) in copied.into_iter().flat_map(|copy| &copy.slot.files) {
            let origin = source.origin(&file.target);
            if let Some(below) =
                origin.filter(|below| unread.iter().any(|folder| below.starts_with(folder)))
            {
                self.files.entry(key.clone()).or_insert_with(|| {
                    self.incomplete = true;
                    Found {
                        root: &source.root,
                        path: home.join(below),
                        target: file.target.clone(),
                        file: file.stamp.file,
                        unlisted: true,
                    }
                });
            }
        }
    }

    /// The size of all files, or `None` past the limit.
    fn size(&self, limit: u64, guard: &Guard) -> Result<Option<u64>, Halted> {
        if self.entries == 0 {
            return Ok(None);
        }
        let mut size = 0_u64;
        for found in self.files.values() {
            guard.tick()?;
            size = size.saturating_add(found.file.0 + wal_size(&found.path));
        }
        Ok((size <= limit).then_some(size))
    }
}

struct Wanted {
    tool: Tool,
    path: PathBuf,
    target: PathBuf,
    /// Unset while the file can't be read, so an earlier copy is used.
    stamp: Option<Stamp>,
}

#[derive(Eq, PartialEq)]
enum Added {
    Nothing,
    Files,
    TooLarge,
}

/// The files a copy should hold.
struct Plan {
    tools: Vec<Tool>,
    files: BTreeMap<String, Wanted>,
    left_out: Vec<&'static str>,
    /// Tools whose search was incomplete.
    incomplete: Vec<Tool>,
    /// Tools with a file that has no copy at all.
    unread: BTreeSet<Tool>,
    bytes: u64,
}

impl Plan {
    fn add(
        &mut self,
        home: &Path,
        sources: &'static [Source],
        current: Option<&Snapshot>,
        entries: usize,
        guard: &Guard,
    ) -> Result<Added, Halted> {
        guard.tick()?;
        let tool = sources[0].tool;
        let mut found = Search::run(home, sources.iter(), current, entries, guard)?;
        let mut size = found.size(self.bytes, guard)?;
        if size.is_none() && tool == Tool::OpenCode {
            // Its database is listed first, and holds what the older message files did.
            found.files.retain(|_, file| is_database(&file.path));
            found.entries = 1;
            if !found.files.is_empty() {
                size = found.size(self.bytes, guard)?;
            }
            if size.is_some() {
                self.left_out.push("OpenCode message files");
            }
        }
        let Some(size) = size else {
            self.left_out.push(match tool {
                // Claude Code's own logs are then read in place.
                Tool::Claude => "Claude Desktop",
                _ => tool.name(),
            });
            return Ok(Added::TooLarge);
        };
        if found.incomplete {
            self.incomplete.push(tool);
        }
        if found.files.is_empty() {
            return Ok(Added::Nothing);
        }
        self.bytes -= size;
        self.tools.push(tool);
        for (key, found) in found.files {
            guard.tick()?;
            let stamp = if found.unlisted {
                None
            } else if is_database(&found.path) {
                match database_stamp(&found.path) {
                    Ok(stamp) => Some(stamp),
                    Err(Problem::NotDatabase) => continue,
                    Err(_) => {
                        guard.check()?;
                        None
                    }
                }
            } else {
                Some(Stamp {
                    file: found.file,
                    header: Vec::new(),
                    wal: None,
                })
            };
            let wanted = Wanted {
                tool,
                path: found.path,
                target: found.target,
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
        self.files.retain(|_, file| file.tool != Tool::OpenCode);
        self.left_out.retain(|name| !name.starts_with("OpenCode"));
        self.left_out.push(Tool::OpenCode.name());
    }
}

fn opencode_database(target: &Path) -> bool {
    target.starts_with(".local/share/opencode") && is_database(target)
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

    pub(super) fn title_databases(&self) -> impl Iterator<Item = (Tool, PathBuf)> + '_ {
        self.slot.files.keys().filter_map(|key| {
            let path = Path::new(key);
            let tool = if opencode_database(path) {
                Tool::OpenCode
            } else if path.ends_with(".zcode/cli/db/db.sqlite") {
                Tool::Zcode
            } else if path.ends_with("devin/cli/sessions.db") {
                Tool::Devin
            } else {
                return None;
            };
            Some((tool, self.path().join(path)))
        })
    }

    /// The scanner names of the tools here that are tracked.
    pub(super) fn clients(&self, config: &Config) -> String {
        #[cfg(windows)]
        if let Some(scope) = &config.agent_archive {
            return scope.clients_for(|tool| config.tracks(tool) && self.tools.contains(&tool));
        }
        let clients: Vec<_> = self
            .tools
            .iter()
            .filter(|&&tool| config.tracks(tool))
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
                let old = self.slot.files.get(key).map(|file| &file.stamp);
                wanted
                    .stamp
                    .as_ref()
                    .or(old)
                    .is_some_and(|stamp| self.slot.holds(key, stamp))
            })
    }
}

/// The Claude Code sessions that one OpenCode database ran.
#[derive(Clone)]
struct Claims {
    sessions: Arc<[ClaudeSession]>,
    /// An unfinished check counts as a claim, since that can't count a session twice.
    complete: bool,
}

impl Claims {
    fn any(&self) -> bool {
        !self.complete || !self.sessions.is_empty()
    }
}

/// The copies for one Linux home. Two folders take turns, so the scanner sees the same
/// paths again and can keep what it already parsed.
pub(super) struct Home {
    pub path: PathBuf,
    pub current: Option<Arc<Snapshot>>,
    pub reports: Arc<Reports>,
    pub checks: Arc<Reports>,
    /// Reports of the logs that are read in place, when the home is scanned on its own.
    pub logs: Arc<Reports>,
    /// Usage with too much data to copy.
    pub left_out: Vec<&'static str>,
    /// Tools with files that couldn't be copied.
    pub unread: BTreeSet<Tool>,
    previous: Option<Arc<Snapshot>>,
    spare: Option<Slot>,
    claims: BTreeMap<String, (Stamp, Claims)>,
}

impl Home {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            current: None,
            reports: Arc::default(),
            checks: Arc::default(),
            logs: Arc::default(),
            left_out: Vec::new(),
            unread: BTreeSet::new(),
            previous: None,
            spare: None,
            claims: BTreeMap::new(),
        }
    }

    /// Whether usage of this home was left out of the last reports.
    pub(super) fn missing(&self) -> bool {
        self.reports.missing() || self.logs.missing()
    }

    pub(super) fn copies(&self, tool: Tool) -> bool {
        self.current
            .as_ref()
            .is_some_and(|copy| copy.tools.contains(&tool))
    }

    pub(super) fn claude_sessions(&self) -> impl Iterator<Item = &ClaudeSession> {
        self.claims
            .values()
            .flat_map(|(_, claims)| claims.sessions.iter())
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
            incomplete: Vec::new(),
            unread: BTreeSet::new(),
            bytes: limits.bytes,
        };
        let current = self.current.clone();
        let current = current.as_deref();
        let all = sources::all();
        let (others, claude) = all.split_at(all.partition_point(|row| row.tool != Tool::Claude));
        for group in others.chunk_by(|a, b| a.tool == b.tool) {
            plan.add(&self.path, group, current, limits.entries, guard)?;
        }
        // The scanner drops Claude Code's copy of a session that OpenCode ran, but only
        // when it reads both in one scan.
        let claimed = self.claimed(cache, &mut plan, guard)?;
        let desktop = claude.iter().filter(|source| !source.claude_code);
        let desktop = Search::run(&self.path, desktop, current, limits.entries, guard)?;
        let desktop = !desktop.files.is_empty();
        if claimed || desktop {
            let added = plan.add(&self.path, claude, current, limits.entries, guard)?;
            if added == Added::TooLarge && claimed {
                // Claude Code's logs are then read in place, and already include them.
                plan.drop_opencode();
            }
            if added == Added::TooLarge && !desktop {
                plan.left_out.retain(|&name| name != "Claude Desktop");
            }
        }
        if plan.files.is_empty() {
            self.current = None;
        } else if !self
            .current
            .as_ref()
            .is_some_and(|copy| copy.matches(&plan))
        {
            self.fill(cache, &mut plan, guard)?;
            self.publish(plan.tools);
        }
        self.left_out = plan.left_out;
        self.unread = plan.unread;
        self.unread.extend(plan.incomplete);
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
    fn fill(&mut self, cache: &Path, plan: &mut Plan, guard: &Guard) -> Result<(), Halted> {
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
                break;
            };
            if slot.fill(plan, self.current.as_deref(), guard)? {
                return Ok(());
            }
            // Something still has an old file open, so use another folder.
            self.spare = None;
        }
        // Without a folder only the files in use now are counted.
        let current = self.current.as_ref();
        plan.unread = plan
            .files
            .iter()
            .filter(|(key, wanted)| {
                !current.is_some_and(|copy| match &wanted.stamp {
                    Some(stamp) => copy.slot.holds(key, stamp),
                    None => copy.slot.files.contains_key(*key),
                })
            })
            .map(|(_, wanted)| wanted.tool)
            .collect();
        Ok(())
    }

    /// Whether OpenCode ran sessions that Claude Code also saved.
    fn claimed(&mut self, cache: &Path, plan: &mut Plan, guard: &Guard) -> Result<bool, Halted> {
        let known = |claims: &BTreeMap<String, (Stamp, Claims)>, key: &str, stamp: &Stamp| {
            claims
                .get(key)
                .filter(|(old, claims)| old == stamp && claims.complete)
                .map(|(_, claims)| claims.clone())
        };
        let answers: Option<Vec<_>> = plan
            .opencode()
            .map(|(key, file)| known(&self.claims, key, file.stamp.as_ref()?))
            .collect();
        if let Some(answers) = answers {
            return Ok(answers.iter().any(Claims::any));
        }
        self.fill(cache, plan, guard)?;
        if self.spare.is_none() {
            // Nothing new was copied, so the copy in use and its answers still belong together.
            return Ok(self.claims.values().any(|(_, claims)| claims.any()));
        }
        let mut claims = BTreeMap::new();
        let copied = self.spare.iter().flat_map(|slot| {
            slot.files
                .iter()
                .filter(|(_, file)| opencode_database(&file.target))
                .map(|(key, file)| (key, slot.folder.join(&file.target), &file.stamp))
        });
        for (key, path, stamp) in copied {
            let answer = known(&self.claims, key, stamp).unwrap_or_else(|| {
                let (sessions, complete) = claude_sessions(&path, guard.cancelled);
                Claims {
                    sessions: sessions.into_iter().collect(),
                    complete,
                }
            });
            if (guard.cancelled)() {
                return Err(Halted::Cancelled);
            }
            claims.insert(key.clone(), (stamp.clone(), answer));
        }
        self.claims = claims;
        Ok(self.claims.values().any(|(_, claims)| claims.any()))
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
        // A short name leaves more of the path for the files below it.
        let name = hash.finish() & 0xfff_ffff;
        (0..8).find_map(|index| {
            let folder = parent.join(format!("h{name:07x}{index}"));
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
        self.files
            .remove(key)
            .is_none_or(|file| remove_copy(&self.folder.join(file.target)))
    }

    fn fill(
        &mut self,
        plan: &mut Plan,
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
        plan.unread.clear();
        for (key, wanted) in &mut plan.files {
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
            let ready = target
                .parent()
                .is_some_and(|parent| fs::create_dir_all(parent).is_ok())
                && !(is_database(&target)
                    && target.as_os_str().encode_wide().count() > MAX_DATABASE_PATH);
            let link = || {
                let (path, stamp) = old.as_ref()?;
                link(path, &target, stamp).ok()
            };
            let copied = match &wanted.stamp {
                _ if !ready => None,
                Some(stamp) if old.as_ref().is_none_or(|old| old.1 != stamp) => {
                    match copy_wanted(wanted, stamp, &target, guard) {
                        Ok(stamp) => Some(stamp),
                        // The scanner would count a file that isn't in `files`.
                        Err(_) if !remove_copy(&target) => return Ok(false),
                        Err(Problem::Halted(halted)) => return Err(halted),
                        // The last good copy stays in use, for example on a full disk.
                        Err(_) => {
                            guard.check()?;
                            link()
                        }
                    }
                }
                _ => link(),
            };
            if ready && copied.is_none() && !remove_copy(&target) {
                return Ok(false);
            }
            // The rest of this pass compares with what was copied, not with a file that
            // has grown since.
            wanted.stamp.clone_from(&copied);
            if let Some(stamp) = copied {
                let target = wanted.target.clone();
                self.files.insert(key.clone(), Copied { target, stamp });
            } else if fs::symlink_metadata(&wanted.path)
                .map_or_else(|error| error.kind() != io::ErrorKind::NotFound, |_| true)
            {
                plan.unread.insert(wanted.tool);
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

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

/// Returns false when something still has the copy open.
fn remove_copy(path: &Path) -> bool {
    let suffixes: &[&str] = if is_database(path) {
        &["", "-wal", "-shm", "-journal"]
    } else {
        &[""]
    };
    suffixes.iter().all(|suffix| gone(&sidecar(path, suffix)))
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
        Ok(_) => return Err(Problem::NotDatabase),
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
        return Err(Problem::Unread);
    }
    let (file, header) = read_stamp(path, 100)?.ok_or(Problem::NotDatabase)?;
    if header.len() != 100 || !header.starts_with(b"SQLite format 3\0") {
        return Err(Problem::NotDatabase);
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
        return copy_file(&wanted.path, target, stamp.file, guard);
    }
    let mut result = Err(Problem::Unread);
    for _ in 0..COPY_ATTEMPTS {
        guard.tick()?;
        result = copy_database(&wanted.path, target, guard);
        if result.is_err() {
            // A WAL left beside another copy of the database would be applied to it.
            if !(gone(target) && gone(&sidecar(target, "-wal"))) {
                return Err(Problem::Unread);
            }
        }
        if !matches!(result, Err(Problem::Unread)) {
            break;
        }
        guard.check()?;
    }
    result
}

/// Copies a file until it is the same before and after. A log may grow in between.
fn copy_file(
    source: &Path,
    target: &Path,
    mut before: FileStamp,
    guard: &Guard,
) -> Result<Stamp, Problem> {
    for _ in 0..COPY_ATTEMPTS {
        guard.tick()?;
        copy(source, target, before, guard)?;
        let meta = fs::symlink_metadata(source)?;
        let after = (meta.len(), meta.modified()?);
        if before == after || (is_log(source) && after.0 >= before.0) {
            return Ok(Stamp {
                file: before,
                header: Vec::new(),
                wal: None,
            });
        }
        fs::remove_file(target)?;
        before = after;
    }
    Err(Problem::Unread)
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
        Err(Problem::Unread)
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
