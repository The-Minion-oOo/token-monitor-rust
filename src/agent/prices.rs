//! The prices that the desktop app has on this computer, for the scans of the agent.

use crate::profile_json;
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
/// Beside rates that came from the app. Without it, they were put there by hand and stay.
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
    let (rates, note) = (cache.join(CUSTOM), cache.join(FROM_APP));
    let own = rates.exists() && !note.exists();
    if !own && app.join(CUSTOM).is_file() && fs::write(&note, []).is_ok() {
        let _ = copy_newer(&app.join(CUSTOM), &rates);
    }
}

fn changed(path: &Path) -> io::Result<SystemTime> {
    fs::metadata(path)?.modified()
}

fn copy_newer(from: &Path, to: &Path) -> io::Result<()> {
    let time = changed(from)?;
    if changed(to).is_ok_and(|known| known >= time) {
        return Ok(());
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
        fs::remove_file(cache.join(FROM_APP)).unwrap();
        put(&cache.join(CUSTOM), r#"{"models":3}"#, 0);
        put(&app.join(CUSTOM), r#"{"models":4}"#, 30);
        update(&app, &cache);
        assert_eq!(read(catalog), r#"{"data":3}"#);
        assert_eq!(read(Path::new(CUSTOM)), r#"{"models":3}"#);
    }
}
