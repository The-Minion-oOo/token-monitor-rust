#[cfg(app)]
use crate::atomic_file;
use serde::{Serialize, de::DeserializeOwned};
#[cfg(desktop)]
use serde_json::Value;
use std::fs::{self, File, OpenOptions};
#[cfg(not(app))]
use std::io::Write;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

const FILE_LIMIT: u64 = 16 * 1024 * 1024;

/// A locked file. Dropping it unlocks the file even if a program that is just being started still
/// has a copy of it, as on Unix between fork and exec.
#[derive(Debug)]
pub(crate) struct DirectoryLock(pub(crate) File);

impl Drop for DirectoryLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub(crate) fn lock_directory(path: &Path, name: &str) -> io::Result<DirectoryLock> {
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
    Ok(DirectoryLock(lock))
}

pub(crate) fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match read_limited(path, FILE_LIMIT) {
        // Unix has a word of its own for a file in the place of a folder.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(T::default())
        }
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

/// A choice from a newer version falls back instead of making the whole file unreadable.
#[cfg(desktop)]
pub(crate) fn read_known<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value: Value = serde::Deserialize::deserialize(input)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Keeps an unreadable file beside its replacement as `name.unreadable-1.json`.
pub(crate) fn set_aside(path: &Path) -> io::Result<()> {
    fs::rename(path, unreadable(path)?)
}

/// The next free name for what couldn't be read from a file.
pub(crate) fn unreadable(path: &Path) -> io::Result<PathBuf> {
    let mut number = 1;
    loop {
        let kept = path.with_extension(format!("unreadable-{number}.json"));
        if !kept.try_exists()? {
            return Ok(kept);
        }
        number += 1;
    }
}

/// Prepares a path whose first read failed for saving. Returns the saved value when it can be read
/// now. Moves a damaged file aside. Leaves the file alone after any other error.
#[cfg(desktop)]
pub(crate) fn recover<T>(
    path: &Path,
    load: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<Option<T>> {
    match load(path) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            set_aside(path)?;
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// How `save` left the file.
#[cfg(desktop)]
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Saved<T> {
    Written,
    /// A damaged file was kept beside the new one.
    Replaced,
    /// The file can be read again, so it was not written.
    Loaded(T),
}

#[cfg(desktop)]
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
#[cfg(desktop)]
pub(crate) fn save<T: Serialize>(
    path: &Path,
    value: &T,
    unreadable: &mut bool,
    load: impl FnOnce(&Path) -> io::Result<T>,
) -> io::Result<Saved<T>> {
    save_with(path, unreadable, load, || write(path, value))
}

/// Like `save`, for settings that write the file their own way.
#[cfg(desktop)]
pub(crate) fn save_with<T>(
    path: &Path,
    unreadable: &mut bool,
    load: impl FnOnce(&Path) -> io::Result<T>,
    write: impl FnOnce() -> io::Result<()>,
) -> io::Result<Saved<T>> {
    let mut saved = Saved::Written;
    if *unreadable && path.try_exists()? {
        let loaded = recover(path, load)?;
        *unreadable = false;
        match loaded {
            Some(loaded) => return Ok(Saved::Loaded(loaded)),
            None => saved = Saved::Replaced,
        }
    }
    write()?;
    *unreadable = false;
    Ok(saved)
}

/// Like `save`, for settings that drop the drawings and items they don't know. A file that has
/// some is first copied beside the new one as `name.newer-1.json`. Returns `Saved::outcome`.
#[cfg(desktop)]
pub(crate) fn save_items<T: Serialize>(
    path: &Path,
    value: &T,
    unreadable: &mut bool,
    load: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<(Option<T>, Option<&'static str>)> {
    let kept = !*unreadable && keep_newer(path, &load)?;
    let (loaded, message) = save(path, value, unreadable, load)?.outcome();
    let newer = "Saved. The settings from a newer version were kept beside the new file.";
    Ok((loaded, message.or(kept.then_some(newer))))
}

#[cfg(desktop)]
fn keep_newer<T: Serialize>(
    path: &Path,
    load: impl Fn(&Path) -> io::Result<T>,
) -> io::Result<bool> {
    /// Whether `known` still has everything in `raw`.
    fn covers(known: &Value, raw: &Value) -> bool {
        match (known, raw) {
            (_, Value::Null) => true,
            (Value::Object(known), Value::Object(raw)) => raw
                .iter()
                .all(|(key, raw)| covers(known.get(key).unwrap_or(&Value::Null), raw)),
            (Value::Array(known), Value::Array(raw)) => {
                known.len() == raw.len() && known.iter().zip(raw).all(|(a, b)| covers(a, b))
            }
            _ => known == raw,
        }
    }
    let raw = match read_limited::<Value>(path, FILE_LIMIT) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        raw => raw?,
    };
    let known = serde_json::to_value(load(path)?)?;
    if ["drawn", "items"]
        .iter()
        .all(|key| covers(&known[*key], &raw[*key]))
    {
        return Ok(false);
    }
    let bytes = fs::read(path)?;
    let mut number = 1;
    loop {
        let kept = path.with_extension(format!("newer-{number}.json"));
        match fs::read(&kept) {
            Ok(old) if old == bytes => return Ok(true),
            Ok(_) => number += 1,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return write_bytes(&kept, bytes, FILE_LIMIT).map(|()| true);
            }
            Err(error) => return Err(error),
        }
    }
}

pub(crate) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_bytes(path, serde_json::to_vec_pretty(value)?, FILE_LIMIT)
}

