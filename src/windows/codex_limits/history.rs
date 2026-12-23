use super::rpc::Window;
use crate::windows::limit_checks::{Job, Origin};
use crate::windows::limit_readings::{self, Quota};
use crate::windows::{atomic_file, profile_json};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

const FILE_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_ACCOUNTS: usize = 64;
const MAX_SAMPLES: usize = 96;
const RETENTION: TimeDelta = TimeDelta::days(180);
const VISIBLE: TimeDelta = TimeDelta::days(14);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Account {
    key: String,
    pub label: String,
    pub preview_name: Option<String>,
    pub presentation_key: Option<String>,
}

impl Account {
    pub fn binding(&self) -> &str {
        &self.key
    }

    pub fn codex(user: &str, workspace: &str) -> Option<Self> {
        if !valid_id(user, 128) || !valid_id(workspace, 128) {
            return None;
        }
        let key = hash(b"codex", &[user.as_bytes(), workspace.as_bytes()])?;
        let label = format!("Codex account {}", &key[..8]);
        Some(Self {
            key,
            label,
            preview_name: None,
            presentation_key: None,
        })
    }

    pub fn claude(home: &Path, slot: &str) -> Option<Self> {
        if !valid_slot(slot) {
            return None;
        }
        let key = hash(
            b"claude",
            &[home.as_os_str().as_encoded_bytes(), slot.as_bytes()],
        )?;
        Some(Self {
            key,
            label: format!("Claude Code profile {slot}"),
            preview_name: None,
            presentation_key: None,
        })
    }
}

fn valid_id(id: &str, limit: usize) -> bool {
    !id.is_empty()
        && id.len() <= limit
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
}

pub(in crate::windows) fn valid_slot(slot: &str) -> bool {
    valid_id(slot, 32)
}

fn hash(domain: &[u8], fields: &[&[u8]]) -> Option<String> {
    let mut input = b"Token Monitor Rust quota history v1".to_vec();
    input.extend(domain);
    for field in fields {
        input.extend(u32::try_from(field.len()).ok()?.to_le_bytes());
        input.extend(*field);
    }
    let mut output = [0_u8; 32];
    // The SHA-256 pseudo-handle owns no resources. Input and output are live byte buffers.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            ptr::null(),
            0,
            input.as_ptr(),
            u32::try_from(input.len()).ok()?,
            output.as_mut_ptr(),
            output.len() as u32,
        )
    };
    if status < 0 {
        return None;
    }
    let mut hex = String::with_capacity(output.len() * 2);
    for byte in output {
        write!(&mut hex, "{byte:02x}").ok()?;
    }
    Some(hex)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(in crate::windows) struct Sample {
    pub checked: DateTime<Utc>,
    pub(super) windows: Vec<Window>,
}

/// A provider can name a window after a workspace, so its label isn't readable in the file.
fn label_key(label: &str) -> Option<String> {
    hash(b"window", &[label.as_bytes()])
}

/// When each sample read this window, how much was used and when it resets.
pub(in crate::windows) fn readings(
    samples: &[Sample],
    window: &limit_readings::Window,
) -> Vec<(DateTime<Utc>, f64, Option<DateTime<Utc>>)> {
    let key = label_key(&window.label);
    let same = |saved: &&Window| {
        if saved.minutes == 0 {
            return saved.bucket == key;
        }
        let name = saved.bucket.as_deref();
        saved.minutes == window.minutes
            && limit_readings::Window::timed(saved.minutes, 0.0, None)
                .pool(name)
                .label
                == window.label
    };
    let found = samples.iter().filter_map(|sample| {
        let saved = sample.windows.iter().find(same)?;
        Some((sample.checked, saved.used, saved.reset))
    });
    found.collect()
}

