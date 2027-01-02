use super::{
    Device, Fault, Index, MAX_RETIRED, PUBLISHED_BYTES, Retired, Row, STORE_BYTES, Snapshot, Store,
    daily, schema, titles,
};
use crate::hub::uploads::{MAX_DEVICES, valid_device};
use crate::profile_json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const FILE: &str = "hub-fixed-ranges.json";
const FILE_LIMIT: u64 = 80 * 1024 * 1024;
const VERSION: u8 = 1;
const SCOPE_ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

pub(super) struct Storage {
    pub(super) path: PathBuf,
    pub(super) scope: OnceLock<Scope>,
    pub(super) secret: Arc<[u8]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    scope: Scope,
    ranges: Vec<Range>,
    #[serde(default)]
    retired: Retired,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    device: Value,
    observed_at: String,
    revision: String,
    index: Index,
    pages: Vec<Vec<Row>>,
    title_generation: Option<u64>,
}

#[derive(Serialize)]
struct Document<'a> {
    version: u8,
    scope: &'a Scope,
    ranges: Vec<Entry<'a>>,
    retired: &'a Retired,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Scope {
    salt: uuid::Uuid,
    verifier: [u8; 32],
}

impl Scope {
    pub(super) fn new(secret: &[u8]) -> Self {
        let salt = uuid::Uuid::new_v4();
        let mut verifier = [0; 32];
        ring::pbkdf2::derive(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            SCOPE_ROUNDS,
            salt.as_bytes(),
            secret,
            &mut verifier,
        );
        Self { salt, verifier }
    }

    pub(super) fn matches(&self, secret: &[u8]) -> bool {
        ring::pbkdf2::verify(
            ring::pbkdf2::PBKDF2_HMAC_SHA256,
            SCOPE_ROUNDS,
            self.salt.as_bytes(),
            secret,
            &self.verifier,
        )
        .is_ok()
    }
}

#[derive(Serialize)]
struct Entry<'a> {
    device: &'a Value,
    observed_at: &'a str,
    revision: &'a str,
    index: &'a Index,
    pages: Vec<&'a [Row]>,
    title_generation: Option<u64>,
}

impl<'a> Entry<'a> {
    fn new(snapshot: &'a Snapshot, device: &'a Value) -> Self {
        Self {
            device,
            observed_at: &snapshot.observed.stamp,
            revision: &snapshot.revision,
            index: &snapshot.index,
            pages: snapshot.pages.iter().map(AsRef::as_ref).collect(),
            title_generation: snapshot.title_generation,
        }
    }
}

impl Range {
    fn restore(self) -> Result<(Device, Snapshot), Fault> {
        let device = Device::restore_record(&self.device).ok_or(Fault::Malformed)?;
        let observed = device.fixed_observation().ok_or(Fault::Malformed)?;
        if observed.stamp != self.observed_at || !schema::valid_revision(&self.revision) {
            return Err(Fault::Malformed);
        }
        let total_pages = self.pages.len();
        let index = schema::admit_index(self.index, total_pages, &observed)?;
        let bytes = serde_json::to_vec(&index)
            .map_err(|_| Fault::Malformed)?
            .len();
        let mut snapshot = Snapshot {
            observed,
            revision: self.revision,
            index: Arc::new(index),
            pages: Vec::with_capacity(total_pages),
            total_pages,
            title_generation: self.title_generation,
            bytes,
            legacy: None,
        };
        for (page, rows) in self.pages.into_iter().enumerate() {
            let (rows, bytes) = schema::admit_rows(
                rows,
                snapshot.range_for_page(page),
                snapshot.observed.projects,
                snapshot.title_generation.is_some(),
            )?;
            snapshot.pages.push(rows.into());
            snapshot.bytes += bytes;
            if snapshot.bytes > STORE_BYTES {
                return Err(Fault::TooLarge);
            }
        }
        snapshot.check_details()?;
        if schema::is_daily(&snapshot.index) {
            snapshot.legacy = Some(daily::prepare(&snapshot)?);
        }
        if snapshot.storage_bytes() > STORE_BYTES {
            return Err(Fault::TooLarge);
        }
        Ok((device, snapshot))
    }
}

