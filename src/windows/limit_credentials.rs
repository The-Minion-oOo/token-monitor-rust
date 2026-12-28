//! The credentials the user saved for limits, each encrypted for the current user
//! and bound to its check, its account and the host it is sent to.

use super::limit_providers;
use super::profile_json::{self, Stored};
use super::tool_limits::{self, Credential};
#[cfg(windows)]
pub(super) use crate::dpapi as vault;
#[cfg(unix)]
pub(super) use crate::keyring as vault;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use zeroize::Zeroizing;

pub(super) mod renewals;

const FILE: &str = "limit-credentials.json";
const VERSION: u8 = 1;
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
/// The desktop app stops at the same number for one provider.
const ACCOUNTS: usize = 21;
const SAVE_ERROR: &str = "Could not save the credential.";

/// One saved account. Everything that names it stays inside `protected`.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(super) struct Record {
    /// Random, so no other account ever had it. It stays when the credential is replaced.
    pub(super) id: u64,
    pub(super) check: String,
    /// The adapter's own host. Empty when the user chose the server, which is sealed too.
    host: String,
    /// Base64 of what Windows encrypted, or this app with the key in the keyring of the user.
    protected: String,
    /// The name the user gave the account, encrypted too. A key could be typed there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
}

const NAME_SCOPE: &str = "token-monitor-rust/limit-name";
const NAME_LIMIT: usize = 64;

fn scope(id: u64, check: &str, host: &str) -> String {
    format!("token-monitor-rust/limit/{check}/{id}/{host}")
}

pub(super) fn seal(scope: &str, value: &impl Serialize) -> io::Result<String> {
    struct Length(usize);
    impl Write for Length {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    // A buffer that grows would leave copies behind.
    let mut length = Length(0);
    serde_json::to_writer(&mut length, value)?;
    let mut text = Zeroizing::new(Vec::with_capacity(length.0));
    serde_json::to_writer(&mut *text, value)?;
    let protected = vault::protect(&text, Some(scope.as_bytes()))?;
    Ok(STANDARD.encode(protected))
}

/// `InvalidData` is damage. After any other error it may open later, or for another user.
pub(super) fn unseal<T: DeserializeOwned>(scope: &str, protected: &str) -> io::Result<T> {
    let damaged = || io::Error::from(io::ErrorKind::InvalidData);
    let protected = STANDARD.decode(protected).map_err(|_| damaged())?;
    let text = vault::unprotect(&protected, Some(scope.as_bytes()));
    let text = text.map_err(|error| {
        if vault::is_damage(&error) {
            damaged()
        } else {
            error
        }
    })?;
    serde_json::from_slice(&Zeroizing::new(text)).map_err(|_| damaged())
}

/// Why nothing was saved. Without a keyring a credential isn't written at all.
fn unsealed(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::PermissionDenied if cfg!(unix) => {
            "Not saved. Unlock the keyring of this computer or allow its use, then try again."
        }
        io::ErrorKind::Unsupported if cfg!(unix) => {
            "Not saved. The keyring of this computer is unavailable."
        }
        _ => SAVE_ERROR,
    }
}

impl Record {
    fn unseal(&self) -> io::Result<Credential> {
        unseal(&scope(self.id, &self.check, &self.host), &self.protected)
    }

    /// The account as its check needs it. Without the name, renaming asks nothing again.
    pub(super) fn unnamed(&self) -> Self {
        Self {
            name: None,
            ..self.clone()
        }
    }

    /// Tells this credential from the one that replaces it, and nothing about either.
    pub(super) fn mark(&self) -> String {
        format!("{:x}", Sha256::digest(&self.protected))
    }

    /// The credential, if it was saved here for the host it goes to. Only `InvalidData` is
    /// final. After any other error it may open later. This can wait for the keyring.
    pub(super) fn open(&self) -> io::Result<Credential> {
        vault::unlock(false)?;
        let credential = self.unseal()?;
        let host = tool_limits::destination(&self.check, &credential);
        (host == Some(self.host.as_str()))
            .then_some(credential)
            .ok_or_else(|| io::ErrorKind::InvalidData.into())
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Saved {
    version: u8,
    accounts: Vec<Record>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: VERSION,
            accounts: Vec::new(),
        }
    }
}

impl Saved {
    fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        self.version == VERSION
            && self.accounts.iter().all(|account| {
                account.id != 0
                    && ids.insert(account.id)
                    && !account.check.is_empty()
                    && !account.protected.is_empty()
            })
    }
}