/// Adds a background reading to the history of its account and keeps that beside the
/// reading. The file has percentages and reset times under a hash of the account.
pub(in crate::windows) fn keep(path: &Mutex<PathBuf>, job: &Job, quota: &mut Quota) {
    if quota.accounts.len() > 1 {
        return;
    }
    let slot = match &job.wanted.origin {
        Origin::Saved(record) => record.id,
        _ => 0,
    };
    let account = quota.accounts.first().and_then(|own| own.key.as_ref());
    let account = account.map_or("", |key| key.key.as_str());
    let fields: [&[u8]; 2] = [&slot.to_le_bytes(), account.as_bytes()];
    let windows = quota.windows.iter().filter_map(|window| {
        Some(Window {
            bucket: Some(label_key(&window.label)?),
            minutes: 0,
            used: window.used?,
            reset: window.reset,
        })
    });
    let windows: Vec<_> = windows.collect();
    if let Some(key) = hash(job.wanted.check.as_bytes(), &fields)
        && let Ok(path) = path.lock()
        && !job.cancelled.load(Ordering::Relaxed)
        && let Ok(samples) = record(&path, &key, quota.checked, &windows, Utc::now())
    {
        quota.history = Arc::from(samples);
    }
}

fn read_accounts(path: &Path) -> io::Result<BTreeMap<String, Vec<Sample>>> {
    match profile_json::read_limited(path, FILE_LIMIT) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        result => result,
    }
}

fn visible(samples: &[Sample], now: DateTime<Utc>) -> Vec<Sample> {
    samples
        .iter()
        .rev()
        .filter(|sample| sample.checked >= now - VISIBLE && sample.checked <= now)
        .cloned()
        .collect()
}

pub(super) fn load(path: &Path, account: &Account, now: DateTime<Utc>) -> io::Result<Vec<Sample>> {
    Ok(read_accounts(path)?
        .get(&account.key)
        .map_or_else(Vec::new, |rows| visible(rows, now)))
}

pub(super) fn record(
    path: &Path,
    account: &str,
    checked: DateTime<Utc>,
    windows: &[Window],
    now: DateTime<Utc>,
) -> io::Result<Vec<Sample>> {
    let mut accounts = read_accounts(path)?;
    let mut changed = false;
    accounts.retain(|_, samples| {
        let previous_count = samples.len();
        samples.retain(|sample| sample.checked >= now - RETENTION);
        changed |= samples.is_empty() || samples.len() != previous_count;
        !samples.is_empty()
    });
    let mut account_samples = accounts.remove(account).unwrap_or_default();
    let present = account_samples.partition_point(|sample| sample.checked <= now);
    let windows: Vec<_> = windows
        .iter()
        .filter(|window| window.reset.is_none_or(|reset| reset > now))
        .cloned()
        .collect();
    let append = super::fresh(checked, now, super::MAX_AGE)
        && !windows.is_empty()
        && account_samples[..present]
            .last()
            .is_none_or(|sample| sample.checked < checked && sample.windows != windows);
    if append {
        if account_samples.is_empty() && accounts.len() >= MAX_ACCOUNTS {
            return Err(io::ErrorKind::StorageFull.into());
        }
        account_samples.insert(present, Sample { checked, windows });
    }
    let drop_count = account_samples.len().saturating_sub(MAX_SAMPLES);
    account_samples.drain(..drop_count);
    let visible = visible(&account_samples, now);
    if !account_samples.is_empty() {
        accounts.insert(account.into(), account_samples);
    }
    if append || changed || drop_count > 0 {
        let data = serde_json::to_vec_pretty(&accounts)?;
        if data.len() as u64 > FILE_LIMIT {
            return Err(io::ErrorKind::StorageFull.into());
        }
        atomic_file::write(path, &data)?;
    }
    Ok(visible)
}

#[cfg(test)]
pub(in crate::windows) mod tests {
    use super::*;
    use std::fs;

    pub(in crate::windows) fn sample(
        checked: DateTime<Utc>,
        minutes: u32,
        used: f64,
        reset: Option<DateTime<Utc>>,
    ) -> Sample {
        let bucket = None;
        let windows = vec![Window {
            bucket,
            minutes,
            used,
            reset,
        }];
        Sample { checked, windows }
    }