impl Storage {
    fn write(&self, ranges: Vec<Entry<'_>>, retired: &Retired) -> io::Result<()> {
        let bytes = serde_json::to_vec(&Document {
            version: VERSION,
            scope: self.scope(),
            ranges,
            retired,
        })?;
        profile_json::write_bytes(&self.path, bytes, FILE_LIMIT)
    }
}

impl Store {
    pub(in crate::hub) fn maintenance_needed(&self) -> bool {
        self.dirty
    }

    pub(in crate::hub) fn open(
        profile: Option<&Path>,
        secret: &Arc<[u8]>,
        titles: &titles::Store,
    ) -> (Self, Vec<Device>) {
        let Some(profile) = profile else {
            return (Self::default(), Vec::new());
        };
        Self::load(profile.with_file_name(FILE), secret, titles)
    }

    fn load(path: PathBuf, secret: &Arc<[u8]>, titles: &titles::Store) -> (Self, Vec<Device>) {
        let mut store = Self::default();
        let mut peers = Vec::new();
        let mut rewrite = false;
        let scope = match profile_json::read_limited::<Saved>(&path, FILE_LIMIT) {
            Ok(saved) if saved.version == VERSION && saved.scope.matches(secret) => {
                if saved.retired.len() <= 2 * MAX_DEVICES {
                    store.retired = saved
                        .retired
                        .into_iter()
                        .filter(|(id, (_, revisions))| {
                            valid_device(id)
                                && revisions.len() <= MAX_RETIRED
                                && revisions
                                    .iter()
                                    .all(|revision| schema::valid_revision(revision))
                        })
                        .collect();
                }
                if saved.ranges.len() <= MAX_DEVICES {
                    let mut used = 0;
                    for range in saved.ranges {
                        let Ok((device, snapshot)) = range.restore() else {
                            continue;
                        };
                        let id = device.id().to_owned();
                        if store.current.contains_key(&id)
                            || used + snapshot.storage_bytes() > PUBLISHED_BYTES
                        {
                            continue;
                        }
                        used += snapshot.storage_bytes();
                        let revoked = snapshot
                            .title_generation
                            .is_some_and(|generation| !titles.permits(&id, Some(generation)));
                        store
                            .retained
                            .insert(id.clone(), Arc::new(device.retained_record()));
                        store.current.insert(id.clone(), snapshot);
                        rewrite |= revoked && store.revoke_titles(&id);
                        if store.current.contains_key(&id) {
                            peers.push(device);
                        }
                    }
                }
                Some(saved.scope)
            }
            Ok(saved) if saved.version == VERSION => {
                rewrite = true;
                None
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            result => {
                // Damage, or another version. The devices send their ranges again.
                let other = result
                    .map_or_else(|error| error.kind() == io::ErrorKind::InvalidData, |_| true);
                if other && crate::profile_json::set_aside(&path).is_ok() {
                    crate::output::warn(
                        "Could not read the Hub's retained fixed ranges. The file was renamed.",
                    );
                } else {
                    store.unreadable = true;
                    crate::output::warn(
                        "Could not read the Hub's retained fixed ranges. Using memory until restart.",
                    );
                }
                None
            }
        };
        store.storage = Some(Arc::new(Storage {
            path,
            scope: scope.map_or_else(OnceLock::new, OnceLock::from),
            secret: Arc::clone(secret),
        }));
        if rewrite {
            store.flush_on_open_or_rotation();
        }
        (store, peers)
    }

    pub(in crate::hub) fn rotate(&mut self, secret: &Arc<[u8]>) {
        *self = Self {
            storage: self.storage.take(),
            unreadable: self.unreadable,
            ..Self::default()
        };
        if let Some(storage) = &self.storage {
            let path = storage.path.clone();
            let exists = storage.scope.get().is_some() || path.exists();
            self.storage = Some(Arc::new(Storage {
                path,
                secret: Arc::clone(secret),
                scope: OnceLock::new(),
            }));
            if exists && !self.unreadable {
                self.flush_on_open_or_rotation();
            }
        }
    }

    pub(in crate::hub) fn remove_durable(&mut self, id: &str) -> Result<(), Fault> {
        if self.unreadable {
            return Err(Fault::Unavailable);
        }
        if self.retained.contains_key(id) || self.retired.contains_key(id) || self.dirty {
            self.edit(|next| next.forget(id))
        } else {
            self.forget(id);
            Ok(())
        }
    }

    pub(in crate::hub) fn refresh_device(&mut self, device: &Device) -> Result<(), Fault> {
        if let Some(record) = self.changed_record(device) {
            self.edit(|next| {
                next.retained.insert(device.id().to_owned(), record);
            })?;
        }
        Ok(())
    }

    pub(in crate::hub) fn update_producer(
        &mut self,
        device: &Device,
        without_pages: bool,
        evictions: &[&str],
    ) -> Result<(), Fault> {
        let id = device.id();
        let observation = device.fixed_observation();
        let drops_publication = without_pages || self.changes_observation(id, observation.as_ref());
        let updated = (!drops_publication)
            .then(|| self.changed_record(device))
            .flatten();
        let removes_saved = |id| self.retained.contains_key(id) || self.retired.contains_key(id);
        let durable = updated.is_some()
            || self.dirty
            || (drops_publication && removes_saved(id))
            || self.retired.get(id).is_some_and(|(date, _)| {
                observation
                    .as_ref()
                    .is_some_and(|value| value.instant > *date)
            })
            || evictions.iter().copied().any(removes_saved);
        let apply = |next: &mut Self| {
            for evicted in evictions {
                next.forget(evicted);
            }
            if without_pages {
                next.forget(id);
            } else {
                next.retain_observation(id, observation.as_ref(), device.shares_titles());
            }
            if let Some(updated) = updated {
                next.retained.insert(id.to_owned(), updated);
            }
        };
        if durable {
            self.edit(apply)
        } else {
            apply(self);
            Ok(())
        }
    }

    fn changed_record(&self, device: &Device) -> Option<Arc<Value>> {
        let previous = self.retained.get(device.id())?;
        let record = device.retained_record();
        // New limits alone aren't worth writing all pages again.
        fn published(record: &Value) -> Vec<(&String, &Value)> {
            let fields = record.as_object().into_iter().flatten();
            fields
                .filter(|(name, _)| !["receivedAt", "limits"].contains(&name.as_str()))
                .collect()
        }
        (published(&record) != published(previous)).then(|| Arc::new(record))
    }

    pub(in crate::hub) fn revoke_and_flush(&mut self, device: &str) -> Result<(), Fault> {
        if self.revoke_titles(device) || self.dirty || self.unreadable {
            self.flush()?;
        }
        Ok(())
    }

    pub(in crate::hub) fn retry_flush(&mut self) -> Result<(), Fault> {
        if self.dirty || self.unreadable {
            self.flush()?;
        }
        Ok(())
    }

    pub(super) fn edit(&mut self, apply: impl FnOnce(&mut Self)) -> Result<(), Fault> {
        if self.storage.is_none() || self.unreadable {
            apply(self);
        } else {
            let mut next = self.clone();
            apply(&mut next);
            next.flush()?;
            *self = next;
        }
        Ok(())
    }

    fn flush_on_open_or_rotation(&mut self) {
        if self.flush().is_err() {
            crate::output::warn("Could not save the Hub's retained fixed ranges.");
        }
    }

    fn flush(&mut self) -> Result<(), Fault> {
        if self.unreadable {
            return Err(Fault::Unavailable);
        }
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let entries = self
            .current
            .iter()
            .filter_map(|(id, snapshot)| Some(Entry::new(snapshot, self.retained.get(id)?)))
            .collect();
        let result = storage
            .write(entries, &self.retired)
            .map_err(|_| Fault::Unavailable);
        self.dirty = result.is_err();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Admission, ReadQuery};
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::time::Instant;

    const DEVICE: &str = "range-fixture";
    const PENDING: &str = "incomplete-fixture";
    const REVISION: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const REPLACEMENT: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const SECRET: &[u8] = b"generated-first-hub-secret";

    fn open(path: &Path, titles: &titles::Store) -> (Store, Vec<Device>) {
        Store::open(Some(path), &Arc::from(SECRET), titles)
    }

    fn device(id: &str) -> Device {
        Device::new(
            id,
            &json!({
                "updatedAt": "2026-12-14T15:00:00+00:00",
                "periodWindows": {"today": {"key": "2026-12-14", "endsAt": "2026-12-15T00:00:00Z"}, "timeZone": "UTC"},
                "today": {"totalTokens": 7},
                "history": {"daily": [{"date": "2026-12-14", "tokens": 7, "cost": 0.03}]},
                "limits": {},
            }),
            "2026-12-14T15:01:00Z".parse().unwrap(),
        )
    }

    fn page(device: &Device, revision: &str, daily: bool, complete: bool) -> schema::Page {
        let observed = device.fixed_observation().unwrap();
        let key = if daily {
            observed.day.to_string()
        } else {
            "last7".into()
        };
        let count = if complete { 1 } else { 2 };
        let mut ranges = if daily {
            schema::day_keys(observed.day)
                .map(|day| {
                    let key = day.to_string();
                    (
                        key.clone(),
                        json!({"start":key,"end":key,"totals":{"totalTokens":0},
                    "sessions":0,"projects":0,"firstPage":0,"pageCount":0}),
                    )
                })
                .collect::<serde_json::Map<_, _>>()
        } else {
            serde_json::Map::new()
        };
        ranges.insert(key.clone(), json!({
            "start": if daily { "2026-12-14" } else { "2026-12-08" }, "end": "2026-12-14",
            "totals": {"totalTokens":7}, "sessions":count, "projects":0, "firstPage":0,"pageCount":count,
        }));
        serde_json::from_value(json!({
            "observedAt":observed.stamp, "revision":revision, "page":0, "ranges":ranges,
            "totalPages":count, "rows":[[key,"sessions","codex:sample", {
                "client":"codex","sessionId":"sample","totalTokens":7,
                "title":"Generated title","preview":"Generated private preview"
            }]],
        }))
        .unwrap()
    }

    fn submit(
        store: &mut Store,
        device: &Device,
        page: schema::Page,
        title: Option<u64>,
    ) -> Result<bool, Fault> {
        let now = Instant::now();
        let id = device.id();
        let observed = device.fixed_observation().unwrap();
        match store.stage(id, &observed, page, title, now)? {
            Admission::Ready(complete) => Ok(complete),
            Admission::Named(snapshot) => store.publish(id, snapshot, Some(device)).map(|()| true),
            Admission::Daily(snapshot) => {
                let legacy = daily::prepare(&snapshot);
                store
                    .publish_daily(id, snapshot, legacy, now, Some(device))
                    .map(|()| true)
            }
        }
    }

    fn named_page(revision: &str) -> ReadQuery {
        ReadQuery {
            device_id: None,
            revision: Some(revision.into()),
            page: Some("0".into()),
            daily: None,
        }
    }

    #[test]
    fn restores_both_views_without_restoring_stages_or_stale_credentials() {
        for daily in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("settings.json");
            let titles = titles::Store::default();
            let published = device(DEVICE);
            let pending = device(PENDING);
            let (mut store, _) = open(&path, &titles);
            assert_eq!(
                submit(
                    &mut store,
                    &pending,
                    page(&pending, REVISION, false, false),
                    None
                ),
                Ok(false)
            );
            assert_eq!(
                submit(
                    &mut store,
                    &published,
                    page(&published, REVISION, daily, true),
                    None
                ),
                Ok(true)
            );
            let expected = store.get(DEVICE, &named_page(REVISION)).unwrap();
            drop(store);

            let (store, devices) = open(&path, &titles);
            assert_eq!(devices.len(), 1);
            assert_eq!(
                devices[0].fixed_observation(),
                published.fixed_observation()
            );
            assert_eq!(devices[0].received_at(), published.received_at());
            assert_eq!(
                devices[0].retained_record()["history"]["daily"][0]["tokens"],
                7
            );
            assert_eq!(store.get(DEVICE, &named_page(REVISION)).unwrap(), expected);
            assert_eq!(store.revision(PENDING), None);
            assert!(store.stages.is_empty());
            if daily {
                let mut query = named_page(REVISION);
                query.daily = Some("1".into());
                assert_eq!(
                    store.get(DEVICE, &query).unwrap()["rows"][0][0],
                    "2026-12-14"
                );
            }
            let other: Arc<[u8]> = Arc::from(b"generated-other-secret".as_slice());
            let (replaced, devices) = Store::open(Some(&path), &other, &titles);
            assert!(devices.is_empty());
            assert_eq!(replaced.revision(DEVICE), None);
            assert!(open(&path, &titles).1.is_empty());
        }
    }

