//! Local copies of one Linux home's databases and other home-only files.
//!
//! The scanner opens a copy instead of the original, so SQLite never creates a lock or
//! shared-memory file inside a distribution.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use tempfile::TempDir;

use super::sources::{self, Source, is_database};
use super::{STAGING, safe_dir};
use crate::transcripts::{claims_claude_sessions, ordinary};
use crate::usage::Tool;

pub(super) const PREFIX: &str = "home-";
/// Marks a folder as a copy that can be removed after a crash.
const MARKER: &str = ".token-monitor-copy";
const MAX_HOME_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 65_536;
const COPY_ATTEMPTS: usize = 3;
const HOT_JOURNAL: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];

pub(in crate::usage) struct Snapshot {
    folder: TempDir,
    home: PathBuf,
    tools: Vec<Tool>,
    withheld: Vec<PathBuf>,
    files: BTreeMap<String, Copied>,
    complete: bool,
}

struct Copied {
    target: PathBuf,
    stamp: Stamp,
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

struct Found {
    path: PathBuf,
    target: PathBuf,
    file: FileStamp,
}

impl Snapshot {
    pub(in crate::usage) fn path(&self) -> &Path {
        self.folder.path()
    }

    pub(super) fn home(&self) -> &Path {
        &self.home
    }

    pub(super) fn tools(&self) -> &[Tool] {
        &self.tools
    }

    /// Whether every database was copied from its current contents.
    pub(super) fn complete(&self) -> bool {
        self.complete
    }

    /// Whether this copy already includes a folder the main scan would also read.
    pub(in crate::usage) fn withholds(&self, path: &Path) -> bool {
        self.withheld.iter().any(|root| root == path)
    }

    pub(in crate::usage) fn clients(&self) -> String {
        let clients: Vec<_> = self
            .tools
            .iter()
            .map(|&tool| sources::scanner_clients(tool))
            .collect();
        clients.join(",")
    }

    /// Copies what changed since `previous`. A finished copy is never edited, because a
    /// scanner may still be reading it.
    pub(super) fn stage(
        cache: &Path,
        home: &Path,
        previous: Option<Arc<Self>>,
        cancelled: &impl Fn() -> bool,
    ) -> Option<Arc<Self>> {
        let mut staged: Option<Self> = None;
        let mut withheld = Vec::new();
        let mut entries = MAX_ENTRIES;
        let mut bytes = MAX_HOME_BYTES;
        let mut claude_claims = false;
        for group in sources::all().chunk_by(|a, b| a.tool == b.tool) {
            let tool = group[0].tool;
            let mut found = Vec::new();
            for source in group.iter().filter(|source| !source.shared) {
                collect(home, source, &mut entries, cancelled, &mut found);
            }
            if found.is_empty() && !(tool == Tool::Claude && claude_claims) {
                continue;
            }
            let shared = || group.iter().filter(|source| source.shared);
            for source in shared() {
                collect(home, source, &mut entries, cancelled, &mut found);
            }
            if cancelled() {
                return None;
            }
            let roots = shared().map(|source| home.join(&source.root));
            let size = found
                .iter()
                .map(|found| found.file.0 + wal_size(&found.path))
                .fold(0, u64::saturating_add);
            if size > bytes || entries == 0 {
                // The scanner opens an OpenClaw database beside its transcripts.
                if tool == Tool::OpenClaw {
                    withheld.extend(roots);
                }
                continue;
            }
            bytes -= size;
            withheld.extend(roots);
            if staged.is_none() {
                staged = Some(Self::create(cache, home)?);
            }
            let staged = staged.as_mut()?;
            staged.tools.push(tool);
            for file in found {
                if cancelled() {
                    return None;
                }
                staged.add(file, previous.as_deref(), cancelled);
            }
            if tool == Tool::OpenCode {
                claude_claims = staged
                    .files
                    .values()
                    .filter(|file| is_database(&file.target))
                    .any(|file| claims_claude_sessions(&staged.path().join(&file.target)));
            }
        }
        if staged.is_none() && !withheld.is_empty() {
            staged = Some(Self::create(cache, home)?);
        }
        let mut staged = staged?;
        staged.withheld = withheld;
        Some(match previous {
            Some(previous) if staged.same_as(&previous) => previous,
            _ => Arc::new(staged),
        })
    }

    fn create(cache: &Path, home: &Path) -> Option<Self> {
        let parent = cache.join(STAGING);
        fs::create_dir_all(&parent).ok()?;
        if !safe_dir(&parent) {
            return None;
        }
        let folder = tempfile::Builder::new()
            .prefix(&format!("{PREFIX}{}-", std::process::id()))
            .tempdir_in(parent)
            .ok()?;
        File::create_new(folder.path().join(MARKER)).ok()?;
        Some(Self {
            folder,
            home: home.to_owned(),
            tools: Vec::new(),
            withheld: Vec::new(),
            files: BTreeMap::new(),
            complete: true,
        })
    }

    fn same_as(&self, other: &Self) -> bool {
        self.complete
            && other.complete
            && self.tools == other.tools
            && self.withheld == other.withheld
            && self.files.len() == other.files.len()
            && self.files.iter().all(|(key, file)| {
                other.files.get(key).is_some_and(|old| {
                    old.stamp == file.stamp && other.path().join(&old.target).is_file()
                })
            })
    }

