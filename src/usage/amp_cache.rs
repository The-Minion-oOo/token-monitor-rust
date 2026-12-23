use super::Config;
use crate::transcripts::ordinary;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};

const MARKER: &str = ".token-monitor-rust";

fn local_root(config: &Config) -> PathBuf {
    config.cache.join("amp-cache/threads")
}

fn imported(config: &Config) -> PathBuf {
    local_root(config).join(".token-monitor-imported")
}

fn thread_file(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with("T-") && name.ends_with(".json"))
}

fn owned(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && ordinary(&meta) => Ok(fs::symlink_metadata(path.join(MARKER))
            .is_ok_and(|marker| marker.is_file() && ordinary(&marker) && marker.len() == 0)),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn create_scope(path: &Path) -> io::Result<()> {
    if owned(path)? {
        return Ok(());
    }
    // Only mark a new directory created by this app.
    fs::create_dir_all(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    fs::create_dir(path)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path.join(MARKER))?;
    Ok(())
}

fn files(root: &Path) -> io::Result<BTreeMap<OsString, PathBuf>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    let mut files = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if thread_file(&name) && entry.path().is_file() {
            files.insert(name, entry.path());
        }
    }
    Ok(files)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    volume: u32,
    index: (u32, u32),
    size: u64,
    modified: std::time::SystemTime,
    changed: i64,
}

