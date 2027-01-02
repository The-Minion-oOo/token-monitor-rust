//! The devices that have no pages, so that they are still there after a restart. Those with pages
//! are saved with them.

use super::persistence::{Scope, Storage};
use super::{Fault, Store};
use crate::hub::devices::Device;
use crate::hub::uploads::{MAX_DEVICES, valid_device};
use crate::profile_json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FILE: &str = "hub-devices.json";
const FILE_LIMIT: u64 = 80 * 1024 * 1024;
const VERSION: u8 = 1;
/// A device that uploads all the time isn't written each time.
const PAUSE: Duration = Duration::from_secs(5 * 60);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    version: u8,
    scope: Scope,
    devices: Vec<Value>,
}

#[derive(Serialize)]
struct Document<'a> {
    version: u8,
    scope: &'a Scope,
    devices: &'a [Value],
}

#[derive(Default)]
pub(in crate::hub) struct Kept {
    /// What each device in the file shares beyond its totals.
    saved: BTreeMap<String, [bool; 2]>,
    changed: bool,
    /// A device isn't in the file yet, so the pause doesn't count.
    new: bool,
    written: Option<Instant>,
}

impl Storage {
    fn kept(&self) -> PathBuf {
        self.path.with_file_name(FILE)
    }
}

impl Kept {
    pub(in crate::hub) fn open(ranges: &Store) -> (Self, Vec<Device>) {
        let mut kept = Self::default();
        let Some(storage) = ranges.storage.as_ref() else {
            return (kept, Vec::new());
        };
        let path = storage.kept();
        let records = match profile_json::read_limited::<Saved>(&path, FILE_LIMIT) {
            Ok(saved) if saved.version == VERSION && storage.takes(&saved.scope) => saved.devices,
            // They came with another secret.
            Ok(saved) if saved.version == VERSION => {
                kept.changed = true;
                Vec::new()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            _ => {
                let _ = profile_json::set_aside(&path);
                crate::output::warn("Could not read the Hub's saved devices.");
                Vec::new()
            }
        };
        let mut devices = Vec::new();
        for record in records.iter().take(MAX_DEVICES) {
            let id = record["deviceId"].as_str().unwrap_or_default();
            if valid_device(id)
                && !kept.saved.contains_key(id)
                && let Some(device) = Device::restore(record)
            {
                kept.saved.insert(id.to_owned(), device.shares());
                if ranges.revision(id).is_none() {
                    devices.push(device);
                }
            }
        }
        (kept, devices)
    }

    pub(in crate::hub) fn change(&mut self, ranges: &Store, id: &str) {
        self.changed = true;
        self.new |= !self.has(id) && ranges.revision(id).is_none();
    }

    pub(in crate::hub) fn changed(&self) -> bool {
        self.changed
    }

    pub(in crate::hub) fn due(&self) -> bool {
        self.changed && (self.new || self.written.is_none_or(|at| at.elapsed() >= PAUSE))
    }

    pub(in crate::hub) fn has(&self, id: &str) -> bool {
        self.saved.contains_key(id)
    }

    /// Whether the file says more about a device than it shares now.
    pub(in crate::hub) fn has_more_than(&self, device: &Device) -> bool {
        self.saved.get(device.id()).is_some_and(|saved| {
            saved
                .iter()
                .zip(device.shares())
                .any(|(saved, now)| *saved && !now)
        })
    }

    pub(in crate::hub) fn write<'a>(
        &mut self,
        ranges: &Store,
        devices: impl Iterator<Item = &'a Device>,
    ) -> Result<(), Fault> {
        let Some(storage) = ranges.storage.as_ref() else {
            self.changed = false;
            return Ok(());
        };
        let devices = devices.filter(|device| ranges.revision(device.id()).is_none());
        let devices: Vec<_> = devices.collect();
        let records: Vec<_> = devices
            .iter()
            .map(|device| device.retained_record())
            .collect();
        self.written = Some(Instant::now());
        self.changed = true;
        self.new = false;
        if records.is_empty() {
            match std::fs::remove_file(storage.kept()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    return Err(Fault::Unavailable);
                }
                _ => {}
            }
        } else {
            let bytes = serde_json::to_vec(&Document {
                version: VERSION,
                scope: storage.scope(),
                devices: &records,
            });
            let bytes = bytes.map_err(|_| Fault::Unavailable)?;
            profile_json::write_bytes(&storage.kept(), bytes, FILE_LIMIT)
                .map_err(|_| Fault::Unavailable)?;
        }
        let saved = devices
            .iter()
            .map(|device| (device.id().to_owned(), device.shares()));
        self.saved = saved.collect();
        self.changed = false;
        Ok(())
    }
}

/// Removes everything that came with an earlier secret.
pub(in crate::hub) fn clear(ranges: &Store) -> Kept {
    let mut kept = Kept::default();
    if kept.write(ranges, std::iter::empty()).is_err() {
        crate::output::warn("Could not remove the Hub's saved devices.");
    }
    kept
}

/// The same secret, which the two files then don't each have to check.
impl Storage {
    pub(super) fn takes(&self, scope: &Scope) -> bool {
        match self.scope.get() {
            Some(known) => known == scope,
            None => scope.matches(&self.secret) && self.scope.set(scope.clone()).is_ok(),
        }
    }

    pub(super) fn scope(&self) -> &Scope {
        self.scope.get_or_init(|| Scope::new(&self.secret))
    }
}
