//! The history of the background checks. Its keys can't be guessed without a secret that
//! only this user can open.

use super::{Accounts, FILE_LIMIT, SEEN, VISIBLE, add, add_up, drop_oldest, expire, hash};
use crate::windows::codex_limits::rpc;
use crate::windows::limit_checks::{Job, Origin};
use crate::windows::limit_credentials::{seal, unseal, vault};
use crate::windows::limit_readings::{Quota, Window};
use crate::windows::profile_json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

const SCOPE: &str = "token-monitor-rust/limit-history";
/// The owner of the readings of a sign-in on this computer.
const LOCAL: &str = "local";

#[derive(Deserialize, Serialize)]
struct File {
    /// Sealed for the current user.
    secret: String,
    accounts: Accounts,
}

pub(in crate::windows) struct Archive {
    path: PathBuf,
    /// Held while the file is read and written.
    file: Mutex<()>,
    /// The system couldn't open the secret the last time, so nothing is saved.
    closed: AtomicBool,
    /// The saved accounts there are, or `None` when their file couldn't be read.
    saved: Mutex<Option<Vec<u64>>>,
}

impl Archive {
    /// Drops old readings and those of accounts that are gone, away from the UI thread.
    pub(in crate::windows) fn open(path: PathBuf, saved: Option<Vec<u64>>) -> Arc<Self> {
        let archive = Arc::new(Self {
            path,
            file: Mutex::default(),
            closed: AtomicBool::default(),
            saved: Mutex::new(saved),
        });
        archive.prune_later();
        archive
    }

    pub(in crate::windows) fn closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Forgets the accounts that aren't in `saved` any more.
    pub(in crate::windows) fn follow(self: &Arc<Self>, saved: Option<Vec<u64>>) {
        let mut current = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let gone = match (current.as_ref(), saved.as_ref()) {
            (Some(before), Some(saved)) => before.iter().any(|id| !saved.contains(id)),
            _ => false,
        };
        *current = saved;
        drop(current);
        if gone {
            self.prune_later();
        }
    }

    fn prune_later(self: &Arc<Self>) {
        let archive = Arc::clone(self);
        // What this leaves behind goes at the next start.
        let _ = thread::Builder::new()
            .name("limit-history".into())
            .spawn(move || archive.prune(Utc::now()));
    }

    /// Leaves a file alone that can't be used now. It may work again.
    fn prune(&self, now: DateTime<Utc>) -> io::Result<()> {
        let _file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((secret, mut file)) = self.read()? else {
            return Ok(());
        };
        let before = file.accounts.len();
        let saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(saved) = saved.as_ref() {
            let owners = saved.iter().map(|id| owner(&secret, *id));
            let owners: Option<Vec<_>> = owners.chain([Some(LOCAL.into())]).collect();
            let owners = owners.ok_or(io::ErrorKind::Other)?;
            file.accounts.retain(|key, _| {
                let owner = key.split_once('/').map(|(owner, _)| owner);
                key == SEEN || owner.is_some_and(|owner| owners.iter().any(|known| known == owner))
            });
        }
        drop(saved);
        let removed = file.accounts.len() != before;
        let changed = expire(&mut file.accounts, now).1 || removed;
        if file.accounts.is_empty() {
            return std::fs::remove_file(&self.path);
        }
        if changed { self.write(file) } else { Ok(()) }
    }

    /// The file and its opened secret. A file that is damaged or from another version is
    /// `InvalidData`. So is one that still doesn't open when it has no reading left to
    /// show, as after it was copied from another computer. Until then it may open later.
    fn read(&self) -> io::Result<Option<([u8; 32], File)>> {
        match profile_json::read_limited::<File>(&self.path, FILE_LIMIT) {
            Ok(file) => {
                // A failure comes back from what it is needed for.
                let _ = vault::unlock(false);
                let secret = unseal(SCOPE, &file.secret).map_err(|error| {
                    let changed = std::fs::metadata(&self.path).and_then(|file| file.modified());
                    let old = changed.is_ok_and(|at| Utc::now() - DateTime::from(at) > VISIBLE);
                    if old {
                        io::ErrorKind::InvalidData.into()
                    } else {
                        error
                    }
                });
                let later = |error: &io::Error| error.kind() != io::ErrorKind::InvalidData;
                let closed = secret.as_ref().is_err_and(later);
                self.closed.store(closed, Ordering::Relaxed);
                let secret = secret?;
                Ok(Some((secret, file)))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.closed.store(false, Ordering::Relaxed);
                Ok(None)
            }
            // From before the file had a secret. Its keys could be guessed, so it goes.
            Err(_) if profile_json::read_limited::<Accounts>(&self.path, FILE_LIMIT).is_ok() => {
                std::fs::remove_file(&self.path).map(|()| None)
            }
            Err(error) => Err(error),
        }
    }

    /// The file to add a reading to. One that can't be used is kept beside the new one.
    fn read_or_start(&self) -> io::Result<([u8; 32], File)> {
        let opened = profile_json::recover(&self.path, |_| self.read())?;
        if let Some(opened) = opened.flatten() {
            return Ok(opened);
        }
        vault::unlock(true)?;
        let mut secret = [0; 32];
        vault::random(&mut secret)?;
        let file = File {
            secret: seal(SCOPE, &secret)?,
            accounts: Accounts::new(),
        };
        Ok((secret, file))
    }

