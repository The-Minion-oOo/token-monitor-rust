use crate::hub_client::Endpoint;
use crate::hub_client::names;
use crate::hub_client::titles::{Intent, Job};
use crate::secrets;
use crate::this_computer::{self, valid_id};
use crate::windows::profile_json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
pub(super) const UPLOAD_MINUTES: [u8; 4] = [0, 10, 20, 30];
const SAVE_ERROR: &str = "Could not save the Hub profiles.";
const READ_ERROR: &str = "Could not read the saved Hubs.";
const FIND_ERROR: &str = "This saved Hub is unavailable.";
const SECRET_ERROR: &str = "Could not open the saved Hub secret. Enter it again.";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct HubProfile {
    pub id: u64,
    pub name: String,
    pub address: String,
    /// The other address of the same Hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<String>,
    protected_secret: Vec<u8>,
    #[serde(default)]
    share_usage: bool,
    #[serde(default, skip_serializing_if = "is_off")]
    download_history: bool,
    #[serde(default, skip_serializing_if = "is_off")]
    share_lifetime_history: bool,
    /// What was spent from balances. An earlier yes to usage was only about what is left.
    #[serde(default)]
    share_spend: bool,
    #[serde(default)]
    share_sessions: bool,
    /// Times, models, costs and parents. An earlier yes to sessions was only about tokens.
    #[serde(default)]
    share_details: bool,
    #[serde(default)]
    share_projects: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title_grant: Option<TitleGrant>,
}

fn is_off(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct TitleGrant {
    pub owner: String,
    pub ready: bool,
    pub armed: bool,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct TitleCleanup {
    id: u64,
    address: String,
    /// The other address of the same Hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    second: Option<String>,
    protected_secret: Vec<u8>,
    /// The random ID, because earlier versions read no file with another one here.
    device: String,
    /// The one from Settings, if the titles are under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chosen: Option<String>,
    owner: String,
}

/// A Hub that got something about sessions or projects which it must not keep, or that has this
/// computer under an ID it no longer uses.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct NameCleanup {
    key: String,
    id: u64,
    address: String,
    /// The other address of the same Hub.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    second: Option<String>,
    protected_secret: Vec<u8>,
    device: String,
    /// The last totals of this computer, from when the sharing ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<serde_json::Value>,
    /// The whole device goes, not only its names.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    removes: bool,
}

/// What Hubs still have to give back, in a file of its own. Versions before it leave it out when
/// they save the other file.
#[derive(Default, Deserialize, PartialEq, Serialize)]
struct Pending {
    version: u8,
    names: Vec<NameCleanup>,
    /// The ones under a chosen ID. The other file has them too, but may lack that ID.
    titles: Vec<TitleCleanup>,
}

impl Pending {
    fn of(file: &ProfileFile) -> Self {
        let titles = file.title_cleanup.iter();
        Self {
            version: VERSION,
            names: file.name_cleanup.clone(),
            titles: titles.filter(|job| job.chosen.is_some()).cloned().collect(),
        }
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && self.titles.is_empty()
    }

    /// Reads what is saved and tells where to save it from now on. The file of another version,
    /// or one that can't be read now, stays as it is, and this version uses one beside it.
    fn open(root: &Path) -> (PathBuf, Self) {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Header {
            version: Option<u64>,
        }
        let path = root.join("hub-cleanup.json");
        let beside = root.join(format!("hub-cleanup.v{VERSION}.json"));
        let read = |path: &Path| match profile_json::read::<Self>(path) {
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                let _ = profile_json::set_aside(path);
                Self::default()
            }
            result => result.unwrap_or_default(),
        };
        let mut held = read(&beside);
        let other = match profile_json::read::<Header>(&path) {
            Ok(header) => (header.version).is_some_and(|version| version != u64::from(VERSION)),
            Err(error) => error.kind() != std::io::ErrorKind::InvalidData,
        };
        if other {
            return (beside, held);
        }
        let Self { names, titles, .. } = read(&path);
        held.names.extend(names);
        held.titles.extend(titles);
        (path, held)
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        if !self.is_empty() {
            return profile_json::write(path, self);
        }
        match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Puts back what is missing in the other file. Each entry is looked at alone, so one that
    /// can't be used doesn't take the others with it.
    fn restore(self, file: &mut ProfileFile) {
        fn add(file: &mut ProfileFile, id: u64, change: impl FnOnce(&mut ProfileFile)) {
            let mut next = file.clone();
            // An earlier version can have saved the other file without this Hub's number.
            next.next_id = next.next_id.max(id.saturating_add(1));
            change(&mut next);
            if next.valid() {
                *file = next;
            }
        }
        for mut job in self.names {
            let mut known = file.name_cleanup.iter();
            if known.any(|known| known.key == job.key && known.address == job.address) {
                continue;
            }
            // The key only tells the entries apart.
            if !valid_uuid(&job.key) || file.uses(&job.key) {
                job.key = new_uuid();
            }
            add(file, job.id, |file| file.name_cleanup.push(job));
        }
        for job in self.titles {
            add(file, job.id, |file| {
                let mut known = file.title_cleanup.iter_mut();
                match known.find(|known| known.owner == job.owner) {
                    Some(known) => known.chosen = job.chosen,
                    // An earlier version cleaned up under the random ID, where nothing was.
                    None => file.title_cleanup.push(job),
                }
            });
        }
    }
}

fn scope(id: u64, address: &str) -> String {
    format!("token-monitor-rust/hub/{id}/{address}")
}

/// The secret stays bound to the first address.
fn endpoint(
    id: u64,
    address: &str,
    second: Option<&str>,
    protected_secret: &[u8],
) -> Result<Endpoint, &'static str> {
    let scope = scope(id, address);
    let secret = Zeroizing::new(
        secrets::unprotect(protected_secret, Some(scope.as_bytes())).map_err(|_| SECRET_ERROR)?,
    );
    let secret = std::str::from_utf8(&secret).map_err(|_| SECRET_ERROR)?;
    let endpoint = Endpoint::new(address, secret).map_err(|_| SECRET_ERROR)?;
    second.map_or(Ok(endpoint.clone()), |second| endpoint.with_second(second))
}

fn valid_address(address: &str) -> bool {
    Endpoint::address(address).is_ok_and(|valid| valid.as_str() == address)
}

fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn valid_uuid(text: &str) -> bool {
    uuid::Uuid::parse_str(text).is_ok_and(|id| {
        id.get_version() == Some(uuid::Version::Random)
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == text
    })
}

impl HubProfile {
    fn scope(&self) -> String {
        scope(self.id, &self.address)
    }

    fn endpoint(&self) -> Result<Endpoint, &'static str> {
        endpoint(
            self.id,
            &self.address,
            self.second.as_deref(),
            &self.protected_secret,
        )
    }
}

#[derive(Clone, Deserialize, Serialize)]
struct ProfileFile {
    version: u8,
    next_id: u64,
    selected: Option<u64>,
    resume: bool,
    /// Whether the sync method is Connect to a hub, also without a saved Hub.
    #[serde(default)]
    client: bool,
    /// Minutes between usage uploads. Zero sends every change.
    #[serde(default)]
    upload_minutes: u8,
    hubs: Vec<HubProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    producer_id: Option<String>,
    /// The one from Settings, which is used instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    title_cleanup: Vec<TitleCleanup>,
    /// Saved as a part of `Pending`.
    #[serde(default, skip_serializing)]
    name_cleanup: Vec<NameCleanup>,
}

