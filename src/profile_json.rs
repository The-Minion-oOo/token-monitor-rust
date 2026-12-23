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

/// How `save` left the file.
#[cfg(windows)]
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Saved<T> {
    Written,
    /// A damaged file was kept beside the new one.
    Replaced,
    /// The file can be read again, so it was not written.
    Loaded(T),
}

#[cfg(windows)]
impl<T> Saved<T> {
    /// The value that was loaded instead of saving, and what to tell the user.
    pub(crate) fn outcome(self) -> (Option<T>, Option<&'static str>) {
        match self {
            Self::Written => (None, None),
            Self::Replaced => (
                None,
                Some("Saved. The unreadable settings file was kept beside the new one."),
            ),
            Self::Loaded(value) => (
                Some(value),
                Some("Loaded the saved settings. Check them and try again."),
            ),
        }
    }
}

/// Writes `value`. While `unreadable` is set because the first read failed, the file is tried
/// again first. An error leaves it in place.
#[cfg(windows)]
pub(crate) fn save<T: Serialize>(
    path: &Path,
    value: &T,
    unreadable: &mut bool,
    load: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<Saved<T>> {
    let mut saved = Saved::Written;
    if *unreadable && path.try_exists()? {
        match load(path) {
            Ok(loaded) => {
                *unreadable = false;
                return Ok(Saved::Loaded(loaded));
            }
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                set_aside(path)?;
                *unreadable = false;
                saved = Saved::Replaced;
            }
            Err(error) => return Err(error),
        }
    }
    write(path, value)?;
    *unreadable = false;
    Ok(saved)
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

    #[test]
    fn a_held_profile_lock_reports_would_block_until_released() {
        let root = tempfile::tempdir().unwrap();
        let first = lock_directory(root.path(), "app.lock").unwrap();
        let second = lock_directory(root.path(), "app.lock").unwrap_err();
        assert_eq!(second.kind(), io::ErrorKind::WouldBlock);
        drop(first);
        lock_directory(root.path(), "app.lock").unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn saving_after_a_failed_read_keeps_or_loads_the_file() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("numbers.json");
        let mut unreadable = false;
        let try_save = |value, unreadable: &mut bool| {
            save::<Vec<u8>>(&path, &vec![value], unreadable, read).map_err(|error| error.kind())
        };
        assert_eq!(try_save(1, &mut unreadable), Ok(Saved::Written));

        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        unreadable = true;
        assert!(try_save(2, &mut unreadable).is_err());
        assert!(unreadable);
        drop(locked);
        assert_eq!(try_save(2, &mut unreadable), Ok(Saved::Loaded(vec![1])));
        assert!(!unreadable);
        assert_eq!(read::<Vec<u8>>(&path).unwrap(), [1]);

        fs::write(&path, "{").unwrap();
        unreadable = true;
        assert_eq!(try_save(3, &mut unreadable), Ok(Saved::Replaced));
        assert!(!unreadable);
        assert_eq!(read::<Vec<u8>>(&path).unwrap(), [3]);
        let kept = root.path().join("numbers.unreadable-1.json");
        assert_eq!(fs::read(kept).unwrap(), b"{");

        // A file that has gone since the failed read has nothing to keep or load.
        fs::remove_file(&path).unwrap();
        unreadable = true;
        assert_eq!(try_save(4, &mut unreadable), Ok(Saved::Written));
        assert!(!unreadable);
    }
}
