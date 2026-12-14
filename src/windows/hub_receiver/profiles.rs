use crate::dpapi;
use crate::hub_client::Endpoint;
use crate::windows::profile_json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const SAVE_ERROR: &str = "Could not save the Hub profiles.";
const READ_ERROR: &str = "Could not read the saved Hubs.";
const FIND_ERROR: &str = "This saved Hub is unavailable.";
const SECRET_ERROR: &str = "Could not open the saved Hub secret. Enter it again.";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct HubProfile {
    pub id: u64,
    pub name: String,
    pub address: String,
    protected_secret: Vec<u8>,
    #[serde(default)]
    share_usage: bool,
    #[serde(default)]
    share_sessions: bool,
}

impl HubProfile {
    fn scope(&self) -> String {
        format!("token-monitor-rust/hub/{}/{}", self.id, self.address)
    }

    fn endpoint(&self) -> Result<Endpoint, &'static str> {
        let scope = self.scope();
        let secret = Zeroizing::new(
            dpapi::unprotect(&self.protected_secret, Some(scope.as_bytes()))
                .map_err(|_| SECRET_ERROR)?,
        );
        let secret = std::str::from_utf8(&secret).map_err(|_| SECRET_ERROR)?;
        Endpoint::new(&self.address, secret).map_err(|_| SECRET_ERROR)
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct ProfileFile {
    version: u8,
    next_id: u64,
    selected: Option<u64>,
    resume: bool,
    hubs: Vec<HubProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    producer_id: Option<String>,
}

impl Default for ProfileFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            selected: None,
            resume: false,
            hubs: Vec::new(),
            producer_id: None,
        }
    }
}

impl ProfileFile {
    fn valid(&self) -> bool {
        if self.version != VERSION || self.next_id == 0 || (self.resume && self.selected.is_none())
        {
            return false;
        }
        let mut ids = BTreeSet::new();
        if self.producer_id.as_deref().is_some_and(|id| {
            !uuid::Uuid::parse_str(id)
                .is_ok_and(|id| id.get_version() == Some(uuid::Version::Random))
        }) {
            return false;
        }
        self.hubs.iter().all(|hub| {
            hub.id != 0
                && hub.id < self.next_id
                && ids.insert(hub.id)
                && !hub.name.trim().is_empty()
                && hub.name.chars().count() <= 120
                && !hub.protected_secret.is_empty()
                && (!hub.share_usage || self.producer_id.is_some())
                && (!hub.share_sessions || hub.share_usage)
                && Endpoint::address(&hub.address)
                    .is_ok_and(|address| address.as_str() == hub.address)
        }) && self.selected.is_none_or(|id| ids.contains(&id))
    }
}

pub(super) struct Profiles {
    path: PathBuf,
    file: Option<ProfileFile>,
}

impl Profiles {
    pub fn open(root: &Path) -> Self {
        let path = root.join("hub-profiles.json");
        let file = profile_json::read::<ProfileFile>(&path)
            .ok()
            .filter(ProfileFile::valid);
        Self { path, file }
    }

    pub fn available(&self) -> bool {
        self.file.is_some()
    }

    pub fn hubs(&self) -> &[HubProfile] {
        self.file.as_ref().map_or(&[], |file| file.hubs.as_slice())
    }

    pub(super) fn presentation_scope(&self, id: u64) -> Option<String> {
        let profile = self.hubs().iter().find(|profile| profile.id == id)?;
        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/account-label-destination\0");
        digest.update(id.to_le_bytes());
        digest.update(profile.address.as_bytes());
        digest.update(b"\0");
        digest.update(&profile.protected_secret);
        Some(format!("sha256:{:x}", digest.finalize()))
    }

    pub fn selected(&self) -> Option<u64> {
        self.file.as_ref().and_then(|file| file.selected)
    }

    pub(super) fn usage_device(&self, id: u64) -> Option<&str> {
        let file = self.file.as_ref()?;
        file.hubs
            .iter()
            .find(|profile| profile.id == id && profile.share_usage)?;
        file.producer_id.as_deref()
    }

    pub(super) fn share_usage(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let profile = next
            .hubs
            .iter_mut()
            .find(|profile| profile.id == id)
            .ok_or(FIND_ERROR)?;
        if profile.share_usage == enabled {
            return Ok(());
        }
        profile.share_usage = enabled;
        if enabled {
            next.producer_id
                .get_or_insert_with(|| uuid::Uuid::new_v4().to_string());
        } else {
            profile.share_sessions = false;
        }
        self.install(next)
    }