fn load(path: &Path) -> io::Result<Saved> {
    match profile_json::read_limited::<Saved>(path, FILE_LIMIT) {
        Ok(saved) if saved.valid() => Ok(saved),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(error) => Err(error),
    }
}

pub(super) struct Credentials {
    saved: Stored<Saved>,
    names: BTreeMap<u64, String>,
    /// Some names wait for the keyring.
    closed_names: bool,
    keyring: Keyring,
    cleanup_failed: Arc<AtomicBool>,
}

/// Asks the keyring away from the windows, which look at the answer later.
struct Keyring {
    is_open: Arc<dyn Fn() -> bool + Send + Sync>,
    unlock: Arc<dyn Fn(bool) -> io::Result<()> + Send + Sync>,
    /// Called on the asking thread after each answer.
    answered: Arc<dyn Fn() + Send + Sync>,
    /// Whether the question that is open now can make a key.
    asking: Option<(bool, Receiver<()>)>,
    asked: bool,
}

impl Default for Keyring {
    fn default() -> Self {
        Self {
            is_open: Arc::new(vault::is_open),
            unlock: Arc::new(vault::unlock),
            answered: Arc::new(|| ()),
            asking: None,
            asked: false,
        }
    }
}

impl Keyring {
    fn ask(&mut self, create: bool) {
        let (done, asking) = mpsc::channel();
        let (unlock, answered) = (Arc::clone(&self.unlock), Arc::clone(&self.answered));
        self.asked = true;
        self.asking = Some((create, asking));
        // Without a thread the question counts as answered, and what needs the key fails.
        let _ = thread::Builder::new()
            .name("keyring".into())
            .spawn(move || {
                let _ = unlock(create);
                drop(done);
                answered();
            });
    }
}

impl Credentials {
    pub(super) fn open(state_root: &Path) -> Self {
        let saved = Stored::open(state_root.join(FILE), load);
        let mut credentials = Self {
            saved,
            names: BTreeMap::new(),
            closed_names: false,
            keyring: Keyring::default(),
            cleanup_failed: Arc::default(),
        };
        credentials.read_names();
        credentials.tidy();
        credentials
    }

    /// `answered` runs on another thread when the keyring has answered.
    pub(super) fn notify(mut self, answered: impl Fn() + Send + Sync + 'static) -> Self {
        self.keyring.answered = Arc::new(answered);
        self
    }

    fn read_names(&mut self) {
        self.names.clear();
        let named = self.saved.value.accounts.iter();
        let mut named = named.filter_map(|account| Some((account.id, account.name.as_ref()?)));
        self.closed_names = !(self.keyring.is_open)() && named.clone().next().is_some();
        if !self.closed_names {
            let open = |(id, name): (u64, &String)| Some((id, unseal(NAME_SCOPE, name).ok()?));
            self.names.extend(named.by_ref().filter_map(open));
        }
    }

    /// Reads the names once the keyring is open. The first call asks it, without waiting.
    pub(super) fn open_names(&mut self) {
        if self.closed_names && (self.keyring.is_open)() {
            self.read_names();
        } else if self.closed_names && !self.keyring.asked {
            self.keyring.ask(false);
        }
    }

    /// Whether the keyring has answered, so that a change to the accounts doesn't wait for it.
    /// The first call asks it. `create` is for a change that needs a key.
    pub(super) fn answered(&mut self, create: bool) -> bool {
        if (self.keyring.is_open)() {
            self.keyring.asking = None;
            self.open_names();
            return true;
        }
        if let Some((creates, asking)) = &self.keyring.asking {
            if asking.try_recv() == Err(TryRecvError::Empty) {
                return false;
            }
            let enough = *creates || !create;
            self.keyring.asking = None;
            if enough {
                return true;
            }
        }
        vault::ask_again();
        self.keyring.ask(create);
        false
    }

    pub(super) fn name(&self, id: u64) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    /// The saved accounts there are. `None` when the file couldn't be read.
    pub(super) fn ids(&self) -> Option<Vec<u64>> {
        let accounts = self.saved.value.accounts.iter();
        (!self.saved.unreadable).then(|| accounts.map(|account| account.id).collect())
    }