impl Default for ProfileFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            selected: None,
            resume: false,
            client: false,
            upload_minutes: 0,
            hubs: Vec::new(),
            producer_id: None,
            device_id: None,
            title_cleanup: Vec::new(),
            name_cleanup: Vec::new(),
        }
    }
}

impl ProfileFile {
    /// The ID that this computer has on every Hub.
    fn own_id(&self) -> Option<&String> {
        self.device_id.as_ref().or(self.producer_id.as_ref())
    }

    /// Lets a Hub forget the titles that it has from this computer under the ID `device`.
    fn clean_titles(&mut self, index: usize, device: String, owner: String) {
        let hub = &self.hubs[index];
        let random = || self.producer_id.clone().unwrap_or_else(new_uuid);
        let (device, chosen) = match valid_uuid(&device) {
            true => (device, None),
            false => (random(), Some(device)),
        };
        self.title_cleanup.push(TitleCleanup {
            id: hub.id,
            address: hub.address.clone(),
            second: hub.second.clone(),
            protected_secret: hub.protected_secret.clone(),
            device,
            chosen,
            owner,
        });
    }

    /// Whether this key belongs to an entry or to the titles that a Hub has.
    fn uses(&self, key: &str) -> bool {
        let names = self.name_cleanup.iter().map(|job| &job.key);
        let titles = self.title_cleanup.iter().map(|job| &job.owner);
        let grants = self.hubs.iter().filter_map(|hub| hub.title_grant.as_ref());
        let mut keys = names.chain(titles).chain(grants.map(|grant| &grant.owner));
        keys.any(|known| known == key)
    }

    fn valid(&self) -> bool {
        if self.version != VERSION
            || self.next_id == 0
            || (self.resume && self.selected.is_none())
            || !UPLOAD_MINUTES.contains(&self.upload_minutes)
        {
            return false;
        }
        let mut ids = BTreeSet::new();
        if self
            .producer_id
            .as_deref()
            .is_some_and(|id| !valid_uuid(id))
            || self.device_id.as_deref().is_some_and(|id| !valid_id(id))
        {
            return false;
        }
        let mut owners = BTreeSet::new();
        if !self.title_cleanup.iter().all(|job| {
            job.id != 0
                && job.id < self.next_id
                && !job.protected_secret.is_empty()
                && valid_uuid(&job.owner)
                && valid_id(&job.device)
                && job.chosen.as_deref().is_none_or(valid_id)
                && owners.insert(job.owner.as_str())
                && valid_address(&job.address)
                && job.second.as_deref().is_none_or(valid_address)
        }) {
            return false;
        }
        if !self.name_cleanup.iter().all(|job| {
            job.id != 0
                && job.id < self.next_id
                && !job.protected_secret.is_empty()
                && valid_uuid(&job.key)
                && valid_id(&job.device)
                && owners.insert(job.key.as_str())
                && valid_address(&job.address)
                && job.second.as_deref().is_none_or(valid_address)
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
                && (!hub.share_spend || hub.share_usage)
                && (!hub.share_lifetime_history || hub.share_usage)
                && (!hub.share_sessions || hub.share_usage)
                && (!hub.share_details || hub.share_sessions)
                && (!hub.share_projects || hub.share_sessions)
                && hub.title_grant.as_ref().is_none_or(|grant| {
                    hub.share_sessions
                        && (!grant.ready || grant.armed)
                        && valid_uuid(&grant.owner)
                        && owners.insert(grant.owner.as_str())
                })
                && valid_address(&hub.address)
                && hub.second.as_deref().is_none_or(valid_address)
        }) && self.selected.is_none_or(|id| ids.contains(&id))
    }

    fn archive_titles(&mut self, index: usize) {
        let device = self.own_id().cloned();
        if let (Some(grant), Some(device)) = (self.hubs[index].title_grant.take(), device)
            && grant.armed
        {
            self.clean_titles(index, device, grant.owner);
        }
    }

    /// Ends everything beside the totals.
    fn end_extras(&mut self, index: usize) {
        self.end_sessions(index);
        self.end(index, |hub| &mut hub.share_spend);
        self.end(index, |hub| &mut hub.share_lifetime_history);
    }

    /// Ends the sharing of sessions with a Hub and what depends on it. The Hub has to give back
    /// what it got.
    fn end_sessions(&mut self, index: usize) {
        self.archive_titles(index);
        let hub = &mut self.hubs[index];
        (hub.share_details, hub.share_projects) = (false, false);
        self.end(index, |hub| &mut hub.share_sessions);
    }

    /// Turns a choice off. What the Hub got through it has to go.
    fn end(&mut self, index: usize, choice: fn(&mut HubProfile) -> &mut bool) {
        if std::mem::take(choice(&mut self.hubs[index]))
            && let Some(device) = self.own_id().cloned()
        {
            self.clean_up(index, device, false);
        }
    }

    fn clean_up(&mut self, index: usize, device: String, removes: bool) {
        let hub = &self.hubs[index];
        // The newest credential is the most likely to work. A removed device has no names.
        self.name_cleanup
            .retain(|job| job.address != hub.address || job.removes && job.device != device);
        self.name_cleanup.push(NameCleanup {
            key: new_uuid(),
            id: hub.id,
            address: hub.address.clone(),
            second: hub.second.clone(),
            protected_secret: hub.protected_secret.clone(),
            device,
            summary: None,
            removes,
        });
    }

    /// Whether the usage of this computer still goes to an address through the `active` Hub.
    fn sends_to(&self, active: Option<u64>, address: &str) -> bool {
        let mut hubs = self.hubs.iter();
        hubs.any(|hub| Some(hub.id) == active && hub.share_usage && hub.address == address)
    }

    /// Removes the device with the random ID from the Hubs with usage under a chosen one. An
    /// earlier version sends under the random ID, and the usage would count twice.
    fn retire_random(&mut self, only: Option<u64>) -> bool {
        let Some(random) = self
            .producer_id
            .clone()
            .filter(|_| self.device_id.is_some())
        else {
            return false;
        };
        let mut found = false;
        for index in 0..self.hubs.len() {
            let hub = &self.hubs[index];
            let known = (self.name_cleanup.iter())
                .any(|job| job.removes && job.device == random && job.address == hub.address);
            if hub.share_usage && !known && only.is_none_or(|id| id == hub.id) {
                self.clean_up(index, random.clone(), true);
                found = true;
            }
        }
        found
    }

    fn index(&self, id: u64) -> Result<usize, &'static str> {
        self.hubs
            .iter()
            .position(|profile| profile.id == id)
            .ok_or(FIND_ERROR)
    }
}

/// Tells the agent the ID, and earlier versions the random one.
fn remember(root: &Path, id: &str, random: Option<&str>) -> std::io::Result<()> {
    let root = &this_computer::shared(root);
    match random.filter(|random| *random != id) {
        Some(random) if !this_computer::random_id(id) => {
            this_computer::set_chosen(root, id, random)
        }
        _ => this_computer::set_device(root, id),
    }
}