    #[test]
    fn a_failed_write_keeps_the_last_complete_range_and_allows_retries() {
        for daily in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("settings.json");
            let database = root.path().join(FILE);
            let backup = root.path().join("fixture-backup.json");
            let titles = titles::Store::default();
            let published = device(DEVICE);
            let (mut store, _) = open(&path, &titles);
            assert_eq!(
                submit(
                    &mut store,
                    &published,
                    page(&published, REVISION, daily, true),
                    None
                ),
                Ok(true)
            );
            let first = || page(&published, REPLACEMENT, daily, false);
            let last = || {
                let mut page = first();
                page.page = 1;
                page.ranges = None;
                page.total_pages = None;
                page.rows[0].2 = "codex:second".into();
                page.rows[0].3["sessionId"] = "second".into();
                page
            };
            assert_eq!(submit(&mut store, &published, first(), None), Ok(false));
            fs::rename(&database, &backup).unwrap();
            fs::create_dir(&database).unwrap();
            assert_eq!(
                submit(&mut store, &published, last(), None),
                Err(Fault::Unavailable)
            );
            assert_eq!(store.revision(DEVICE), Some(REVISION));
            assert!(store.remove_durable(DEVICE).is_err());
            fs::remove_dir(&database).unwrap();
            fs::rename(&backup, &database).unwrap();
            if daily {
                assert_eq!(submit(&mut store, &published, first(), None), Ok(false));
            }
            assert_eq!(submit(&mut store, &published, last(), None), Ok(true));
            assert_eq!(open(&path, &titles).0.revision(DEVICE), Some(REPLACEMENT));
            store.remove_durable(DEVICE).unwrap();
            assert!(open(&path, &titles).1.is_empty());
        }
    }

    #[test]
    fn keeps_same_observation_corrections_and_rejects_retired_revisions_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let database = root.path().join(FILE);
        let backup = root.path().join("fixture-backup.json");
        let titles = titles::Store::default();
        let published = device(DEVICE);
        let (mut store, _) = open(&path, &titles);
        for revision in [REVISION, REPLACEMENT] {
            assert_eq!(
                submit(
                    &mut store,
                    &published,
                    page(&published, revision, false, true),
                    None
                ),
                Ok(true)
            );
        }
        let mut correction = published.retained_record();
        correction["history"] = Value::Null;
        correction["periods"]["today"]["totalTokens"] = 8.into();
        let corrected = Device::restore_record(&correction).unwrap();

        fs::rename(&database, &backup).unwrap();
        fs::create_dir(&database).unwrap();
        assert_eq!(
            store.update_producer(&corrected, false, &[]),
            Err(Fault::Unavailable)
        );
        assert_eq!(store.retained[DEVICE]["history"]["daily"][0]["tokens"], 7);
        fs::remove_dir(&database).unwrap();
        fs::rename(&backup, &database).unwrap();
        store.update_producer(&corrected, false, &[]).unwrap();
        let (mut restored, devices) = open(&path, &titles);
        assert_eq!(devices.len(), 1);
        let record = devices[0].retained_record();
        assert!(record.get("history").is_none());
        assert_eq!(record["periods"]["today"]["totalTokens"], 8);
        assert_eq!(restored.revision(DEVICE), Some(REPLACEMENT));
        assert_eq!(
            submit(
                &mut restored,
                &corrected,
                page(&corrected, REVISION, false, true),
                None
            ),
            Err(Fault::Conflict)
        );
    }

    #[test]
    fn restoring_daily_pages_rechecks_title_consent() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        profile_json::write(
            &root.path().join(titles::FILE),
            &json!({
                "version":1, "devices": { (DEVICE): {"enabled":true,"generation":1} },
            }),
        )
        .unwrap();
        let published = device(DEVICE);
        let titles = titles::Store::open(Some(root.path()), true);
        assert!(titles.permits(DEVICE, Some(1)));
        let (mut store, _) = open(&path, &titles);
        assert_eq!(
            submit(
                &mut store,
                &published,
                page(&published, REVISION, true, true),
                Some(1)
            ),
            Ok(true)
        );
        let bytes = fs::read_to_string(root.path().join(FILE)).unwrap();
        assert!(bytes.contains("Generated title"));
        assert!(!bytes.contains("Generated private preview"));
        drop(store);
        assert_eq!(open(&path, &titles).0.revision(DEVICE), Some(REVISION));

        let revoked = titles::Store::open(Some(root.path()), false);
        let (store, devices) = open(&path, &revoked);
        assert_eq!(devices.len(), 1);
        let revision = store.revision(DEVICE).unwrap();
        assert_ne!(revision, REVISION);
        assert!(
            store.get(DEVICE, &named_page(revision)).unwrap()["rows"][0][3]
                .get("title")
                .is_none()
        );
        assert!(
            !fs::read_to_string(root.path().join(FILE))
                .unwrap()
                .contains("Generated title")
        );
    }

    #[test]
    fn retrying_a_title_scrub_keeps_the_redacted_page_layout_on_restart() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        profile_json::write(
            &root.path().join(titles::FILE),
            &json!({
                "version":1, "devices": { (DEVICE): {"enabled":true,"generation":1} },
            }),
        )
        .unwrap();
        let published = device(DEVICE);
        let titles = titles::Store::open(Some(root.path()), true);
        let (mut store, _) = open(&path, &titles);
        let day = published.fixed_observation().unwrap().day;
        let mut first = page(&published, REVISION, true, false);
        let entry = first
            .ranges
            .as_mut()
            .unwrap()
            .get_mut(&schema::Key::Date(day))
            .unwrap();
        entry.sessions = 1600;
        entry.totals["totalTokens"] = 1600.into();
        let title = "界".repeat(120);
        let rows = |start: usize| {
            (start..start + 800)
                .map(|index| {
                    let session = format!("sample-{index:04}");
                    Row(
                        schema::Key::Date(day),
                        schema::Kind::Sessions,
                        format!("codex:{session}"),
                        json!({
                            "client":"codex","sessionId":session,"totalTokens":1,"title":title,
                        }),
                    )
                })
                .collect()
        };
        first.rows = rows(0);
        let second = schema::Page {
            observed_at: first.observed_at.clone(),
            page: 1,
            revision: REVISION.into(),
            rows: rows(800),
            ranges: None,
            total_pages: None,
            session_title_sync_generation: None,
        };
        assert_eq!(submit(&mut store, &published, first, Some(1)), Ok(false));
        assert_eq!(submit(&mut store, &published, second, Some(1)), Ok(true));
        let index = ReadQuery {
            device_id: None,
            revision: None,
            page: None,
            daily: None,
        };
        assert_eq!(
            store.get(DEVICE, &index).unwrap()["ranges"]["week"]["pageCount"],
            2
        );

        let revoked = titles::Store::open(Some(root.path()), false);
        let database = root.path().join(FILE);
        let backup = root.path().join("fixture-backup.json");
        fs::rename(&database, &backup).unwrap();
        fs::create_dir(&database).unwrap();
        assert_eq!(store.revoke_and_flush(DEVICE), Err(Fault::Unavailable));
        let redacted = store.get(DEVICE, &index).unwrap();
        assert_eq!(redacted["ranges"]["week"]["pageCount"], 1);
        let revision = redacted["revision"].as_str().unwrap();
        assert_ne!(revision, REVISION);
        assert_eq!(store.retry_flush(), Err(Fault::Unavailable));
        fs::remove_dir(&database).unwrap();
        fs::rename(&backup, &database).unwrap();
        store.retry_flush().unwrap();

        let (restored, devices) = open(&path, &revoked);
        assert_eq!(devices.len(), 1);
        assert_eq!(restored.get(DEVICE, &index).unwrap(), redacted);
        assert_eq!(
            restored.get(DEVICE, &named_page(revision)),
            store.get(DEVICE, &named_page(revision))
        );
        assert!(!fs::read_to_string(&database).unwrap().contains("界界界"));
        assert!(restored.retired[DEVICE].1.iter().any(|old| old == REVISION));
    }

    #[test]
    fn a_damaged_or_newer_file_is_renamed_and_blocks_nothing() {
        for bytes in [r#"{"version":1,"#, r#"{"version":9,"ranges":{},"other":1}"#] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("settings.json");
            let database = root.path().join(FILE);
            fs::write(&database, bytes).unwrap();
            let titles = titles::Store::open(Some(root.path()), true);
            let (mut store, devices) = open(&path, &titles);
            assert!(devices.is_empty() && !database.exists());
            let kept = profile_json::unreadable(&database).unwrap();
            assert!(kept.to_string_lossy().ends_with("unreadable-2.json"));
            let other = device("other-device");
            let page = page(&other, REVISION, false, true);
            assert_eq!(submit(&mut store, &other, page, None), Ok(true));
            store.revoke_and_flush(other.id()).unwrap();
            assert!(database.exists());
            store.remove_durable(other.id()).unwrap();
        }
    }

    #[test]
    fn restarts_after_unreadable_storage_and_scrubs_titles_without_losing_other_devices() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        let database = root.path().join(FILE);
        let backup = root.path().join("fixture-backup.json");
        profile_json::write(
            &root.path().join(titles::FILE),
            &json!({
                "version":1, "devices": { (DEVICE): {"enabled":true,"generation":1} },
            }),
        )
        .unwrap();
        let titles = titles::Store::open(Some(root.path()), true);
        let titled = device(DEVICE);
        let other = device("other-device");
        let (mut store, _) = open(&path, &titles);
        assert_eq!(
            submit(
                &mut store,
                &titled,
                page(&titled, REVISION, true, true),
                Some(1)
            ),
            Ok(true)
        );
        assert_eq!(
            submit(
                &mut store,
                &other,
                page(&other, REVISION, false, true),
                None
            ),
            Ok(true)
        );
        let other_page = store.get(other.id(), &named_page(REVISION)).unwrap();
        drop(store);

        fs::rename(&database, &backup).unwrap();
        fs::create_dir(&database).unwrap();
        let revoked = titles::Store::open(Some(root.path()), false);
        let (mut locked, devices) = open(&path, &revoked);
        assert!(devices.is_empty());
        assert_eq!(locked.retry_flush(), Err(Fault::Unavailable));
        fs::remove_dir(&database).unwrap();
        fs::rename(&backup, &database).unwrap();
        let restored_bytes = fs::read(&database).unwrap();
        assert_eq!(locked.retry_flush(), Err(Fault::Unavailable));
        assert_eq!(locked.remove_durable(other.id()), Err(Fault::Unavailable));
        assert_eq!(
            locked.revoke_and_flush(titled.id()),
            Err(Fault::Unavailable)
        );
        locked.rotate(&Arc::from(&b"another-fixture-secret"[..]));
        assert_eq!(fs::read(&database).unwrap(), restored_bytes);

        let (mut store, peers) = open(&path, &revoked);
        assert_eq!(peers.len(), 2);
        store.retry_flush().unwrap();
        assert_eq!(
            store.get(other.id(), &named_page(REVISION)).unwrap(),
            other_page
        );
        assert_ne!(store.revision(DEVICE), Some(REVISION));
        assert!(
            !fs::read_to_string(&database)
                .unwrap()
                .contains("Generated title")
        );
    }
}