    /// An empty name takes the current one away.
    pub(super) fn rename(&mut self, id: u64, name: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.chars().count() > NAME_LIMIT || name.chars().any(char::is_control) {
            return Err("Use a name of up to 64 characters.");
        }
        if name == self.name(id).unwrap_or_default() {
            return Ok(());
        }
        let sealed = match name {
            "" => None,
            name => Some(seal(NAME_SCOPE, &name).map_err(unsealed)?),
        };
        let mut next = self.saved.value.clone();
        let mut accounts = next.accounts.iter_mut();
        let account = accounts.find(|account| account.id == id);
        account.ok_or("This credential isn't saved any more.")?.name = sealed;
        self.install(next)
    }

    /// The saved accounts of a check. A check this version doesn't know is kept and ignored.
    pub(super) fn accounts(&self, check: &str) -> impl Iterator<Item = &Record> {
        let accounts = self.saved.value.accounts.iter();
        accounts.filter(move |account| account.check == check)
    }

    pub(super) fn matching_saved(&self, check: &str, credential: &Credential) -> Option<u64> {
        self.accounts(check)
            .find(|record| {
                record
                    .unseal()
                    .as_ref()
                    .is_ok_and(|saved| saved == credential)
            })
            .map(|record| record.id)
    }

    /// Saves a credential the user chose to keep, in place of `replace` or as another
    /// account, and returns its id. A credential that is already saved stays as it is.
    pub(super) fn save(
        &mut self,
        replace: Option<u64>,
        check: &str,
        credential: &Credential,
    ) -> Result<u64, &'static str> {
        let host = tool_limits::destination(check, credential)
            .ok_or("Check the credential and the fields beside it.")?;
        let entry = limit_providers::find(check).ok_or(SAVE_ERROR)?;
        let mut next = self.saved.value.clone();
        let mut lost = Vec::new();
        let mut same = None;
        // One that can't be opened now stays, and so does a check from a newer version.
        next.accounts.retain(|account| {
            let opened = account.unseal();
            if account.check == check && opened.as_ref().is_ok_and(|known| known == credential) {
                same = Some(account.id);
            }
            let damaged = opened.is_err_and(|error| error.kind() == io::ErrorKind::InvalidData);
            if damaged && Some(account.id) != replace {
                lost.push(account.clone());
            }
            !damaged
        });
        if let Some(id) = same.filter(|same| replace.is_none_or(|id| id == *same)) {
            return Ok(id);
        }
        let mut before = self.saved.value.accounts.iter();
        let before = before.find(|account| Some(account.id) == replace);
        let name = before.and_then(|account| account.name.clone());
        // Grok has one account in the desktop app.
        next.accounts
            .retain(|account| Some(account.id) != replace && Some(account.id) != same);
        if entry.id == "grok" {
            next.accounts.retain(|account| account.check != check);
        }
        let own = next.accounts.iter();
        let own = own.filter(|account| entry.adapters.contains(&account.check.as_str()));
        if own.count() >= ACCOUNTS {
            return Err("Remove an account of this provider first.");
        }
        let id = match before {
            Some(account) => account.id,
            None => new_id().map_err(|_| SAVE_ERROR)?,
        };
        next.accounts.push(Record {
            id,
            check: check.into(),
            host: host.into(),
            protected: seal(&scope(id, check, host), credential).map_err(unsealed)?,
            name,
        });
        if serde_json::to_vec_pretty(&next).map_or(true, |text| text.len() as u64 > FILE_LIMIT) {
            return Err("The saved credentials take too much space. Remove one first.");
        }
        let checked = self
            .saved
            .value
            .accounts
            .iter()
            .try_fold(true, |checked, old| {
                let stays =
                    next.accounts.contains(old) || lost.contains(old) || same == Some(old.id);
                Ok::<_, io::Error>((stays || clear_copies(&self.saved.path, old)?) && checked)
            });
        let checked = checked.map_err(|_| SAVE_ERROR)?;
        let mut kept = None;
        if !lost.is_empty() {
            // Only those, so an account that is removed later doesn't stay in the copy.
            let lost = Saved {
                accounts: lost,
                ..next.clone()
            };
            let path = profile_json::unreadable(&self.saved.path).map_err(|_| SAVE_ERROR)?;
            profile_json::write(&path, &lost).map_err(|_| SAVE_ERROR)?;
            kept = Some(path);
        }
        if let Err(error) = self.install(next) {
            // They are all still in the file that couldn't be replaced.
            if let Some(kept) = kept {
                let _ = fs::remove_file(kept);
            }
            return Err(error);
        }
        // An unreadable file that opens again is used as it is, without this account.
        if !self.saved.value.accounts.iter().any(|known| known.id == id) {
            return Err("Loaded the saved credentials. Check them and try again.");
        }
        if !checked {
            self.saved.message = Some(
                "Saved. A damaged limit-credentials.unreadable file can still hold the earlier credential. Delete that file if you don't need it.",
            );
        } else if kept.is_some() {
            self.saved.message =
                Some("Saved. The damaged credentials were kept beside the new file.");
        }
        Ok(id)
    }

    /// Deletes an account here and wherever else this app left it. After an error it is
    /// still listed, so it can be removed again.
    pub(super) fn remove(&mut self, id: u64) -> Result<(), &'static str> {
        if self.saved.unreadable {
            return Err("Could not read the saved credentials, so nothing was removed.");
        }
        let mut next = self.saved.value.clone();
        let accounts = &mut next.accounts;
        let place = accounts.iter().position(|account| account.id == id);
        let gone = accounts.remove(place.ok_or("This credential isn't saved any more.")?);
        let checked = clear_copies(&self.saved.path, &gone)
            .map_err(|_| "Could not remove every copy of the credential. Try again.")?;
        self.install(next)?;
        if !checked {
            self.saved.message = Some(
                "Removed. A damaged limit-credentials.unreadable file can still hold a copy. Delete that file if you don't need it.",
            );
        }
        Ok(())
    }

    fn install(&mut self, next: Saved) -> Result<(), &'static str> {
        if next != self.saved.value && !self.saved.save(next, load) {
            return Err(self.saved.message.unwrap_or(SAVE_ERROR));
        }
        self.read_names();
        self.tidy();
        Ok(())
    }

    fn tidy(&self) {
        if !self.saved.unreadable
            && let Some(folder) = self.saved.path.parent()
        {
            let renewals = renewals::Renewals::new(folder);
            match renewals.tidy() {
                Ok(()) => self.cleanup_failed.store(false, Ordering::Relaxed),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let failed = Arc::clone(&self.cleanup_failed);
                    let answered = Arc::clone(&self.keyring.answered);
                    let worker = thread::Builder::new().name("limit-renewal-cleanup".into());
                    if worker
                        .spawn(move || {
                            failed.store(renewals.finish_tidy().is_err(), Ordering::Relaxed);
                            answered();
                        })
                        .is_err()
                    {
                        self.cleanup_failed.store(true, Ordering::Relaxed);
                    }
                }
                Err(_) => self.cleanup_failed.store(true, Ordering::Relaxed),
            }
        }
    }

    pub(super) fn message(&self) -> Option<&'static str> {
        self.saved.message.or_else(|| {
            self.cleanup_failed
                .load(Ordering::Relaxed)
                .then_some("Could not remove a renewed credential. Restart Token Monitor to retry.")
        })
    }
}