    #[test]
    fn a_background_reading_is_saved_without_names_and_only_for_its_account() {
        use crate::windows::limit_checks::Wanted;
        use crate::windows::limit_readings::{Provider, Window};

        let root = tempfile::tempdir().unwrap();
        let path = Mutex::new(root.path().join("history.json"));
        let now = Utc::now();
        let job = |check| Job {
            wanted: Wanted {
                tool: "kimi",
                check,
                origin: Origin::SignIn,
            },
            max_age: TimeDelta::minutes(5),
            cancelled: Default::default(),
            refused: None,
        };
        let kept = |job: &Job, ago, used| {
            let windows = ["Orchard team", "Other"]
                .map(|label| Window::named(label.into(), None, Some(used), None, None));
            let checked = now - TimeDelta::seconds(ago);
            let kimi = Provider::find("kimi").unwrap();
            let mut quota = Quota::read(kimi, checked, job.max_age, windows.to_vec());
            keep(&path, job, &mut quota);
            let used = readings(&quota.history, &quota.windows[0]);
            used.into_iter()
                .map(|reading| reading.1)
                .collect::<Vec<_>>()
        };
        assert_eq!(kept(&job("kimi"), 20, 10.0), [10.0]);
        assert_eq!(kept(&job("kimi"), 10, 25.0), [25.0, 10.0]);
        assert_eq!(kept(&job("kimi-cn"), 5, 70.0), [70.0]);
        let cancelled = job("kimi");
        cancelled.cancelled.store(true, Ordering::Relaxed);
        assert!(kept(&cancelled, 1, 90.0).is_empty());
        let path = path.lock().unwrap();
        let saved = fs::read_to_string(&*path).unwrap();
        assert!(!saved.contains("Orchard") && !saved.contains("kimi") && !saved.contains("90.0"));
    }

    #[test]
    fn reopening_returns_only_the_selected_accounts_changes() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!(
            "token-monitor-quota-{}-{}.json",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let result = (|| {
            let now = Utc::now();
            let first = Account::codex("user-private-first", "workspace-shared").unwrap();
            let second = Account::codex("user-private-second", "workspace-shared").unwrap();
            let sample = |checked, used: f64| sample(checked, 300, used, None);
            let record = |path: &Path, account: &Account, sample: &Sample, now| {
                record(path, &account.key, sample.checked, &sample.windows, now)
            };
            let old = now - TimeDelta::seconds(6);
            assert_eq!(record(&path, &first, &sample(old, 12.0), now)?.len(), 1);
            assert_eq!(record(&path, &first, &sample(now, 12.0), now)?.len(), 1);
            assert_eq!(
                record(&path, &second, &sample(now, 78.0), now)?[0].windows[0].used,
                78.0
            );
            let later = now + TimeDelta::seconds(1);
            let first_history = record(&path, &first, &sample(later, 18.0), later)?;
            assert_eq!(
                first_history
                    .iter()
                    .map(|row| row.windows[0].used)
                    .collect::<Vec<_>>(),
                [18.0, 12.0]
            );
            assert_eq!(record(&path, &first, &sample(old, 99.0), later)?.len(), 2);
            let data = fs::read_to_string(&path)?;
            assert!(!data.contains("user-private") && !data.contains("workspace-shared"));
            fs::write(&path, b"malformed-history")?;
            assert!(record(&path, &first, &sample(later, 18.0), later).is_err());
            assert_eq!(fs::read(&path)?, b"malformed-history");
            let expired = Sample {
                checked: now - RETENTION - TimeDelta::days(1),
                windows: sample(now, 99.0).windows,
            };
            let full: BTreeMap<_, _> = (0..MAX_ACCOUNTS)
                .map(|index| (format!("old-{index}"), vec![expired.clone()]))
                .collect();
            profile_json::write(&path, &full)?;
            assert_eq!(record(&path, &first, &sample(later, 18.0), later)?.len(), 1);
            let remaining: BTreeMap<String, Vec<Sample>> =
                profile_json::read_limited(&path, FILE_LIMIT)?;
            assert_eq!(remaining.keys().collect::<Vec<_>>(), [&first.key]);
            let future = later + TimeDelta::hours(1);
            assert_eq!(
                record(&path, &first, &sample(future, 75.0), future)?.len(),
                2
            );
            let after_rollback = later + TimeDelta::seconds(1);
            let visible = record(&path, &first, &sample(after_rollback, 30.0), after_rollback)?;
            assert_eq!(
                visible
                    .iter()
                    .map(|row| row.windows[0].used)
                    .collect::<Vec<_>>(),
                [30.0, 18.0]
            );
            let stored: BTreeMap<String, Vec<Sample>> =
                profile_json::read_limited(&path, FILE_LIMIT)?;
            assert_eq!(
                stored.get(&first.key).unwrap().last().unwrap().checked,
                future
            );
            Ok(())
        })();
        let _ = fs::remove_file(path);
        result
    }
}