pub(super) struct Profiles {
    path: PathBuf,
    pending: PathBuf,
    /// The device ID of this computer. An agent on it uses the same.
    computer: String,
    file: Option<ProfileFile>,
}

impl Profiles {
    pub fn open(root: &Path) -> Self {
        let path = root.join("hub-profiles.json");
        let mut file = profile_json::read::<ProfileFile>(&path)
            .ok()
            .filter(ProfileFile::valid);
        let (pending, saved) = Pending::open(root);
        if let Some(file) = &mut file {
            saved.restore(file);
        }
        // An earlier version leaves out the chosen ID when it saves this file.
        if let Some(file) = &mut file
            && file.device_id.is_none()
            && let Some(random) = &file.producer_id
            && let Some(chosen) = this_computer::chosen(&this_computer::shared(root), random)
        {
            file.device_id = Some(chosen);
            file.retire_random(None);
            // Without that, the next start finds it again.
            let _ = profile_json::write(&path, file);
        }
        let own = file.as_ref().and_then(ProfileFile::own_id).cloned();
        let computer = own
            .or_else(|| this_computer::device(&this_computer::shared(root)))
            .unwrap_or_else(new_uuid);
        if let Some(file) = &mut file {
            // An ID that is in use again stays.
            (file.name_cleanup).retain(|job| !job.removes || job.device != computer);
            let beside = root.join(format!("hub-cleanup.v{VERSION}.json"));
            if Pending::of(file).write(&pending).is_ok() && beside != pending {
                let _ = std::fs::remove_file(beside);
            }
        }
        // Without that file, only an agent can't know the ID.
        let random = file.as_ref().and_then(|file| file.producer_id.as_deref());
        let _ = remember(root, &computer, random);
        Self {
            path,
            pending,
            computer,
            file,
        }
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

    /// Names a Hub by its address, so a new name or secret keeps what is shared through it.
    pub(super) fn subscription_scope(&self, id: u64) -> Option<String> {
        let profile = self.hubs().iter().find(|profile| profile.id == id)?;
        let mut digest = Sha256::new();
        digest.update(b"token-monitor-rust/subscriptions\0");
        digest.update(profile.address.trim_end_matches('/').as_bytes());
        Some(format!("sha256:{:x}", digest.finalize()))
    }

    pub fn selected(&self) -> Option<u64> {
        self.file.as_ref().and_then(|file| file.selected)
    }

    pub(super) fn usage_device(&self, id: u64) -> Option<&str> {
        self.file
            .as_ref()?
            .hubs
            .iter()
            .find(|profile| profile.id == id && profile.share_usage)?;
        self.producer_id()
    }

    pub(super) fn computer(&self) -> &str {
        &self.computer
    }

    /// The device ID from Settings, if there is one.
    pub(super) fn chosen_id(&self) -> &str {
        Some(self.computer())
            .filter(|id| !this_computer::random_id(id))
            .unwrap_or_default()
    }

    /// Gives this computer another ID on every Hub, or a random one if `id` is empty. The Hubs
    /// that have its usage remove the device with the old one. Title sharing has to begin again.
    pub(super) fn choose_id(&mut self, id: &str) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        next.device_id = match id.trim() {
            "" => None,
            id if valid_id(id) => Some(id.to_owned()),
            _ => return Err("This device ID can’t be used."),
        };
        let random = self.random();
        next.producer_id.get_or_insert(random);
        let own = next.own_id().cloned().unwrap_or_default();
        if own == self.computer {
            return Ok(());
        }
        let old = self.computer.clone();
        for index in 0..next.hubs.len() {
            if let Some(grant) = next.hubs[index].title_grant.take_if(|grant| grant.armed) {
                next.clean_titles(index, old.clone(), grant.owner);
            }
            if next.hubs[index].share_usage {
                next.clean_up(index, old.clone(), true);
            }
        }
        // It is this computer again.
        next.name_cleanup
            .retain(|job| !job.removes || job.device != own);
        self.install(next)?;
        let _ = remember(self.root(), &own, self.random_id());
        self.computer = own;
        Ok(())
    }