    pub(super) fn shares_sessions(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.share_sessions)
    }

    pub(super) fn share_sessions(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let profile = next
            .hubs
            .iter_mut()
            .find(|profile| profile.id == id)
            .ok_or(FIND_ERROR)?;
        if enabled && !profile.share_usage {
            return Err("Turn on local usage sharing for this Hub first.");
        }
        if profile.share_sessions != enabled {
            profile.share_sessions = enabled;
            self.install(next)?;
        }
        Ok(())
    }

    pub fn resumes_on_startup(&self) -> bool {
        self.file.as_ref().is_some_and(|file| file.resume)
    }

    pub fn resume(&self) -> Result<Option<(u64, Endpoint)>, &'static str> {
        let file = self.file.as_ref().ok_or(READ_ERROR)?;
        if !file.resume {
            return Ok(None);
        }
        let profile = self
            .hubs()
            .iter()
            .find(|hub| Some(hub.id) == file.selected)
            .ok_or(FIND_ERROR)?;
        Ok(Some((profile.id, profile.endpoint()?)))
    }

    pub fn save(
        &mut self,
        editing: Option<u64>,
        name: &str,
        address: &str,
        secret: &str,
    ) -> Result<(u64, Endpoint), &'static str> {
        let address = Endpoint::address(address)?;
        let name = if name.trim().is_empty() {
            address.authority()
        } else {
            name.trim()
        };
        let name: String = name.chars().take(120).collect();
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let mut record = HubProfile {
            id: editing.unwrap_or(next.next_id),
            name,
            address: address.into(),
            protected_secret: Vec::new(),
            share_usage: false,
            share_sessions: false,
        };
        let previous = match editing {
            Some(id) => Some(
                next.hubs
                    .iter()
                    .position(|hub| hub.id == id)
                    .ok_or(FIND_ERROR)?,
            ),
            None => None,
        };
        let endpoint = if secret.is_empty() {
            let saved = previous
                .and_then(|index| next.hubs.get(index))
                .filter(|hub| hub.address == record.address)
                .ok_or("Enter the secret for this Hub address.")?;
            record.protected_secret.clone_from(&saved.protected_secret);
            record.share_usage = saved.share_usage;
            record.share_sessions = saved.share_sessions;
            record.endpoint()?
        } else {
            let endpoint = Endpoint::new(&record.address, secret)?;
            let scope = record.scope();
            record.protected_secret = dpapi::protect(secret.as_bytes(), Some(scope.as_bytes()))
                .map_err(|_| SAVE_ERROR)?;
            endpoint
        };
        let id = record.id;
        if let Some(index) = previous {
            next.hubs[index] = record;
        } else {
            next.next_id = next.next_id.checked_add(1).ok_or(SAVE_ERROR)?;
            next.hubs.push(record);
        }
        next.selected = Some(id);
        next.resume = true;
        self.install(next)?;
        Ok((id, endpoint))
    }

    pub fn select(&mut self, id: u64) -> Result<Endpoint, &'static str> {
        let file = self.file.as_ref().ok_or(READ_ERROR)?;
        let profile = file
            .hubs
            .iter()
            .find(|hub| hub.id == id)
            .ok_or(FIND_ERROR)?;
        let endpoint = profile.endpoint()?;
        if file.selected != Some(id) || !file.resume {
            let mut next = file.clone();
            next.selected = Some(id);
            next.resume = true;
            self.install(next)?;
        }
        Ok(endpoint)
    }

    pub fn pause(&mut self) -> Result<(), &'static str> {
        if let Some(file) = &self.file
            && file.resume
        {
            let mut next = file.clone();
            next.resume = false;
            self.install(next)?;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next
            .hubs
            .iter()
            .position(|hub| hub.id == id)
            .ok_or(FIND_ERROR)?;
        next.hubs.remove(index);
        if next.selected == Some(id) {
            next.selected = next.hubs.first().map(|hub| hub.id);
            next.resume = false;
        }
        self.install(next)
    }

    fn install(&mut self, next: ProfileFile) -> Result<(), &'static str> {
        profile_json::write(&self.path, &next).map_err(|_| SAVE_ERROR)?;
        self.file = Some(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    const FIRST: &str = "http://127.0.0.1:17321";
    const SECOND: &str = "http://127.0.0.1:17322";

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "token-monitor-hub-profiles-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0.join("hub-profiles.json"));
            let _ = fs::remove_dir(self.0.join("blocked"));
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn account_label_scope_changes_when_a_saved_destination_changes() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-original-secret")
            .unwrap();
        let initial = profiles.presentation_scope(id).unwrap();

        profiles.save(Some(id), "Renamed", FIRST, "").unwrap();
        assert_eq!(
            profiles.presentation_scope(id).as_deref(),
            Some(initial.as_str())
        );
        assert_eq!(
            Profiles::open(&root.0).presentation_scope(id).as_deref(),
            Some(initial.as_str())
        );

        profiles
            .save(Some(id), "Renamed", FIRST, "fixture-rotated-secret")
            .unwrap();
        let rotated = profiles.presentation_scope(id).unwrap();
        assert_ne!(rotated, initial);

        profiles
            .save(Some(id), "Renamed", SECOND, "fixture-rotated-secret")
            .unwrap();
        assert_ne!(profiles.presentation_scope(id).unwrap(), rotated);
    }

    #[test]
    fn usage_consent_follows_the_original_address_and_credential() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        assert!(profiles.usage_device(id).is_none());
        assert!(profiles.share_sessions(id, true).is_err());
        profiles.share_usage(id, true).unwrap();
        assert!(!profiles.shares_sessions(id));
        profiles.share_sessions(id, true).unwrap();
        let identity = profiles.usage_device(id).unwrap().to_owned();
        profiles.save(Some(id), "Renamed", FIRST, "").unwrap();
        assert!(Profiles::open(&root.0).shares_sessions(id));
        assert_eq!(
            Profiles::open(&root.0).usage_device(id),
            Some(identity.as_str())
        );

        profiles
            .save(Some(id), "Moved", SECOND, "fixture-second-secret")
            .unwrap();
        assert!(Profiles::open(&root.0).usage_device(id).is_none());
        assert!(!Profiles::open(&root.0).shares_sessions(id));
        profiles.share_usage(id, true).unwrap();
        assert_eq!(profiles.usage_device(id), Some(identity.as_str()));
        profiles.share_sessions(id, true).unwrap();
        profiles.share_usage(id, false).unwrap();
        assert!(Profiles::open(&root.0).usage_device(id).is_none());
        assert!(!Profiles::open(&root.0).shares_sessions(id));
    }

    #[test]
    fn restores_only_the_selected_hub_and_rejects_a_secret_from_another_address() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (a, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let (b, _) = profiles
            .save(None, "Second", SECOND, "fixture-second-secret")
            .unwrap();
        let raw = fs::read_to_string(&profiles.path).unwrap();
        assert!(!raw.contains("fixture-first-secret") && !raw.contains("fixture-second-secret"));

        let mut reopened = Profiles::open(&root.0);
        assert_eq!(reopened.resume().unwrap().map(|(id, _)| id), Some(b));
        let mut wrong = reopened.hubs()[1].clone();
        wrong
            .protected_secret
            .clone_from(&reopened.hubs()[0].protected_secret);
        assert!(wrong.endpoint().is_err());
        assert!(reopened.save(Some(b), "Second", FIRST, "").is_err());
        reopened.save(Some(b), "Renamed", SECOND, "").unwrap();
        assert_eq!(reopened.hubs()[1].name, "Renamed");
        reopened.select(a).unwrap();
        assert_eq!(
            Profiles::open(&root.0).resume().unwrap().map(|(id, _)| id),
            Some(a)
        );

        let mut damaged = reopened.file.clone().unwrap();
        damaged.hubs[1].protected_secret = wrong.protected_secret;
        profile_json::write(&reopened.path, &damaged).unwrap();
        let mut reopened = Profiles::open(&root.0);
        assert!(reopened.select(b).is_err());
        assert_eq!(reopened.selected(), Some(a));
        reopened
            .save(Some(b), "Repaired", SECOND, "fixture-second-secret")
            .unwrap();
        assert_eq!(reopened.selected(), Some(b));
        reopened.select(a).unwrap();

        reopened.remove(a).unwrap();
        assert_eq!(reopened.selected(), Some(b));
        assert!(Profiles::open(&root.0).resume().unwrap().is_none());
        reopened.remove(b).unwrap();
        assert!(Profiles::open(&root.0).hubs().is_empty());
    }

    #[test]
    fn failed_save_preserves_the_existing_selection_and_invalid_storage_stays_read_only() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (first, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let path = profiles.path.clone();
        profiles.path = root.0.join("blocked");
        fs::create_dir(&profiles.path).unwrap();
        assert!(
            profiles
                .save(None, "Second", SECOND, "fixture-second-secret")
                .is_err()
        );
        assert_eq!(profiles.selected(), Some(first));
        assert_eq!(Profiles::open(&root.0).selected(), Some(first));
        assert!(profiles.pause().is_err());
        assert!(profiles.resumes_on_startup());
        profiles.path.clone_from(&path);
        profiles.pause().unwrap();
        assert!(!Profiles::open(&root.0).resumes_on_startup());

        fs::write(&path, b"{invalid fixture}").unwrap();
        let mut invalid = Profiles::open(&root.0);
        assert!(invalid.resume().is_err());
        assert!(
            invalid
                .save(None, "Second", SECOND, "fixture-second-secret")
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"{invalid fixture}");
    }
}
