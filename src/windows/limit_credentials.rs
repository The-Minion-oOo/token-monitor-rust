//! The credentials the user saved for limits, each encrypted for the current Windows user
//! and bound to its check, its account slot and the host it is sent to.

use super::limit_providers;
use super::profile_json::{self, Stored};
use super::tool_limits::{self, Credential};
use crate::dpapi;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::Path;
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const FILE_LIMIT: u64 = 4 * 1024 * 1024;
/// The desktop app stops at the same number for one provider.
const ACCOUNTS: usize = 21;
const SAVE_ERROR: &str = "Could not save the credential.";

/// One saved account. Everything that names it stays inside `protected`.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub(super) struct Record {
    pub(super) id: u64,
    pub(super) check: String,
    /// The adapter's own host. Empty when the user chose the server, which is sealed too.
    host: String,
    protected: Vec<u8>,
}

fn scope(id: u64, check: &str, host: &str) -> String {
    format!("token-monitor-rust/limit/{check}/{id}/{host}")
}

fn seal(id: u64, check: &str, host: &str, credential: &Credential) -> io::Result<Vec<u8>> {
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
    serde_json::to_writer(&mut length, credential)?;
    let mut text = Zeroizing::new(Vec::with_capacity(length.0));
    serde_json::to_writer(&mut *text, credential)?;
    dpapi::protect(&text, Some(scope(id, check, host).as_bytes()))
}

impl Record {
    fn unseal(&self) -> Option<Credential> {
        let scope = scope(self.id, &self.check, &self.host);
        let text = dpapi::unprotect(&self.protected, Some(scope.as_bytes())).ok()?;
        serde_json::from_slice(&Zeroizing::new(text)).ok()
    }

    /// The credential, if it was saved here by this Windows user for the host it goes to.
    pub(super) fn open(&self) -> Option<Credential> {
        let credential = self.unseal()?;
        let host = tool_limits::destination(&self.check, &credential)?;
        (host == self.host).then_some(credential)
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Saved {
    version: u8,
    next_id: u64,
    accounts: Vec<Record>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_id: 1,
            accounts: Vec::new(),
        }
    }
}

impl Saved {
    fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        self.version == VERSION
            && self.next_id != 0
            && self.accounts.iter().all(|account| {
                account.id != 0
                    && account.id < self.next_id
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
}

impl Credentials {
    pub(super) fn open(state_root: &Path) -> Self {
        let saved = Stored::open(state_root.join("limit-credentials.json"), load);
        Self { saved }
    }

    /// The saved accounts of a check. A check this version doesn't know is kept and ignored.
    pub(super) fn accounts(&self, check: &str) -> impl Iterator<Item = &Record> {
        let accounts = self.saved.value.accounts.iter();
        accounts.filter(move |account| account.check == check)
    }

    /// Saves a credential the user chose to keep, in place of `replace` or as another
    /// account, and returns its slot. A credential that is already saved stays as it is.
    #[allow(dead_code)] // For the single Limits page.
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
        // A check from a newer version is kept as long as this user can open it.
        next.accounts.retain(|account| {
            let opened = account.unseal();
            if account.check == check && opened.as_ref() == Some(credential) {
                same = Some(account.id);
            }
            if opened.is_none() {
                lost.push(account.clone());
            }
            opened.is_some()
        });
        if let Some(id) = same.filter(|same| replace.is_none_or(|id| id == *same)) {
            return Ok(id);
        }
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
        let id = next.next_id;
        next.next_id = id.checked_add(1).ok_or(SAVE_ERROR)?;
        next.accounts.push(Record {
            id,
            check: check.into(),
            host: host.into(),
            protected: seal(id, check, host, credential).map_err(|_| SAVE_ERROR)?,
        });
        let kept = !lost.is_empty();
        if kept {
            // Only those, so an account that is removed later doesn't stay in the copy.
            let lost = Saved {
                accounts: lost,
                ..next.clone()
            };
            profile_json::unreadable(&self.saved.path)
                .and_then(|path| profile_json::write(&path, &lost))
                .map_err(|_| SAVE_ERROR)?;
        }
        self.install(next)?;
        // An unreadable file that opens again is used as it is, without this account.
        if !self.saved.value.accounts.iter().any(|known| known.id == id) {
            return Err("Loaded the saved credentials. Check them and try again.");
        }
        if kept {
            self.saved.message = Some(
                "Saved. The credentials this Windows user can't open were kept beside the new file.",
            );
        }
        Ok(id)
    }

    #[allow(dead_code)] // For the single Limits page.
    pub(super) fn remove(&mut self, id: u64) -> Result<(), &'static str> {
        let mut next = self.saved.value.clone();
        next.accounts.retain(|account| account.id != id);
        self.install(next)
    }

    fn install(&mut self, next: Saved) -> Result<(), &'static str> {
        if next != self.saved.value && !self.saved.save(next, load) {
            return Err(self.saved.message.unwrap_or(SAVE_ERROR));
        }
        Ok(())
    }

    #[allow(dead_code)] // For the single Limits page.
    pub(super) fn message(&self) -> Option<&'static str> {
        self.saved.message
    }
}

#[cfg(test)]
mod tests;
