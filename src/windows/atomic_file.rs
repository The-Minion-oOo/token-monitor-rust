use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(super) fn write_pair_if_changed(pair: [(&Path, &[u8]); 2]) -> io::Result<bool> {
    let [(first, first_bytes), (second, second_bytes)] = pair;
    let first_stage = stage_if_changed(first, first_bytes)?;
    let second_stage = stage_if_changed(second, second_bytes)?;
    match (first_stage, second_stage) {
        (None, None) => Ok(false),
        (Some(stage), None) => stage.install(first).map(|()| true),
        (None, Some(stage)) => stage.install(second).map(|()| true),
        (Some(first_stage), Some(second_stage)) => {
            let backup = match File::open(first) {
                Ok(mut original) => Some(stage(first, |file| {
                    io::copy(&mut original, file).map(|_| ())
                })?),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            // Detect locks on both outputs before replacing either.
            check_replaceable(first)?;
            check_replaceable(second)?;
            first_stage.install(first)?;
            if let Err(error) = second_stage.install(second) {
                match backup {
                    Some(original) => original.install(first)?,
                    None => fs::remove_file(first)?,
                }
                return Err(error);
            }
            Ok(true)
        }
    }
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
        fs::rename(&self.0, target)?;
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
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)
        {
            Ok(file) => break (Staged(staging), file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    result.map(|()| staging)
}