fn new_id() -> io::Result<u64> {
    let mut id = [0; 8];
    vault::random(&mut id)?;
    Ok(u64::from_le_bytes(id).max(1))
}

/// Takes an account out of the files that were set aside, and deletes what a crash left of
/// a save. Returns false when a file is too damaged to tell what is in it.
fn clear_copies(path: &Path, gone: &Record) -> io::Result<bool> {
    let credential = gone.unseal().ok();
    let mut checked = true;
    for file in fs::read_dir(path.parent().ok_or(io::ErrorKind::NotFound)?)? {
        let file = file?;
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".token-monitor-") && name.ends_with(".tmp") {
            // Other settings use the same names. They have no accounts like these.
            let text = match fs::read(file.path()) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                text => text?,
            };
            let text = String::from_utf8_lossy(&text);
            if text.contains("\"protected\"") && text.contains("\"accounts\"") {
                fs::remove_file(file.path())?;
            }
        } else if name.starts_with("limit-credentials.unreadable-") {
            checked &= clear_copy(&file.path(), gone, credential.as_ref())?;
        }
    }
    Ok(checked)
}

fn clear_copy(path: &Path, gone: &Record, credential: Option<&Credential>) -> io::Result<bool> {
    let mut copy = match profile_json::read::<Value>(path) {
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(false),
        copy => copy?,
    };
    let Some(accounts) = copy.get_mut("accounts").and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let (before, mut checked) = (accounts.len(), true);
    accounts.retain(|account| {
        let Ok(record) = Record::deserialize(account) else {
            checked = false;
            return true;
        };
        // Another account that this user can't open stays as it is.
        record.id != gone.id
            && (credential.is_none() || record.unseal().ok().as_ref() != credential)
    });
    if accounts.len() < before {
        profile_json::write(path, &copy)?;
    }
    Ok(checked)
}

#[cfg(test)]
pub(super) mod tests;
