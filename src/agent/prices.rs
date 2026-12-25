//! The prices that the desktop app has on this computer, for the scans of the agent.

use crate::profile_json;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What **Refresh prices** in the app downloads.
const CATALOGS: [&str; 3] = [
    "pricing-litellm.json",
    "pricing-openrouter.json",
    "pricing-models-dev.json",
];
/// The rates that someone entered in the app.
const CUSTOM: &str = "custom-pricing.json";
/// The digests of the rates that were last copied from the app. Any others were written by hand
/// and stay.
const FROM_APP: &str = "custom-pricing.from-app";
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Where the scanner of the app keeps its files. `folder` is the one for this user.
pub(super) fn app_cache(folder: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        Some(folder.parent()?.join("tokscale"))
    } else {
        Some(folder.join("tokscale"))
    }
}

/// Copies what the app has newer. Nothing is downloaded, and without the app nothing changes.
pub(super) fn update(app: &Path, cache: &Path) {
    // The scanner works without prices too, so the next scan tries again.
    for name in CATALOGS {
        let _ = copy_newer(
            &app.join("cache").join(name),
            &cache.join("cache").join(name),
        );
    }
    let _ = update_rates(app, cache);
}

/// Copies the rates of the app, and removes that copy once the app has none.
fn update_rates(app: &Path, cache: &Path) -> io::Result<()> {
    let (from, rates, note) = (app.join(CUSTOM), cache.join(CUSTOM), cache.join(FROM_APP));
    let digest = |bytes: &[u8]| format!("{:x}\n", Sha256::digest(bytes));
    let known = match fs::read(&rates) {
        Ok(bytes) => {
            let known = digest(&bytes);
            if !fs::read_to_string(&note).is_ok_and(|copied| copied.contains(&known)) {
                return Ok(());
            }
            known
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    if !known.is_empty() && app.is_dir() && !from.try_exists()? {
        fs::remove_file(&rates)?;
        return fs::remove_file(&note);
    }
    if let Some((bytes, time)) = newer(&from, &rates)? {
        // The note has both digests, so the rates are known even if this ends before the copy.
        fs::write(&note, known + &digest(&bytes))?;
        put(&rates, bytes, time)?;
    }
    Ok(())
}

fn changed(path: &Path) -> io::Result<SystemTime> {
    fs::metadata(path)?.modified()
}

fn copy_newer(from: &Path, to: &Path) -> io::Result<()> {
    match newer(from, to)? {
        Some((bytes, time)) => put(to, bytes, time),
        None => Ok(()),
    }
}

/// The whole file and its time, if it is newer.
fn newer(from: &Path, to: &Path) -> io::Result<Option<(Vec<u8>, SystemTime)>> {
    let time = changed(from)?;
    if changed(to).is_ok_and(|known| known >= time) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let file = File::open(from)?;
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    // The app can be writing it now.
    if bytes.len() as u64 > MAX_BYTES
        || serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some((bytes, time)))
}

fn put(to: &Path, bytes: Vec<u8>, time: SystemTime) -> io::Result<()> {
    profile_json::write_bytes(to, bytes, MAX_BYTES)?;
    // A change in the app while this was read is newer than the copy.
    File::options().write(true).open(to)?.set_modified(time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn newer_prices_of_the_app_are_copied_and_own_rates_stay() {
        let root = tempfile::tempdir().unwrap();
        let (app, cache) = (root.path().join("app"), root.path().join("agent"));
        fs::create_dir_all(&cache).unwrap();
        // Without the app there is nothing to copy.
        update(&app, &cache);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);

        fs::create_dir_all(app.join("cache")).unwrap();
        let start = SystemTime::now() - Duration::from_secs(60);
        let put = |path: &Path, text: &str, seconds| {
            fs::write(path, text).unwrap();
            let file = File::options().write(true).open(path).unwrap();
            let time = start + Duration::from_secs(seconds);
            file.set_modified(time).unwrap();
        };
        let catalog = Path::new("cache/pricing-litellm.json");
        put(&app.join(catalog), r#"{"data":1}"#, 0);
        put(&app.join("cache/session.json"), "{}", 0);
        put(&app.join(CUSTOM), r#"{"models":1}"#, 0);
        let read = |path: &Path| fs::read_to_string(cache.join(path)).unwrap();
        update(&app, &cache);
        assert_eq!(read(catalog), r#"{"data":1}"#);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":1}"#);
        assert!(!cache.join("cache/session.json").exists());

        // A half-written file waits. The next scan gets the whole one, also with other rates.
        put(&app.join(catalog), r#"{"da"#, 10);
        put(&app.join(CUSTOM), r#"{"models":2}"#, 10);
        update(&app, &cache);
        assert_eq!(read(catalog), r#"{"data":1}"#);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":2}"#);
        put(&app.join(catalog), r#"{"data":2}"#, 10);
        update(&app, &cache);
        assert_eq!(read(catalog), r#"{"data":2}"#);

        // Prices that the agent got later in another way, and rates written by hand, stay.
        put(&cache.join(catalog), r#"{"data":3}"#, 20);
        put(&cache.join(CUSTOM), r#"{"models":3}"#, 0);
        put(&app.join(CUSTOM), r#"{"models":4}"#, 30);
        update(&app, &cache);
        assert_eq!(read(catalog), r#"{"data":3}"#);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":3}"#);
        // They stay without the rates of the app too, and a copy goes with them.
        fs::remove_file(app.join(CUSTOM)).unwrap();
        update(&app, &cache);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":3}"#);
        fs::remove_file(cache.join(CUSTOM)).unwrap();
        put(&app.join(CUSTOM), r#"{"models":5}"#, 40);
        update(&app, &cache);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":5}"#);
        // Without its folder the app says nothing about its rates.
        let away = root.path().join("away");
        fs::rename(&app, &away).unwrap();
        update(&app, &cache);
        assert!(cache.join(CUSTOM).exists());
        fs::rename(&away, &app).unwrap();
        fs::remove_file(app.join(CUSTOM)).unwrap();
        update(&app, &cache);
        assert!(!cache.join(CUSTOM).exists() && !cache.join(FROM_APP).exists());
        assert_eq!(read(catalog), r#"{"data":3}"#);
    }
}