impl Stamp {
    fn read(file: &File) -> io::Result<Self> {
        let mut identity = BY_HANDLE_FILE_INFORMATION::default();
        let mut basic = FILE_BASIC_INFO::default();
        // Both calls borrow an open handle and write to stack buffers of the documented sizes.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut identity) } == 0
            || unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileBasicInfo,
                    (&mut basic as *mut FILE_BASIC_INFO).cast::<c_void>(),
                    std::mem::size_of_val(&basic) as u32,
                )
            } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let meta = file.metadata()?;
        Ok(Self {
            volume: identity.dwVolumeSerialNumber,
            index: (identity.nFileIndexHigh, identity.nFileIndexLow),
            size: meta.len(),
            modified: meta.modified()?,
            changed: basic.ChangeTime,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Mirrored {
    source: Stamp,
    staged: Stamp,
}

#[derive(Default)]
pub(crate) struct Mirror(Mutex<BTreeMap<OsString, Mirrored>>);

fn replace_thread(mut source: File, destination: &Path, stamp: Stamp) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let temporary = destination.with_file_name(format!(".import-{}-{id}.tmp", std::process::id()));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = (|| {
        io::copy(&mut source, &mut output)?;
        if Stamp::read(&source)? != stamp {
            return Err(io::ErrorKind::Interrupted.into());
        }
        output.set_times(FileTimes::new().set_modified(stamp.modified))
    })();
    drop(output);
    let result = result.and_then(|()| fs::rename(&temporary, destination));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn external_root(config: &Config) -> Option<&Path> {
    let local = local_root(config);
    let source = &config.amp_exports;
    if &local == source
        || (local.is_dir()
            && source
                .canonicalize()
                .is_ok_and(|source| local.canonicalize().is_ok_and(|path| path == source)))
    {
        return None;
    }
    Some(source)
}

fn safe_cache(local: &Path) -> io::Result<bool> {
    for path in [local, local.parent().ok_or(io::ErrorKind::InvalidInput)?] {
        match fs::symlink_metadata(path) {
            Ok(meta) if ordinary(&meta) && meta.is_dir() => (),
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn private_conflict(local: &Path, imported: &Path) -> io::Result<bool> {
    if !safe_cache(local)? {
        return Ok(true);
    }
    let owns_import = owned(imported)?;
    let mut pending = vec![local.to_owned()];
    while let Some(folder) = pending.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let meta = entry.metadata()?;
            let staged_file = owns_import && folder == imported && meta.is_file();
            if !ordinary(&meta) || (!staged_file && thread_file(&entry.file_name())) {
                return Ok(true);
            }
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(false)
}

fn check_root(config: &Config, target: &Path) -> Result<(), &'static str> {
    match private_conflict(&local_root(config), target) {
        Ok(false) => Ok(()),
        Ok(true) => Err(
            "Amp's app scanner cache contains unmanaged threads. Check the app cache and configured export folder before refreshing.",
        ),
        Err(_) => Err("Could not check the app scanner cache for Amp threads."),
    }
}

impl Mirror {
    pub(super) fn prepare(&self, config: &Config) -> Result<(), &'static str> {
        let Some(source) = external_root(config) else {
            return Ok(());
        };
        let target = imported(config);
        check_root(config, &target)?;
        self.stage(source, &target)
            .map_err(|_| "Could not stage Amp exports. Collection will retry.")
    }

    fn stage(&self, source: &Path, target: &Path) -> io::Result<()> {
        let incoming = files(source)?;
        let mut stamped = self.0.lock().expect("Amp mirror lock");
        if !incoming.is_empty() {
            create_scope(target)?;
        } else if !owned(target)? {
            stamped.clear();
            return Ok(());
        }
        for (name, path) in files(target)? {
            if !incoming.contains_key(&name) {
                fs::remove_file(path)?;
            }
        }
        stamped.retain(|name, _| incoming.contains_key(name));
        for (name, path) in incoming {
            let file = File::open(path)?;
            let stamp = Stamp::read(&file)?;
            let destination = target.join(&name);
            let staged = File::open(&destination)
                .and_then(|file| Stamp::read(&file))
                .ok();
            let unchanged = stamped
                .get(&name)
                .is_some_and(|entry| entry.source == stamp && Some(entry.staged) == staged);
            if !unchanged {
                // Tokscale uses this cache location and the original mtime
                // to reconcile the same thread in the legacy directory.
                replace_thread(file, &destination, stamp)?;
                let staged = Stamp::read(&File::open(destination)?)?;
                stamped.insert(
                    name,
                    Mirrored {
                        source: stamp,
                        staged,
                    },
                );
            }
        }
        Ok(())
    }

    pub(super) fn verify(&self, config: &Config) -> Result<(), &'static str> {
        let Some(source) = external_root(config) else {
            return Ok(());
        };
        let target = imported(config);
        check_root(config, &target)?;
        let current = (|| {
            let incoming = files(source)?;
            let copies = files(&target)?;
            if !incoming.keys().eq(copies.keys()) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            incoming
                .into_iter()
                .map(|(name, path)| {
                    let source = Stamp::read(&File::open(path)?)?;
                    let staged = Stamp::read(&File::open(&copies[&name])?)?;
                    Ok((name, Mirrored { source, staged }))
                })
                .collect::<io::Result<BTreeMap<_, _>>>()
        })();
        if current.is_ok_and(|current| current == *self.0.lock().expect("Amp mirror lock")) {
            return Ok(());
        }
        Err("Amp exports changed while the scanner was reading them. Collection will retry.")
    }
}

pub(super) struct Cleanup {
    folder: PathBuf,
    /// The next collector already uses the folder, so it stays.
    left_behind: Arc<AtomicBool>,
}

impl Cleanup {
    pub(super) fn new(config: &Config, left_behind: Arc<AtomicBool>) -> Self {
        let cleanup = Self {
            folder: imported(config),
            left_behind,
        };
        cleanup.remove();
        cleanup
    }

    fn remove(&self) {
        if !self
            .folder
            .parent()
            .is_some_and(|local| safe_cache(local).unwrap_or(false))
        {
            return;
        }
        if !owned(&self.folder).unwrap_or(false) {
            return;
        }
        let Ok(entries) = fs::read_dir(&self.folder) else {
            return;
        };
        let mut other_files = false;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == MARKER {
                continue;
            }
            let temporary = name
                .to_str()
                .and_then(|name| name.strip_prefix(".import-"))
                .and_then(|name| name.strip_suffix(".tmp"))
                .and_then(|name| name.split_once('-'))
                .is_some_and(|(process, id)| {
                    process.parse::<u32>().is_ok() && id.parse::<u64>().is_ok()
                });
            if (thread_file(&name) || temporary) && entry.path().is_file() {
                if fs::remove_file(entry.path()).is_err() {
                    return;
                }
            } else {
                other_files = true;
            }
        }
        if !other_files && fs::remove_file(self.folder.join(MARKER)).is_ok() {
            let _ = fs::remove_dir(&self.folder);
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if !self.left_behind.load(Ordering::Relaxed) {
            self.remove();
        }
    }
}