    fn write(&self, mut file: File) -> io::Result<()> {
        let mut data = serde_json::to_vec(&file)?;
        while data.len() as u64 > FILE_LIMIT && file.accounts.len() > 1 {
            drop_oldest(&mut file.accounts);
            data = serde_json::to_vec(&file)?;
        }
        profile_json::write_bytes(&self.path, data, u64::MAX)
    }

    /// Adds a background reading to the history of its account and keeps that beside the
    /// reading, with what the account spent. The file has percentages, amounts and reset
    /// times, and no names. A sign-in on this computer can change without notice, so it has a
    /// history only when the provider says whose it is, or when it is an API key.
    pub(in crate::windows) fn keep(&self, job: &Job, quota: &mut Quota) {
        // Without it only the chart and the spend are missing.
        let _ = self.record(job, quota, Utc::now());
    }

    /// Settings wait for this lock, so it isn't held while the file is read or written.
    fn gone(&self, id: u64) -> bool {
        let saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        saved.as_ref().is_some_and(|saved| !saved.contains(&id))
    }

    fn record(&self, job: &Job, quota: &mut Quota, now: DateTime<Utc>) -> io::Result<()> {
        let account = quota.accounts.first().and_then(|own| own.key.as_ref());
        let saved = match &job.wanted.origin {
            Origin::Saved(record) => Some(record.id),
            _ => None,
        };
        let known = account.is_some() || quota.sign_in.is_some();
        if quota.accounts.len() > 1 || (saved.is_none() && !known) {
            return Ok(());
        }
        let _file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        // Its account can be removed while the check still runs.
        if saved.is_some_and(|id| self.gone(id)) || job.cancelled.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (secret, mut file) = self.read_or_start()?;
        let unnamed = account.is_none() && quota.sign_in.is_none();
        let account = match (account, &quota.sign_in) {
            (Some(key), _) => key.key.as_bytes(),
            (None, Some(sign_in)) => sign_in,
            _ => &[],
        };
        let fields = [job.wanted.check.as_bytes(), account];
        let owner = saved.map_or(Some(LOCAL.into()), |id| owner(&secret, id));
        let account = hash(Some(&secret), b"account", &fields);
        let Some((owner, account)) = owner.zip(account) else {
            return Ok(());
        };
        let account = format!("{owner}/{account}");
        // The provider named the account before, so only that request failed this time.
        let mut known = file.accounts.keys().filter(|key| key.starts_with(&owner));
        if unnamed && known.any(|key| *key != account) {
            return Ok(());
        }
        // A provider can name a window after a workspace, so its label isn't in the file.
        let label = |label: &str| {
            let mut key = hash(Some(&secret), b"window", &[label.as_bytes()])?;
            key.truncate(16);
            Some(key)
        };
        let mut labels = BTreeMap::new();
        let windows = quota.windows.iter().filter_map(|window| {
            let used = window.used?;
            let bucket = label(&window.label)?;
            labels.insert(bucket.clone(), window.label.as_str());
            Some(rpc::Window {
                bucket: Some(bucket),
                minutes: 0,
                used,
                reset: window.reset,
            })
        });
        let windows: Vec<_> = windows.collect();
        let counter = |window: &Window| {
            let spend = window.spend.as_ref()?;
            Some((label(&super::spend_key(window)?)?, spend.counter?))
        };
        let mut counters: Vec<_> = quota.windows.iter().filter_map(counter).collect();
        // Every balance has a history too, also when the provider gives its spend.
        for (key, left) in quota.windows.iter().filter_map(super::balance) {
            let Some(bucket) = label(&key) else { continue };
            if counters.iter().all(|(known, _)| *known != bucket) {
                counters.push((bucket, super::Counter::Left(left)));
            }
        }
        let spend_labels: BTreeMap<_, _> = quota
            .windows
            .iter()
            .flat_map(|window| {
                let left = super::balance(window).map(|(key, _)| key);
                super::spend_key(window).into_iter().chain(left)
            })
            .filter_map(|key| Some((label(&key)?, key)))
            .collect();
        let (changed, mut samples) = add(
            &mut file.accounts,
            &account,
            quota.checked,
            &windows,
            &counters,
            now,
        );
        let all = file.accounts.get(&account).map_or(&[][..], Vec::as_slice);
        let spends = quota.windows.iter().map(|window| {
            let (bucket, _) = counter(window)?;
            let mut spend = window.spend.clone()?;
            add_up(all, &bucket, &mut spend, now);
            Some(spend)
        });
        let spends: Vec<_> = spends.collect();
        if changed {
            self.write(file)?;
        }
        for window in samples.iter_mut().flat_map(|sample| &mut sample.windows) {
            let label = window.bucket.as_ref().and_then(|key| labels.get(key));
            window.bucket = label.map(|label| (*label).into());
        }
        drop(labels);
        for sample in &mut samples {
            sample.amounts.retain_mut(|amount| {
                let Some(bucket) = spend_labels.get(&amount.bucket) else {
                    return false;
                };
                amount.bucket.clone_from(bucket);
                true
            });
        }
        quota.history = Arc::from(samples);
        for (window, spend) in quota.windows.iter_mut().zip(spends) {
            window.spend = spend.or(window.spend.take());
        }
        Ok(())
    }
}

fn owner(secret: &[u8], id: u64) -> Option<String> {
    hash(Some(secret), b"saved", &[&id.to_le_bytes()])
}

#[cfg(test)]
mod tests;