/// Writes a file without spaces that [`read_limited`] can read with the same limit.
#[cfg(desktop)]
pub(super) fn write_limited(path: &Path, value: &impl Serialize, limit: u64) -> io::Result<()> {
    write_bytes(path, serde_json::to_vec(value)?, limit)
}

/// Writes a file completely or not at all.
pub(crate) fn write_bytes(path: &Path, bytes: Vec<u8>, limit: u64) -> io::Result<()> {
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg(app)]
    {
        atomic_file::write(path, &bytes)
    }
    #[cfg(not(app))]
    {
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

/// Settings that are saved as soon as one of them changes.
#[cfg(desktop)]
pub(crate) struct Stored<T> {
    pub(crate) path: PathBuf,
    pub(crate) value: T,
    pub(crate) message: Option<&'static str>,
    pub(crate) unreadable: bool,
}

#[cfg(desktop)]
impl<T: Default + PartialEq + Serialize> Stored<T> {
    pub(crate) fn open(path: PathBuf, load: impl FnOnce(&Path) -> io::Result<T>) -> Self {
        let loaded = load(&path);
        let unreadable = loaded.is_err();
        Self {
            path,
            value: loaded.unwrap_or_default(),
            message: unreadable.then_some("Could not read the saved settings."),
            unreadable,
        }
    }

    /// Saves an edit and returns whether the value changed. If the first read failed and the
    /// file opens now, its value replaces the defaults and the edit is dropped.
    pub(crate) fn save(&mut self, next: T, load: impl FnOnce(&Path) -> io::Result<T>) -> bool {
        if next == self.value {
            return false;
        }
        let result = save(&self.path, &next, &mut self.unreadable, load);
        let changed = result.is_ok();
        self.message = match result {
            Ok(saved) => {
                let (loaded, message) = saved.outcome();
                self.value = loaded.unwrap_or(next);
                message
            }
            Err(_) if self.unreadable => Some("Could not read the saved settings. Try again."),
            Err(_) => Some("Could not save the settings."),
        };
        changed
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

    #[cfg(all(unix, desktop))]
    #[test]
    fn a_lock_is_free_again_while_programs_start() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let root = tempfile::tempdir().unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        let mut command = std::process::Command::new("true");
                        let _ = crate::platform::in_background(&mut command).status();
                    }
                });
            }
            let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let mut refused = 0;
            while std::time::Instant::now() < end {
                refused += usize::from(lock_directory(root.path(), "app.lock").is_err());
            }
            done.store(true, Ordering::Relaxed);
            assert_eq!(refused, 0);
        });
    }

    #[cfg(desktop)]
    #[test]
    fn saving_after_a_failed_read_keeps_or_loads_the_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("numbers.json");
        let mut unreadable = false;
        let try_save = |value, unreadable: &mut bool| {
            save::<Vec<u8>>(&path, &vec![value], unreadable, read).map_err(|error| error.kind())
        };
        assert_eq!(try_save(1, &mut unreadable), Ok(Saved::Written));

        let locked = crate::platform::testing::shut(&path);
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

    #[cfg(desktop)]
    #[test]
    fn a_newer_file_is_kept_once_before_its_items_are_dropped() {
        /// Knows the items that are numbers.
        fn load(path: &Path) -> io::Result<Value> {
            let mut value: Value = read_limited(path, FILE_LIMIT)?;
            if let Some(items) = value["items"].as_array_mut() {
                items.retain(Value::is_number);
            }
            value.as_object_mut().unwrap().remove("later");
            Ok(value)
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("layout.json");
        let kept = |number| root.path().join(format!("layout.newer-{number}.json"));
        let save = |text: &str| {
            fs::write(&path, text).unwrap();
            let next = serde_json::json!({"items": [1]});
            let (loaded, message) = save_items(&path, &next, &mut false, load).unwrap();
            assert!(loaded.is_none());
            assert_eq!(load(&path).unwrap(), next);
            message.is_some()
        };
        // Older files, and settings that never held items, leave no copy.
        for text in [
            "{}",
            r#"{"items":null,"later":2}"#,
            r#"{"items":[1,2],"later":2}"#,
        ] {
            assert!(!save(text), "{text}");
        }
        assert!(!kept(1).exists());

        let newer = r#"{"items":[1,{"style":"hologram"}]}"#;
        assert!(save(newer) && save(newer));
        assert_eq!(fs::read_to_string(kept(1)).unwrap(), newer);
        assert!(!kept(2).exists());
        assert!(save(r#"{"items":["other"]}"#));
        assert_eq!(fs::read_to_string(kept(1)).unwrap(), newer);
        assert!(kept(2).exists());
    }
}