    fn add(&mut self, found: Found, previous: Option<&Self>, cancelled: &impl Fn() -> bool) {
        // Windows folders ignore case, so two Linux names can share one copy.
        let key = found.target.to_string_lossy().to_lowercase();
        if self.files.contains_key(&key) {
            return;
        }
        let target = self.path().join(&found.target);
        if target
            .parent()
            .is_none_or(|parent| fs::create_dir_all(parent).is_err())
        {
            self.complete = false;
            return;
        }
        let database = is_database(&found.path);
        let stamp = if database {
            database_stamp(&found.path).ok()
        } else {
            Some(Stamp {
                file: found.file,
                header: Vec::new(),
                wal: None,
            })
        };
        let old = previous.and_then(|previous| {
            let old = previous.files.get(&key)?;
            Some((previous.path().join(&old.target), &old.stamp))
        });
        let mut copied = None;
        if let (Some((path, old)), Some(stamp)) = (&old, &stamp)
            && *old == stamp
        {
            copied = link(path, &target, stamp).ok();
        }
        if copied.is_none() && stamp.is_some() {
            copied = if database {
                copy_database(&found.path, &target, cancelled).ok()
            } else {
                copy(&found.path, &target, found.file.1, cancelled)
                    .ok()
                    .and(stamp)
            };
        }
        if copied.is_none() {
            // Keep the last good copy of a database that is busy, and try it again soon.
            self.complete = false;
            copied = old.and_then(|(path, stamp)| link(&path, &target, stamp).ok());
        }
        if let Some(stamp) = copied {
            let target = found.target;
            self.files.insert(key, Copied { target, stamp });
        }
    }
}

/// Removes a copy that a crashed run left behind.
pub(super) fn clean(folder: &Path) {
    let marked = fs::symlink_metadata(folder.join(MARKER))
        .is_ok_and(|meta| meta.is_file() && ordinary(&meta) && meta.len() == 0);
    if marked {
        let _ = fs::remove_dir_all(folder);
    }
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
    cancelled: &impl Fn() -> bool,
    found: &mut Vec<Found>,
) {
    let mut root = home.to_owned();
    for part in source.root.split('/') {
        root.push(part);
        if !safe_dir(&root) {
            return;
        }
    }
    let target = Path::new(source.target.unwrap_or(&source.root));
    let mut folders = vec![(root, PathBuf::new(), 1)];
    while let Some((folder, below, level)) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten() {
            if cancelled() || *entries == 0 {
                return;
            }
            *entries -= 1;
            let Some((entry, meta)) = entry.ok().and_then(|entry| {
                let meta = entry.metadata().ok()?;
                ordinary(&meta).then_some((entry, meta))
            }) else {
                continue;
            };
            let below = below.join(entry.file_name());
            if meta.is_dir() {
                if level < source.depth {
                    folders.push((entry.path(), below, level + 1));
                }
            } else if meta.is_file()
                && (source.matches)(&below)
                && let Ok(modified) = meta.modified()
            {
                found.push(Found {
                    path: entry.path(),
                    target: target.join(below),
                    file: (meta.len(), modified),
                });
            }
        }
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(suffix);
    path.into()
}

fn wal_size(path: &Path) -> u64 {
    if !is_database(path) {
        return 0;
    }
    fs::symlink_metadata(sidecar(path, "-wal")).map_or(0, |meta| meta.len())
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// Reads a file's size, time and first bytes, or `None` when it doesn't exist.
fn read_stamp(path: &Path, header: u64) -> io::Result<Option<(FileStamp, Vec<u8>)>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && ordinary(&meta) => (),
        Ok(_) => return Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    let mut bytes = Vec::new();
    file.take(header).read_to_end(&mut bytes)?;
    Ok(Some(((meta.len(), meta.modified()?), bytes)))
}

fn database_stamp(path: &Path) -> io::Result<Stamp> {
    let journal = read_stamp(&sidecar(path, "-journal"), 8)?;
    if journal.is_some_and(|(_, header)| header == HOT_JOURNAL) {
        // Part of a transaction is still in the journal.
        return Err(io::ErrorKind::ResourceBusy.into());
    }
    let (file, header) = read_stamp(path, 100)?.ok_or_else(invalid)?;
    if header.len() != 100 || !header.starts_with(b"SQLite format 3\0") {
        return Err(invalid());
    }
    let wal = read_stamp(&sidecar(path, "-wal"), 32)?.filter(|((len, _), _)| *len > 0);
    Ok(Stamp { file, header, wal })
}

/// Copies the database before its WAL. A checkpoint in between leaves the same pages in
/// the WAL, and any other change shows in the stamp and starts the copy again.
fn copy_database(source: &Path, target: &Path, cancelled: &impl Fn() -> bool) -> io::Result<Stamp> {
    let wal = sidecar(target, "-wal");
    let mut result = Err(invalid());
    for _ in 0..COPY_ATTEMPTS {
        result = (|| {
            let before = database_stamp(source)?;
            copy(source, target, before.file.1, cancelled)?;
            if let Some(((_, modified), _)) = &before.wal {
                copy(&sidecar(source, "-wal"), &wal, *modified, cancelled)?;
            }
            if database_stamp(source)? != before {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            Ok(before)
        })();
        if result.is_ok() {
            break;
        }
        let _ = fs::remove_file(target);
        let _ = fs::remove_file(&wal);
        if cancelled() {
            break;
        }
    }
    result
}

fn copy(
    source: &Path,
    target: &Path,
    modified: SystemTime,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(target)?;
    let mut buffer = vec![0; 256 * 1024];
    let result = loop {
        if cancelled() {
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
