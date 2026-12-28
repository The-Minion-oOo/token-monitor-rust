//! Scheduling for the optional desktop pricing catalog download.

use crate::profile_json;
use crate::scanner_report::PRICE_CATALOG_FILES;
use serde::Deserialize;
use serde::de::IgnoredAny;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(super) const INTERVAL: Duration = Duration::from_secs(60 * 60);
pub(super) const RETRY: Duration = Duration::from_secs(5 * 60);
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Catalog {
    timestamp: u64,
    data: Option<IgnoredAny>,
}

/// The next expiry of the three complete catalogs. An absent or damaged one is due now.
pub(super) fn fresh_for(cache: &Path, now: SystemTime) -> Duration {
    PRICE_CATALOG_FILES
        .into_iter()
        .map(|name| {
            let file = cache.join("cache").join(name);
            let Ok(catalog) = profile_json::read_limited::<Catalog>(&file, MAX_BYTES) else {
                return Duration::ZERO;
            };
            if catalog.data.is_none() {
                return Duration::ZERO;
            }
            UNIX_EPOCH
                .checked_add(Duration::from_secs(catalog.timestamp))
                .and_then(|stamp| now.duration_since(stamp).ok())
                .map_or(Duration::ZERO, |age| INTERVAL.saturating_sub(age))
        })
        .min()
        .unwrap_or(Duration::ZERO)
}

pub(super) fn revision(cache: &Path) -> [Option<(SystemTime, u64)>; 3] {
    PRICE_CATALOG_FILES.map(|name| {
        let metadata = cache.join("cache").join(name).metadata().ok()?;
        Some((metadata.modified().ok()?, metadata.len()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_catalog_to_expire_sets_the_refresh_time() {
        let profile = tempfile::tempdir().unwrap();
        let cache = profile.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(10_000);
        assert_eq!(fresh_for(profile.path(), now), Duration::ZERO);
        for name in PRICE_CATALOG_FILES {
            std::fs::write(cache.join(name), r#"{"timestamp":9000,"data":{}}"#).unwrap();
        }
        let complete = revision(profile.path());
        assert_eq!(fresh_for(profile.path(), now), Duration::from_secs(2600));
        let oldest = cache.join(PRICE_CATALOG_FILES[0]);
        std::fs::write(&oldest, r#"{"timestamp":7000,"data":{}}"#).unwrap();
        assert_eq!(fresh_for(profile.path(), now), Duration::from_secs(600));
        std::fs::write(&oldest, r#"{"timestamp":9000,"data":null}"#).unwrap();
        assert_eq!(fresh_for(profile.path(), now), Duration::ZERO);
        assert_ne!(revision(profile.path()), complete);
        std::fs::write(&oldest, r#"{"timestamp":11000,"data":{}}"#).unwrap();
        assert_eq!(fresh_for(profile.path(), now), Duration::ZERO);
    }
}