    fn root(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    fn random_id(&self) -> Option<&str> {
        self.file.as_ref()?.producer_id.as_deref()
    }

    /// The random ID of this computer, which an agent or an earlier version can have too.
    fn random(&self) -> String {
        let own = Some(self.computer.clone());
        let known = own.filter(|id| valid_uuid(id));
        known
            .or_else(|| {
                this_computer::random(&this_computer::shared(self.root()))
                    .filter(|id| valid_uuid(id))
            })
            .unwrap_or_else(new_uuid)
    }

    /// Has the Hub remove this computer under its random ID if it is one of the `devices` there.
    pub(super) fn retire_random<'a>(
        &mut self,
        id: u64,
        mut devices: impl Iterator<Item = &'a str>,
    ) -> Result<(), &'static str> {
        let file = self.file.as_ref().filter(|file| file.device_id.is_some());
        let Some(random) = file.and_then(|file| file.producer_id.as_deref()) else {
            return Ok(());
        };
        if !devices.any(|device| device == random) || self.removes_device(random) {
            return Ok(());
        }
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        match next.retire_random(Some(id)) {
            true => self.install(next),
            false => Ok(()),
        }
    }

    /// Whether a Hub is still about to remove the device with this ID.
    pub(super) fn removes_device(&self, id: &str) -> bool {
        let jobs = self.file.iter().flat_map(|file| &file.name_cleanup);
        jobs.filter(|job| job.removes).any(|job| job.device == id)
    }

    pub(super) fn producer_id(&self) -> Option<&str> {
        self.file.as_ref()?.own_id().map(String::as_str)
    }

    pub(super) fn share_usage(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if profile.share_usage == enabled {
            return Ok(());
        }
        profile.share_usage = enabled;
        if enabled {
            if !valid_uuid(&self.computer) {
                next.device_id = Some(self.computer.clone());
            }
            let random = self.random();
            next.producer_id.get_or_insert(random);
        } else {
            next.end_extras(index);
        }
        self.install(next)?;
        let _ = remember(self.root(), &self.computer, self.random_id());
        Ok(())
    }

    pub(super) fn shares_spend(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.share_spend)
    }

    pub(super) fn shares_lifetime_history(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|hub| hub.id == id && hub.share_usage && hub.share_lifetime_history)
    }

    pub(super) fn suspend_lifetime_history(&mut self, id: u64) {
        if let Some(file) = &mut self.file
            && let Ok(index) = file.index(id)
        {
            file.hubs[index].share_lifetime_history = false;
        }
    }

    pub(super) fn share_lifetime_history(
        &mut self,
        id: u64,
        enabled: bool,
    ) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if enabled && !profile.share_usage {
            return Err("Turn on local usage sharing for this Hub first.");
        }
        if profile.share_lifetime_history != enabled {
            if enabled {
                profile.share_lifetime_history = true;
            } else {
                next.end(index, |hub| &mut hub.share_lifetime_history);
            }
            if let Err(error) = self.install(next) {
                if !enabled {
                    self.suspend_lifetime_history(id);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn downloads_history(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.download_history)
    }

    pub(super) fn download_history(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if profile.download_history != enabled {
            profile.download_history = enabled;
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn share_spend(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if enabled && !profile.share_usage {
            return Err("Turn on local usage sharing for this Hub first.");
        }
        if profile.share_spend != enabled {
            if enabled {
                profile.share_spend = true;
            } else {
                next.end(index, |hub| &mut hub.share_spend);
            }
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn shares_sessions(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.share_sessions)
    }

    pub(super) fn share_sessions(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if enabled && !profile.share_usage {
            return Err("Turn on local usage sharing for this Hub first.");
        }
        if profile.share_sessions != enabled {
            if enabled {
                profile.share_sessions = true;
            } else {
                next.end_sessions(index);
            }
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn shares_details(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.share_details)
    }

    pub(super) fn share_details(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if enabled && !profile.share_sessions {
            return Err("Turn on session usage sharing for this Hub first.");
        }
        if profile.share_details != enabled {
            if enabled {
                profile.share_details = true;
            } else {
                next.end(index, |hub| &mut hub.share_details);
            }
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn shares_projects(&self, id: u64) -> bool {
        self.hubs()
            .iter()
            .any(|profile| profile.id == id && profile.share_projects)
    }

    pub(super) fn share_projects(&mut self, id: u64, enabled: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let profile = &mut next.hubs[index];
        if enabled && !profile.share_sessions {
            return Err("Turn on session usage sharing for this Hub first.");
        }
        if profile.share_projects != enabled {
            if enabled {
                profile.share_projects = true;
                let address = profile.address.clone();
                next.name_cleanup
                    .retain(|job| job.removes || job.address != address);
            } else {
                next.end(index, |hub| &mut hub.share_projects);
            }
            self.install(next)?;
        }
        Ok(())
    }

    /// Whether a saved Hub has names of projects from this computer.
    pub(super) fn shares_any_projects(&self) -> bool {
        self.hubs().iter().any(|hub| hub.share_projects)
    }

    /// Ends the sharing of project names with every saved Hub.
    pub(super) fn end_projects(&mut self) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        for index in 0..next.hubs.len() {
            next.end(index, |hub| &mut hub.share_projects);
        }
        self.install(next)
    }

    /// The Hubs that can still have what they must not keep, and whether it is the whole device.
    pub(super) fn name_jobs(&self) -> impl Iterator<Item = (&str, bool)> {
        let jobs = self.file.iter().flat_map(|file| &file.name_cleanup);
        jobs.map(|job| (job.key.as_str(), job.removes))
    }

    /// Whether a normal upload to the `active` Hub does this job.
    pub(super) fn upload_does(&self, key: &str, active: Option<u64>) -> bool {
        self.file.as_ref().is_some_and(|file| {
            let mut jobs = file.name_cleanup.iter();
            let job = jobs.find(|job| job.key == key && !job.removes);
            job.is_some_and(|job| file.sends_to(active, &job.address))
        })
    }

    pub(super) fn finish_names(&mut self, key: &str) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        next.name_cleanup.retain(|job| job.key != key);
        self.install(next)
    }

    pub(super) fn abandon_names(&mut self, removes: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        next.name_cleanup.retain(|job| job.removes != removes);
        self.install(next)
    }

    /// Keeps the current totals for the Hubs that get one last summary, so that later usage
    /// never goes to them. The `active` Hub gets a normal upload instead if it still has usage.
    pub(super) fn keep_last_summary(
        &mut self,
        active: Option<u64>,
        build: impl Fn(&str) -> Option<serde_json::Value>,
    ) -> Result<(), &'static str> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let kept: Vec<_> = (file.name_cleanup.iter())
            .map(|job| match &job.summary {
                _ if job.removes || file.sends_to(active, &job.address) => None,
                None => build(&job.device),
                summary => summary.clone(),
            })
            .collect();
        let old = file.name_cleanup.iter().map(|job| &job.summary);
        if old.eq(&kept) {
            return Ok(());
        }
        let mut next = file.clone();
        for (job, summary) in next.name_cleanup.iter_mut().zip(kept) {
            job.summary = summary;
        }
        self.install(next)
    }

    pub(super) fn name_job(&self, key: &str) -> Result<names::Job, &'static str> {
        let file = self.file.as_ref().ok_or(READ_ERROR)?;
        let mut jobs = file.name_cleanup.iter();
        let job = jobs.find(|job| job.key == key).ok_or(FIND_ERROR)?;
        Ok(names::Job {
            endpoint: endpoint(
                job.id,
                &job.address,
                job.second.as_deref(),
                &job.protected_secret,
            )?,
            key: job.key.clone(),
            device: job.device.clone(),
            removes: job.removes,
            summary: job.summary.as_ref().map(|value| value.to_string().into()),
        })
    }

    pub(super) fn title_grant(&self, id: u64) -> Option<&TitleGrant> {
        self.title_grants()
            .find_map(|(profile, grant)| (profile == id).then_some(grant))
    }

    pub(super) fn title_grants(&self) -> impl Iterator<Item = (u64, &TitleGrant)> {
        self.hubs().iter().filter_map(|profile| {
            profile
                .title_grant
                .as_ref()
                .map(|grant| (profile.id, grant))
        })
    }

    pub(super) fn enable_titles(&mut self, id: u64) -> Result<String, &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        if !next.hubs[index].share_sessions {
            return Err("Turn on session usage sharing for this Hub first.");
        }
        if next.hubs[index].title_grant.is_some() {
            return Err("Title sharing is already selected for this Hub.");
        }
        let owner = new_uuid();
        next.hubs[index].title_grant = Some(TitleGrant {
            owner: owner.clone(),
            ready: false,
            armed: false,
        });
        self.install(next)?;
        Ok(owner)
    }

    pub(super) fn disable_titles(&mut self, id: u64) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        if next.hubs[index].title_grant.is_some() {
            next.archive_titles(index);
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn mark_title_grant(
        &mut self,
        id: u64,
        owner: &str,
        ready: bool,
    ) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let index = next.index(id)?;
        let grant = next.hubs[index]
            .title_grant
            .as_mut()
            .filter(|grant| grant.owner == owner)
            .ok_or(FIND_ERROR)?;
        if !grant.armed || (ready && !grant.ready) {
            grant.armed = true;
            grant.ready |= ready;
            self.install(next)?;
        }
        Ok(())
    }

    pub(super) fn active_title_job(&self, id: u64, intent: Intent) -> Result<Job, &'static str> {
        let profile = self
            .hubs()
            .iter()
            .find(|profile| profile.id == id)
            .ok_or(FIND_ERROR)?;
        let grant = profile.title_grant.as_ref().ok_or(FIND_ERROR)?;
        Ok(Job {
            endpoint: profile.endpoint()?,
            profile: id,
            device: self.usage_device(id).ok_or(FIND_ERROR)?.to_owned(),
            owner: grant.owner.clone(),
            intent,
        })
    }

    pub(super) fn cleanup_owners(&self) -> impl Iterator<Item = &str> {
        self.file
            .iter()
            .flat_map(|file| file.title_cleanup.iter().map(|job| job.owner.as_str()))
    }

    pub(super) fn cleanup_job(&self, owner: &str) -> Result<Job, &'static str> {
        let file = self.file.as_ref().ok_or(READ_ERROR)?;
        let job = file
            .title_cleanup
            .iter()
            .find(|job| job.owner == owner)
            .ok_or(FIND_ERROR)?;
        Ok(Job {
            endpoint: endpoint(
                job.id,
                &job.address,
                job.second.as_deref(),
                &job.protected_secret,
            )?,
            profile: job.id,
            device: job.chosen.as_ref().unwrap_or(&job.device).clone(),
            owner: job.owner.clone(),
            intent: Intent::Revoke,
        })
    }

    pub(super) fn finish_cleanup(&mut self, owner: &str) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        let Some(index) = next.title_cleanup.iter().position(|job| job.owner == owner) else {
            return Ok(());
        };
        next.title_cleanup.remove(index);
        self.install(next)
    }

    pub fn is_client(&self) -> bool {
        self.file
            .as_ref()
            .is_some_and(|file| file.client || file.resume)
    }

    pub fn set_client(&mut self, client: bool) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        next.client = client;
        next.resume &= client;
        self.install(next)
    }

    pub fn upload_minutes(&self) -> u8 {
        self.file.as_ref().map_or(0, |file| file.upload_minutes)
    }

    pub fn set_upload_minutes(&mut self, minutes: u8) -> Result<(), &'static str> {
        let mut next = self.file.clone().ok_or(READ_ERROR)?;
        if !UPLOAD_MINUTES.contains(&minutes) {
            return Err(SAVE_ERROR);
        }
        next.upload_minutes = minutes;
        self.install(next)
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

    #[cfg(test)]
    pub fn save(
        &mut self,
        editing: Option<u64>,
        name: &str,
        address: &str,
        secret: &str,
    ) -> Result<(u64, Endpoint), &'static str> {
        self.save_both(editing, name, [address, ""], secret)
    }

    /// Saves a Hub. Its second address can be empty.
    pub fn save_both(
        &mut self,
        editing: Option<u64>,
        name: &str,
        [address, second]: [&str; 2],
        secret: &str,
    ) -> Result<(u64, Endpoint), &'static str> {
        let address = Endpoint::address(address)?;
        let second = match second.trim() {
            "" => None,
            second => Some(Endpoint::address(second)?.into()),
        };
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
            second,
            protected_secret: Vec::new(),
            share_usage: false,
            download_history: false,
            share_lifetime_history: false,
            share_spend: false,
            share_sessions: false,
            share_details: false,
            share_projects: false,
            title_grant: None,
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
            record.download_history = saved.download_history;
            record.share_lifetime_history = saved.share_lifetime_history;
            record.share_spend = saved.share_spend;
            record.share_sessions = saved.share_sessions;
            record.share_details = saved.share_details;
            record.share_projects = saved.share_projects;
            record.title_grant.clone_from(&saved.title_grant);
            record.endpoint()?
        } else {
            let mut endpoint = Endpoint::new(&record.address, secret)?;
            if let Some(second) = &record.second {
                endpoint = endpoint.with_second(second)?;
            }
            let scope = record.scope();
            record.protected_secret = secrets::protect(secret.as_bytes(), Some(scope.as_bytes()))
                .map_err(|_| SAVE_ERROR)?;
            if let Some(index) = previous {
                next.end_extras(index);
            }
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
        next.client = true;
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
            next.client = true;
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
            next.client = true;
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
        next.end_extras(index);
        next.hubs.remove(index);
        if next.selected == Some(id) {
            next.selected = next.hubs.first().map(|hub| hub.id);
            next.resume = false;
        }
        self.install(next)
    }

    fn install(&mut self, next: ProfileFile) -> Result<(), &'static str> {
        let pending = Pending::of(&next);
        let before = self.file.as_ref().map(Pending::of);
        let before = before.filter(|before| *before != pending);
        if before.is_some() {
            pending.write(&self.pending).map_err(|_| SAVE_ERROR)?;
        }
        if profile_json::write(&self.path, &next).is_err() {
            if let Some(before) = before {
                let _ = before.write(&self.pending);
            }
            return Err(SAVE_ERROR);
        }
        self.file = Some(next);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const FIRST: &str = "http://127.0.0.1:17321";
    const SECOND: &str = "http://127.0.0.1:17322";

    /// The folder goes away with the second part.
    struct TempRoot(PathBuf, #[allow(dead_code)] tempfile::TempDir);

    impl TempRoot {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            Self(folder.path().to_owned(), folder)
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
    fn a_second_address_keeps_the_secret_and_the_choices() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        profiles.share_usage(id, true).unwrap();
        profiles.share_sessions(id, true).unwrap();
        let both = [FIRST, "http://100.64.0.1:17321"];
        profiles.save_both(Some(id), "First", both, "").unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.shares_sessions(id));
        let saved = profiles.hubs()[0].endpoint().unwrap();
        assert!(saved.both().is_some());
        // What the Hub has to give back can use both addresses too.
        profiles.share_sessions(id, false).unwrap();
        let key = profiles.name_jobs().next().unwrap().0.to_owned();
        assert!(profiles.name_job(&key).unwrap().endpoint.both().is_some());
        for (second, allowed) in [
            ("", true),
            ("https://hub.example", false),
            ("http://8.8.8.8:17321", false),
            (FIRST, false),
        ] {
            let result = profiles.save_both(Some(id), "First", [FIRST, second], "");
            assert_eq!(result.is_ok(), allowed, "{second}");
        }
        assert!(Profiles::open(&root.0).hubs()[0].second.is_none());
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
        assert!(profiles.share_projects(id, true).is_err());
        profiles.share_sessions(id, true).unwrap();
        assert!(!profiles.shares_projects(id));
        profiles.share_projects(id, true).unwrap();
        let identity = profiles.usage_device(id).unwrap().to_owned();
        profiles.save(Some(id), "Renamed", FIRST, "").unwrap();
        assert!(Profiles::open(&root.0).shares_sessions(id));
        assert!(Profiles::open(&root.0).shares_projects(id));
        assert_eq!(
            Profiles::open(&root.0).usage_device(id),
            Some(identity.as_str())
        );

        profiles
            .save(Some(id), "Moved", SECOND, "fixture-second-secret")
            .unwrap();
        assert!(Profiles::open(&root.0).usage_device(id).is_none());
        assert!(!Profiles::open(&root.0).shares_sessions(id));
        assert!(!Profiles::open(&root.0).shares_projects(id));
        profiles.share_usage(id, true).unwrap();
        assert_eq!(profiles.usage_device(id), Some(identity.as_str()));
        for stop in [Profiles::share_sessions, Profiles::share_usage] {
            profiles.share_usage(id, true).unwrap();
            profiles.share_sessions(id, true).unwrap();
            profiles.share_projects(id, true).unwrap();
            profiles.share_details(id, true).unwrap();
            stop(&mut profiles, id, false).unwrap();
            assert!(!Profiles::open(&root.0).shares_projects(id));
            assert!(!Profiles::open(&root.0).shares_details(id));
        }
        assert!(Profiles::open(&root.0).usage_device(id).is_none());
        assert!(!Profiles::open(&root.0).shares_sessions(id));
    }

    #[test]
    fn an_older_yes_to_sessions_is_no_yes_to_their_details() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        profiles.share_usage(id, true).unwrap();
        assert!(profiles.share_details(id, true).is_err());
        profiles.share_sessions(id, true).unwrap();
        // The file as the version before had it.
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&profiles.path).unwrap()).unwrap();
        for field in ["share_details", "share_projects"] {
            saved["hubs"][0].as_object_mut().unwrap().remove(field);
        }
        fs::write(&profiles.path, saved.to_string()).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.shares_sessions(id));
        assert!(!profiles.shares_details(id) && !profiles.shares_projects(id));

        profiles.share_details(id, true).unwrap();
        assert!(Profiles::open(&root.0).shares_details(id));
        profiles.save(Some(id), "Renamed", FIRST, "").unwrap();
        assert!(profiles.shares_details(id) && !profiles.shares_projects(id));
        profiles
            .save(Some(id), "Moved", SECOND, "fixture-second-secret")
            .unwrap();
        assert!(!profiles.shares_details(id));
    }

    #[test]
    fn additional_history_is_off_by_default_and_belongs_to_the_saved_hub() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (first, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let (second, _) = profiles
            .save(None, "Second", SECOND, "fixture-second-secret")
            .unwrap();
        assert!(!profiles.downloads_history(first) && !profiles.downloads_history(second));
        profiles.download_history(first, true).unwrap();
        profiles.save(Some(first), "Renamed", FIRST, "").unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.downloads_history(first) && !profiles.downloads_history(second));
        profiles
            .save(Some(first), "Renamed", FIRST, "fixture-new-secret")
            .unwrap();
        assert!(!profiles.downloads_history(first));
    }

    #[test]
    fn lifetime_history_requires_its_own_consent_for_each_destination() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (first, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let (second, _) = profiles
            .save(None, "Second", SECOND, "fixture-second-secret")
            .unwrap();
        assert!(profiles.share_lifetime_history(first, true).is_err());
        profiles.share_usage(first, true).unwrap();
        profiles.share_usage(second, true).unwrap();
        assert!(!Profiles::open(&root.0).shares_lifetime_history(first));
        profiles.share_lifetime_history(first, true).unwrap();
        profiles.save(Some(first), "Renamed", FIRST, "").unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.shares_lifetime_history(first));
        assert!(!profiles.shares_lifetime_history(second));
        profiles.share_usage(first, false).unwrap();
        profiles.share_usage(first, true).unwrap();
        assert!(!profiles.shares_lifetime_history(first));
        profiles.share_lifetime_history(first, true).unwrap();
        profiles
            .save(Some(first), "First", FIRST, "fixture-new-secret")
            .unwrap();
        assert!(!profiles.shares_lifetime_history(first));
    }

    #[test]
    fn a_failed_lifetime_opt_out_stops_sharing_for_this_run() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        profiles.share_usage(id, true).unwrap();
        profiles.share_lifetime_history(id, true).unwrap();
        profiles.path = root.0.clone();
        assert!(profiles.share_lifetime_history(id, false).is_err());
        assert!(!profiles.shares_lifetime_history(id));
    }

    #[test]
    fn spend_has_a_choice_of_its_own_and_is_taken_back() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let hub = profiles.save(None, "First", FIRST, "fixture-first-secret");
        let id = hub.unwrap().0;
        assert!(profiles.share_spend(id, true).is_err());
        profiles.share_usage(id, true).unwrap();
        // The file as the version before had it.
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&profiles.path).unwrap()).unwrap();
        let hub = saved["hubs"][0].as_object_mut().unwrap();
        assert_eq!(hub.remove("share_spend"), Some(false.into()));
        fs::write(&profiles.path, saved.to_string()).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.usage_device(id).is_some() && !profiles.shares_spend(id));

        type Choice = fn(&mut Profiles, u64) -> Result<(), &'static str>;
        let ends: [Choice; 4] = [
            |profiles, id| profiles.share_spend(id, false),
            |profiles, id| profiles.share_usage(id, false),
            |profiles, id| {
                let moved = profiles.save(Some(id), "Moved", SECOND, "fixture-second-secret");
                moved.map(|_| ())
            },
            |profiles, id| profiles.remove(id),
        ];
        for end in ends {
            profiles.share_usage(id, true).unwrap();
            profiles.share_spend(id, true).unwrap();
            // Sessions are another choice, and a new name changes none.
            profiles.share_sessions(id, true).unwrap();
            profiles.share_sessions(id, false).unwrap();
            profiles.abandon_names(false).unwrap();
            assert!(Profiles::open(&root.0).shares_spend(id));
            end(&mut profiles, id).unwrap();
            let saved = Profiles::open(&root.0);
            assert!(!saved.shares_spend(id));
            assert_eq!(saved.name_jobs().count(), 1);
            profiles.abandon_names(false).unwrap();
        }
    }

    #[test]
    fn a_new_device_id_moves_this_computer_on_every_hub() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let random = profiles.computer().to_owned();
        let mut hubs = Vec::new();
        for (name, address) in [("First", FIRST), ("Second", SECOND)] {
            let hub = profiles.save(None, name, address, "fixture-first-secret");
            hubs.push(hub.unwrap().0);
        }
        profiles.share_usage(hubs[0], true).unwrap();
        profiles.share_sessions(hubs[0], true).unwrap();
        profiles.share_projects(hubs[0], true).unwrap();
        let owner = profiles.enable_titles(hubs[0]).unwrap();
        profiles.mark_title_grant(hubs[0], &owner, true).unwrap();

        for no in ["rust-desktop", "a\nb", ".."] {
            assert!(profiles.choose_id(no).is_err());
        }
        profiles.choose_id(" Desk PC ").unwrap();
        let jobs = |profiles: &Profiles| -> Vec<_> {
            let keys = profiles.name_jobs().map(|(key, _)| key.to_owned());
            let jobs = keys.map(|key| profiles.name_job(&key).unwrap());
            jobs.map(|job| (job.device, job.removes)).collect()
        };
        for profiles in [&profiles, &Profiles::open(&root.0)] {
            assert_eq!(profiles.chosen_id(), "Desk PC");
            assert_eq!(profiles.usage_device(hubs[0]), Some("Desk PC"));
            assert_eq!(profiles.usage_device(hubs[1]), None);
            // Only the Hub with the usage has something to remove. The choices stay.
            assert_eq!(jobs(profiles), [(random.clone(), true)]);
            assert!(profiles.shares_projects(hubs[0]) && profiles.removes_device(&random));
            assert!(profiles.title_grant(hubs[0]).is_none());
            assert_eq!(profiles.cleanup_job(&owner).unwrap().device, random);
        }
        // The new device is no reason to keep the old one.
        profiles.share_projects(hubs[0], false).unwrap();
        profiles.share_projects(hubs[0], true).unwrap();
        assert_eq!(jobs(&profiles), [(random.clone(), true)]);

        // The first ID is this computer again.
        profiles.choose_id("").unwrap();
        assert_eq!(profiles.computer(), random);
        assert_eq!(jobs(&profiles), [("Desk PC".to_owned(), true)]);
        profiles.abandon_names(false).unwrap();
        assert_eq!(jobs(&profiles).len(), 1);
        profiles.abandon_names(true).unwrap();
        assert!(jobs(&Profiles::open(&root.0)).is_empty());
    }

    #[test]
    fn an_earlier_version_reads_the_file_after_an_id_was_chosen() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let random = profiles.computer().to_owned();
        let hub = profiles.save(None, "First", FIRST, "fixture-first-secret");
        let id = hub.unwrap().0;
        profiles.share_usage(id, true).unwrap();
        profiles.share_sessions(id, true).unwrap();
        for name in ["Desk PC", "Laptop"] {
            let owner = profiles.enable_titles(id).unwrap();
            profiles.mark_title_grant(id, &owner, true).unwrap();
            profiles.choose_id(name).unwrap();
        }
        let owner = profiles.enable_titles(id).unwrap();
        profiles.mark_title_grant(id, &owner, true).unwrap();
        profiles.disable_titles(id).unwrap();
        let read = || -> serde_json::Value {
            serde_json::from_slice(&fs::read(root.0.join("hub-profiles.json")).unwrap()).unwrap()
        };
        let mut saved = read();
        // It wants a random ID everywhere, or else it knows none of the Hubs.
        assert_eq!(saved["producer_id"], *random);
        let titles = saved["title_cleanup"].as_array().unwrap();
        assert!(titles.len() == 3 && titles.iter().all(|job| job["device"] == *random));
        let mut devices: Vec<_> = (profiles.cleanup_owners())
            .map(|owner| profiles.cleanup_job(owner).unwrap().device)
            .collect();
        devices.sort();
        let mut names = ["Desk PC", "Laptop", &random];
        names.sort_unstable();
        assert_eq!(devices, names);

        // It leaves out what it doesn't know, sends under the random ID and cleans up there.
        let mut jobs: Vec<_> = (profiles.name_jobs())
            .map(|(key, _)| profiles.name_job(key).unwrap().device)
            .collect();
        jobs.sort();
        let mut old = ["Desk PC", &random];
        old.sort_unstable();
        assert_eq!(jobs, old);
        saved.as_object_mut().unwrap().remove("device_id");
        let titles = saved["title_cleanup"].as_array_mut().unwrap();
        for job in titles.iter_mut() {
            job.as_object_mut().unwrap().remove("chosen");
        }
        titles.remove(1);
        fs::write(&profiles.path, saved.to_string()).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert_eq!(profiles.name_jobs().count(), 2);
        let mut devices: Vec<_> = (profiles.cleanup_owners())
            .map(|owner| profiles.cleanup_job(owner).unwrap().device)
            .collect();
        devices.sort();
        assert_eq!(devices, names);
        assert_eq!(profiles.hubs().len(), 1);
        assert_eq!(profiles.usage_device(id), Some("Laptop"));
        assert!(profiles.removes_device(&random) && read()["device_id"] == "Laptop");
        // If it saved nothing, the list of the Hub shows that it was there.
        profiles.abandon_names(true).unwrap();
        profiles.retire_random(id, ["Laptop"].into_iter()).unwrap();
        assert!(!profiles.removes_device(&random));
        let listed = ["Laptop", &random];
        for _ in 0..2 {
            profiles.retire_random(id, listed.into_iter()).unwrap();
            assert_eq!(profiles.name_jobs().count(), 1);
        }
        assert!(profiles.removes_device(&random));
        // A random ID that is in use stays.
        profiles.choose_id("").unwrap();
        profiles.retire_random(id, listed.into_iter()).unwrap();
        assert!(!profiles.removes_device(&random));
    }

    #[test]
    fn each_saved_cleanup_is_judged_alone() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        for address in [FIRST, SECOND] {
            profiles.save(None, "Hub", address, "secret").unwrap();
        }
        let mut next = profiles.file.clone().unwrap();
        let device = next.own_id().cloned().unwrap_or_else(new_uuid);
        next.clean_up(0, device.clone(), false);
        next.clean_up(1, device.clone(), true);
        profiles.install(next.clone()).unwrap();
        let path = root.0.join("hub-cleanup.json");
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let names = || saved["names"].as_array().unwrap().clone();
        let change = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut saved = saved.clone();
            change(&mut saved);
            fs::write(&path, saved.to_string()).unwrap();
            let file = Profiles::open(&root.0).file.unwrap();
            assert!(file.valid());
            file
        };
        // One that can't be used doesn't take the other one with it.
        let file = change(&|saved| saved["names"][0]["address"] = "nowhere".into());
        assert_eq!(file.name_cleanup.len(), 1);
        assert!(file.name_cleanup[0].address.starts_with(SECOND));
        // An earlier version gave the number of a removed Hub to no other one yet.
        let file = change(&|saved| saved["names"][1]["id"] = 9.into());
        assert_eq!((file.name_cleanup.len(), file.next_id), (2, 10));
        assert_eq!(file.name_cleanup[1].id, 9);
        // Two entries with one key both stay.
        let file = change(&|saved| {
            let key = saved["names"][0]["key"].clone();
            saved["names"][1]["key"] = key;
        });
        assert_eq!(file.name_cleanup.len(), 2);

        // The file of a newer version is left alone, and what this one adds is kept beside it.
        let newer = serde_json::json!({"version": 2, "names": {"new": "form"}}).to_string();
        fs::write(&path, &newer).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.file.as_ref().unwrap().name_cleanup.is_empty());
        let mut next = profiles.file.clone().unwrap();
        next.clean_up(0, device, false);
        profiles.install(next).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        let known = || Profiles::open(&root.0).file.unwrap().name_cleanup.len();
        assert_eq!((known(), known()), (1, 1));
        // Without the other file, everything is in the usual one again.
        fs::remove_file(&path).unwrap();
        assert_eq!((known(), known()), (1, 1));
        assert!(path.exists() && !root.0.join("hub-cleanup.v1.json").exists());
        assert_eq!(names().len(), 2);
    }

    #[test]
    fn an_id_from_before_the_sharing_is_kept_by_an_earlier_version() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let random = profiles.computer().to_owned();
        profiles.choose_id("Desk PC").unwrap();
        // Its first start and one with only the file of the agent end up the same.
        for _ in 0..2 {
            assert_eq!(
                this_computer::random(&this_computer::shared(&root.0)).as_deref(),
                Some(&*random)
            );
            assert_eq!(profiles.computer(), "Desk PC");
            let _ = fs::remove_file(&profiles.path);
            profiles = Profiles::open(&root.0);
        }
        let hub = profiles.save(None, "First", FIRST, "fixture-first-secret");
        let id = hub.unwrap().0;
        profiles.share_usage(id, true).unwrap();
        assert_eq!(profiles.usage_device(id), Some("Desk PC"));
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&profiles.path).unwrap()).unwrap();
        assert_eq!(saved["producer_id"], *random);
        assert_eq!(
            this_computer::chosen(&this_computer::shared(&root.0), &random).as_deref(),
            Some("Desk PC")
        );
        // Without any earlier random ID, both files get the same new one.
        fs::remove_file(&profiles.path).unwrap();
        fs::write(root.0.join("hub-device.json"), r#"{"chosen":"Desk PC"}"#).unwrap();
        let mut profiles = Profiles::open(&root.0);
        let hub = profiles.save(None, "First", FIRST, "fixture-first-secret");
        profiles.share_usage(hub.unwrap().0, true).unwrap();
        let producer = profiles.random_id().unwrap();
        assert_eq!(
            this_computer::random(&this_computer::shared(&root.0)).as_deref(),
            Some(producer)
        );
    }

    #[test]
    fn a_hub_gives_sessions_back_when_any_part_of_their_sharing_ends() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let hub = profiles.save(None, "First", FIRST, "fixture-first-secret");
        let id = hub.unwrap().0;
        profiles.share_usage(id, true).unwrap();
        profiles.share_usage(id, false).unwrap();
        assert_eq!(profiles.name_jobs().count(), 0);
        type Choice = fn(&mut Profiles, u64, bool) -> Result<(), &'static str>;
        let ends: [Choice; 4] = [
            Profiles::share_details,
            Profiles::share_sessions,
            Profiles::share_usage,
            |profiles, id, _| profiles.remove(id),
        ];
        for end in ends {
            profiles.share_usage(id, true).unwrap();
            profiles.share_sessions(id, true).unwrap();
            profiles.share_details(id, true).unwrap();
            assert_eq!(profiles.name_jobs().count(), 0);
            end(&mut profiles, id, false).unwrap();
            assert_eq!(profiles.name_jobs().count(), 1);
            profiles.abandon_names(false).unwrap();
        }
    }

    #[test]
    fn a_hub_with_project_names_is_kept_until_they_are_gone() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let share = |profiles: &mut Profiles| {
            profiles.share_usage(id, true).unwrap();
            profiles.share_sessions(id, true).unwrap();
            profiles.share_projects(id, true).unwrap();
        };
        let jobs = |profiles: &Profiles| profiles.name_jobs().count();
        share(&mut profiles);
        assert_eq!(jobs(&profiles), 0);
        profiles.share_projects(id, false).unwrap();
        assert_eq!(jobs(&profiles), 1);
        // The connected Hub gets the usage without names anyway.
        let summary = |tokens: u64| move |_: &str| Some(serde_json::json!({ "tokens": tokens }));
        let sent = |profiles: &Profiles| {
            let key = profiles.name_jobs().next().unwrap().0;
            profiles.name_job(key).unwrap().summary
        };
        profiles.keep_last_summary(Some(id), summary(1)).unwrap();
        assert!(sent(&profiles).is_none());
        // A new yes needs no removal.
        profiles.share_projects(id, true).unwrap();
        assert_eq!(jobs(&profiles), 0);

        // The totals stay those from the end of the sharing, also after a restart.
        profiles.share_usage(id, false).unwrap();
        profiles.keep_last_summary(Some(id), |_| None).unwrap();
        assert!(sent(&profiles).is_none());
        profiles.keep_last_summary(Some(id), summary(2)).unwrap();
        let mut profiles = Profiles::open(&root.0);
        profiles.keep_last_summary(Some(id), summary(3)).unwrap();
        assert_eq!(&sent(&profiles).unwrap()[..], br#"{"tokens":2}"#);
        let key = profiles.name_jobs().next().unwrap().0.to_owned();
        profiles.finish_names(&key).unwrap();
        assert_eq!(jobs(&Profiles::open(&root.0)), 0);

        // A new address and the removal of the Hub leave the old one to clear.
        share(&mut profiles);
        profiles
            .save(Some(id), "Moved", SECOND, "fixture-second-secret")
            .unwrap();
        share(&mut profiles);
        profiles.remove(id).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert_eq!(jobs(&profiles), 2);
        assert!(
            profiles
                .name_jobs()
                .all(|(key, _)| profiles.name_job(key).is_ok())
        );
        let raw = fs::read_to_string(&profiles.path).unwrap();
        assert!(!raw.contains("fixture-"));
        profiles.abandon_names(false).unwrap();
        assert_eq!(jobs(&Profiles::open(&root.0)), 0);
    }

    #[test]
    fn only_a_verified_title_destination_is_kept_for_cleanup() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        let (id, _) = profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        profiles.share_usage(id, true).unwrap();
        profiles.share_sessions(id, true).unwrap();
        profiles.enable_titles(id).unwrap();
        profiles.disable_titles(id).unwrap();
        assert!(profiles.cleanup_owners().next().is_none());

        let owner = profiles.enable_titles(id).unwrap();
        profiles.mark_title_grant(id, &owner, false).unwrap();
        let device = profiles.usage_device(id).unwrap().to_owned();
        profiles
            .save(Some(id), "Moved", SECOND, "fixture-second-secret")
            .unwrap();
        profiles.remove(id).unwrap();
        let mut reopened = Profiles::open(&root.0);
        let job = reopened
            .file
            .as_ref()
            .unwrap()
            .title_cleanup
            .first()
            .unwrap();
        let original = Endpoint::address(FIRST).unwrap();
        let changed = Endpoint::address(SECOND).unwrap();
        assert_eq!(job.address, original.as_str());
        assert_eq!(job.owner, owner);
        assert_eq!(job.device, device);
        assert_eq!(
            secrets::unprotect(
                &job.protected_secret,
                Some(scope(id, original.as_str()).as_bytes())
            )
            .unwrap(),
            b"fixture-first-secret",
        );
        assert!(
            secrets::unprotect(
                &job.protected_secret,
                Some(scope(id, changed.as_str()).as_bytes())
            )
            .is_err()
        );
        assert!(reopened.cleanup_job(&owner).is_ok());
        reopened.finish_cleanup(&owner).unwrap();
        assert!(Profiles::open(&root.0).cleanup_owners().next().is_none());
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
    fn older_files_open_with_live_uploads_and_keep_their_connection() {
        let root = TempRoot::new();
        let mut profiles = Profiles::open(&root.0);
        assert!(!profiles.is_client());
        assert_eq!(profiles.upload_minutes(), 0);
        profiles
            .save(None, "First", FIRST, "fixture-first-secret")
            .unwrap();
        let mut older = serde_json::to_value(profiles.file.as_ref().unwrap()).unwrap();
        for field in ["client", "upload_minutes"] {
            older.as_object_mut().unwrap().remove(field).unwrap();
        }
        profile_json::write(&profiles.path, &older).unwrap();

        let mut profiles = Profiles::open(&root.0);
        assert!(profiles.is_client() && profiles.resume().unwrap().is_some());
        assert_eq!(profiles.upload_minutes(), 0);
        // A rejected secret pauses the connection without leaving the method.
        profiles.pause().unwrap();
        assert!(profiles.is_client() && !profiles.resumes_on_startup());
        profiles.set_upload_minutes(20).unwrap();
        profiles.set_client(false).unwrap();
        let mut profiles = Profiles::open(&root.0);
        assert!(!profiles.is_client() && !profiles.resumes_on_startup());
        assert_eq!((profiles.upload_minutes(), profiles.hubs().len()), (20, 1));

        assert!(profiles.set_upload_minutes(7).is_err());
        profiles.file.as_mut().unwrap().upload_minutes = 7;
        assert!(!profiles.file.as_ref().unwrap().valid());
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
