#[cfg(windows)]
use crate::atomic_file;
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, File, OpenOptions};
#[cfg(not(windows))]
use std::io::Write;
use std::io::{self, Read};
use std::path::Path;

const FILE_LIMIT: u64 = 16 * 1024 * 1024;

pub(crate) fn lock_directory(path: &Path, name: &str) -> io::Result<File> {
    fs::create_dir_all(path)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.join(name))?;
    lock.try_lock().map_err(|error| {
        let source = io::Error::from(error);
        io::Error::new(
            source.kind(),
            format!("Could not lock the state directory. {source}"),
        )
    })?;
    Ok(lock)
}

pub(crate) fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_limited(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        result => result,
    }
}

pub(super) fn read_limited<T: DeserializeOwned>(path: &Path, limit: u64) -> io::Result<T> {
    let mut data = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&data).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Keeps an unreadable file beside its replacement as `name.unreadable-1.json`.
#[cfg(windows)]
pub(crate) fn set_aside(path: &Path) -> io::Result<()> {
    let mut number = 1;
    let kept = loop {
        let kept = path.with_extension(format!("unreadable-{number}.json"));
        if !kept.try_exists()? {
            break kept;
        }
        number += 1;
    };
    fs::rename(path, kept)
}

/// Writes settings and clears `unreadable`. When the previous file could not be
/// read, damaged contents are kept beside the new file. If the file can be read
/// again by now, it stays and is returned instead.
#[cfg(windows)]
pub(crate) fn replace<T: Serialize>(
    path: &Path,
    value: &T,
    unreadable: &mut bool,
    read: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<Option<T>> {
    let mut current = None;
    if *unreadable && path.try_exists()? {
        match read(path) {
            Ok(saved) => current = Some(saved),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => set_aside(path)?,
            Err(error) => return Err(error),
        }
    }
    if current.is_none() {
        write(path, value)?;
    }
    *unreadable = false;
    Ok(current)
}

pub(crate) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(windows)]
    {
        atomic_file::write(path, &bytes)
    }
    #[cfg(not(windows))]
    {
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn replacing_unreadable_settings_keeps_the_damaged_file_and_never_a_good_one() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fixture.json");
        let kept = root.path().join("fixture.unreadable-1.json");
        fs::write(&path, "{damaged").unwrap();
        let mut unreadable = true;
        assert_eq!(
            replace(&path, &1, &mut unreadable, read::<u8>).unwrap(),
            None
        );
        assert!(!unreadable);
        assert_eq!(fs::read(&kept).unwrap(), b"{damaged");
        assert_eq!(read::<u8>(&path).unwrap(), 1);

        unreadable = true;
        assert_eq!(
            replace(&path, &2, &mut unreadable, read::<u8>).unwrap(),
            Some(1)
        );
        assert!(!unreadable);
        assert_eq!(read::<u8>(&path).unwrap(), 1);

        unreadable = true;
        let locked = |_: &Path| Err(io::ErrorKind::PermissionDenied.into());
        assert!(replace(&path, &2, &mut unreadable, locked).is_err());
        assert!(unreadable);
        assert_eq!(read::<u8>(&path).unwrap(), 1);
    }

    #[test]
    fn a_held_profile_lock_reports_would_block_until_released() {
        let root = tempfile::tempdir().unwrap();
        let first = lock_directory(root.path(), "app.lock").unwrap();
        let second = lock_directory(root.path(), "app.lock").unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        drop(first);
        lock_directory(root.path(), "app.lock").unwrap();
    }
}
