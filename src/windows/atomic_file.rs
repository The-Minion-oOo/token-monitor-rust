use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(not(windows))]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

/// Replaces all files that differ, or none of them. Returns whether any did.
pub(super) fn write_all_if_changed(files: &[(PathBuf, Vec<u8>)]) -> io::Result<bool> {
    let mut changed = Vec::new();
    for (path, bytes) in files {
        if let Some(stage) = stage_if_changed(path, bytes)? {
            changed.push((path, stage));
        }
    }
    // The last file needs no copy, because nothing follows that could fail.
    let mut originals = Vec::new();
    for (path, _) in changed.iter().rev().skip(1).rev() {
        originals.push(match File::open(path) {
            Ok(mut original) => Some(stage(path, |file| {
                io::copy(&mut original, file).map(|_| ())
            })?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        });
    }
    // Detect locks on every output before replacing any.
    for (path, _) in &changed {
        crate::replace_file::retried(|| check_replaceable(path))?;
    }
    let any = !changed.is_empty();
    let mut installed: Vec<&PathBuf> = Vec::new();
    for (path, stage) in changed {
        if let Err(error) = stage.install(path) {
            for (path, original) in installed.into_iter().zip(originals) {
                match original {
                    Some(original) => original.install(path)?,
                    None => fs::remove_file(path)?,
                }
            }
            return Err(error);
        }
        installed.push(path);
    }
    Ok(any)
}

fn stage_if_changed(path: &Path, bytes: &[u8]) -> io::Result<Option<Staged>> {
    match File::open(path) {
        Ok(file) => {
            let size = bytes.len() as u64;
            if file.metadata()?.len() == size {
                let mut previous = Vec::with_capacity(bytes.len());
                file.take(size + 1).read_to_end(&mut previous)?;
                if previous == bytes {
                    return Ok(None);
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    stage(path, |file| file.write_all(bytes)).map(Some)
}

/// Only Windows keeps a file that another program has open from being replaced.
#[cfg(not(windows))]
fn check_replaceable(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn check_replaceable(path: &Path) -> io::Result<()> {
    // The probe checks delete-sharing and closes before the rename.
    match OpenOptions::new()
        .access_mode(DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

struct Staged(PathBuf);

impl Staged {
    fn install(mut self, target: &Path) -> io::Result<()> {
        crate::replace_file::replace(&self.0, target)?;
        self.0.clear();
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage(path, |file| file.write_all(bytes))?.install(path)
}

fn stage(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<Staged> {
    static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);
    let (staging, mut file) = loop {
        let id = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let staging =
            path.with_file_name(format!(".token-monitor-{}-{id}.tmp", std::process::id()));
        if staging == path {
            continue;
        }
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(not(windows))]
        options.mode(0o600);
        match options.open(&staging) {
            Ok(file) => break (Staged(staging), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    result.map(|()| staging)
}
