use super::rpc::Window;
use crate::windows::limit_history::same_cycle;
use crate::windows::limit_readings;
use crate::windows::{atomic_file, profile_json};
use chrono::{DateTime, Local, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::ptr;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptHash,
};

pub(in crate::windows) mod archive;

const FILE_LIMIT: u64 = 8 * 1024 * 1024;
const MAX_ACCOUNTS: usize = 64;
const MAX_SAMPLES: usize = 512;
const RETENTION: TimeDelta = TimeDelta::days(180);
const VISIBLE: TimeDelta = TimeDelta::days(14);
/// How long every reading counts. Later one is enough for a longer time.
const RECENT: TimeDelta = TimeDelta::hours(6);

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
        let key = hash(None, b"codex", &[user.as_bytes(), workspace.as_bytes()])?;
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
            None,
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

/// Without a secret, whoever knows the fields can find them in a file.
fn hash(secret: Option<&[u8]>, domain: &[u8], fields: &[&[u8]]) -> Option<String> {
    let mut input = b"Token Monitor Rust quota history v1".to_vec();
    input.extend(domain);
    for field in fields {
        input.extend(u32::try_from(field.len()).ok()?.to_le_bytes());
        input.extend(*field);
    }
    let mut output = [0_u8; 32];
    let algorithm = match secret {
        Some(_) => BCRYPT_HMAC_SHA256_ALG_HANDLE,
        None => BCRYPT_SHA256_ALG_HANDLE,
    };
    // The pseudo-handles own no resources. Secret, input and output are live byte buffers.
    let status = unsafe {
        BCryptHash(
            algorithm,
            secret.map_or(ptr::null(), <[u8]>::as_ptr),
            u32::try_from(secret.map_or(0, <[u8]>::len)).ok()?,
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

/// When each sample read this window, how much was used and when it resets.
pub(in crate::windows) fn readings(
    samples: &[Sample],
    window: &limit_readings::Window,
) -> Vec<(DateTime<Utc>, f64, Option<DateTime<Utc>>)> {
    let same = |saved: &&Window| {
        if saved.minutes == 0 {
            return saved.bucket.as_ref() == Some(&window.label);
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

fn read_accounts(path: &Path) -> io::Result<Accounts> {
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

/// Leaves out what a chart of the last days doesn't need: a reading between two others of the
/// same day and cycle, once a later one stands for the same few hours. What a day used stays
/// exact, because its first and last readings and those around a reset stay.
fn thin(samples: &mut Vec<Sample>, now: DateTime<Utc>) {
    let day = |sample: &Sample| sample.checked.with_timezone(&Local).date_naive();
    let place = |sample: &Sample| {
        let minutes = match now - sample.checked {
            age if age < RECENT => 5,
            age if age < VISIBLE => 120,
            _ => 24 * 60,
        };
        (minutes, sample.checked.timestamp() / (60 * minutes))
    };
    let joined = |a: &Sample, b: &Sample| {
        let point = |sample: &Sample, window: &Window| (sample.checked, window.used, window.reset);
        let mut pairs = a.windows.iter().zip(&b.windows);
        a.windows.len() == b.windows.len()
            && pairs.all(|(first, second)| {
                (&first.bucket, first.minutes) == (&second.bucket, second.minutes)
                    && same_cycle(&point(a, first), &point(b, second))
            })
    };
    let mut kept: Vec<Sample> = Vec::with_capacity(samples.len());
    let mut rest = std::mem::take(samples).into_iter().peekable();
    while let Some(sample) = rest.next() {
        let spare = kept.last().zip(rest.peek()).is_some_and(|(before, after)| {
            place(&sample) == place(after)
                && (now - sample.checked >= VISIBLE
                    || day(before) == day(after)
                        && joined(before, &sample)
                        && joined(&sample, after))
        });
        if !spare {
            kept.push(sample);
        }
    }
    kept.drain(..kept.len().saturating_sub(MAX_SAMPLES));
    *samples = kept;
}

type Accounts = BTreeMap<String, Vec<Sample>>;

/// The time that ages count from. After a long gap the clock can be far ahead, so what comes
/// then only counts once it goes on for a day.
fn clock(accounts: &Accounts, now: DateTime<Utc>) -> DateTime<Utc> {
    let times = accounts.values().flatten().map(|sample| sample.checked);
    let mut times: Vec<_> = times.filter(|time| *time < now).chain([now]).collect();
    times.sort_unstable();
    let (mut last, mut known) = (times[0], times[0]);
    let mut since = None;
    for time in times {
        if time - last > VISIBLE {
            since = Some(time);
        }
        if since.is_none_or(|since| time - since >= TimeDelta::days(1)) {
            known = time;
        }
        last = time;
    }
    known
}

/// Drops what is older than the history goes back. Returns whether anything was.
fn expire(accounts: &mut Accounts, now: DateTime<Utc>) -> bool {
    let mut changed = false;
    accounts.retain(|_, samples| {
        let before = samples.len();
        samples.retain(|sample| sample.checked >= now - RETENTION);
        changed |= samples.is_empty() || samples.len() != before;
        !samples.is_empty()
    });
    changed
}

/// Makes room by dropping the account that was read the longest ago.
fn drop_oldest(accounts: &mut Accounts) {
    let last = |samples: &[Sample]| samples.last().map(|sample| sample.checked);
    let oldest = accounts.iter().min_by_key(|(_, samples)| last(samples));
    if let Some(key) = oldest.map(|(key, _)| key.clone()) {
        accounts.remove(&key);
    }
}

/// Adds a reading to its account. Returns whether anything changed and what to show.
fn add(
    accounts: &mut Accounts,
    account: &str,
    checked: DateTime<Utc>,
    windows: &[Window],
    now: DateTime<Utc>,
) -> (bool, Vec<Sample>) {
    let clock = clock(accounts, now);
    let mut changed = expire(accounts, clock);
    let mut samples = accounts.remove(account).unwrap_or_default();
    let present = samples.partition_point(|sample| sample.checked <= now);
    let windows: Vec<_> = windows
        .iter()
        .filter(|window| window.reset.is_none_or(|reset| reset > now))
        .cloned()
        .collect();
    if super::fresh(checked, now, super::MAX_AGE)
        && !windows.is_empty()
        && samples[..present]
            .last()
            .is_none_or(|sample| sample.checked < checked && sample.windows != windows)
    {
        samples.insert(present, Sample { checked, windows });
        thin(&mut samples, clock);
        changed = true;
    }
    let visible = visible(&samples, now);
    if !samples.is_empty() {
        while accounts.len() >= MAX_ACCOUNTS {
            drop_oldest(accounts);
        }
        accounts.insert(account.into(), samples);
    }
    (changed, visible)
}

pub(super) fn record(
    path: &Path,
    account: &str,
    checked: DateTime<Utc>,
    windows: &[Window],
    now: DateTime<Utc>,
) -> io::Result<Vec<Sample>> {
    let mut accounts = read_accounts(path)?;
    let (changed, visible) = add(&mut accounts, account, checked, windows, now);
    if changed {
        write(path, accounts)?;
    }
    Ok(visible)
}

/// Drops the readings that are too old. A file that can't be read stays as it is.
pub(super) fn prune(path: &Path, now: DateTime<Utc>) -> io::Result<()> {
    let mut accounts = read_accounts(path)?;
    let clock = clock(&accounts, now);
    if !expire(&mut accounts, clock) {
        return Ok(());
    }
    if accounts.is_empty() {
        return std::fs::remove_file(path);
    }
    write(path, accounts)
}

fn write(path: &Path, mut accounts: Accounts) -> io::Result<()> {
    let mut data = serde_json::to_vec(&accounts)?;
    while data.len() as u64 > FILE_LIMIT && accounts.len() > 1 {
        drop_oldest(&mut accounts);
        data = serde_json::to_vec(&accounts)?;
    }
    atomic_file::write(path, &data)
}

#[cfg(test)]
pub(in crate::windows) mod tests {
    use super::*;
    use std::fs;
    use std::sync::Arc;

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
    fn two_weeks_of_readings_stay_small_and_keep_what_each_day_used() {
        use crate::windows::limit_history::Chart;
        use crate::windows::limit_readings::{Provider, Window, tests::quota};

        // Every day has readings to compare at noon, and this one is still ahead.
        let tomorrow = Local::now().date_naive() + TimeDelta::days(1);
        let noon = tomorrow.and_hms_opt(12, 0, 0).unwrap();
        let now = noon.and_local_timezone(Local).unwrap().to_utc();
        // A five-hour window that is read every five minutes and always in use.
        let every = 5;
        let readings: Vec<_> = (0..20 * 24 * 60 / every)
            .rev()
            .map(|index| {
                let checked = now - TimeDelta::minutes(every * index);
                let into = checked.timestamp().rem_euclid(5 * 3600);
                let reset = checked + TimeDelta::seconds(5 * 3600 - into);
                sample(checked, 300, into as f64 / 180.0, Some(reset))
            })
            .collect();
        let mut accounts = Accounts::new();
        for reading in &readings {
            let (checked, windows) = (reading.checked, &reading.windows);
            assert!(add(&mut accounts, "one", checked, windows, checked).0);
        }
        let samples = &accounts["one"];
        assert!(samples.len() < MAX_SAMPLES, "{}", samples.len());
        let last = &readings.last().unwrap().windows[0];
        let days = |samples: &[Sample]| {
            let window = Window::timed(300, last.used, last.reset);
            let mut quota = quota(Provider::CODEX, vec![window]);
            quota.checked = now;
            quota.history = Arc::from(visible(samples, now));
            let chart = Chart::new(&quota, &quota.windows[0], now).unwrap();
            chart.days.map(|day| day.map(f64::round))
        };
        assert!(days(samples).iter().all(Option::is_some));
        assert_eq!(days(samples), days(&readings));
        // The last hours stay as they were read.
        let recent = |samples: &[Sample]| {
            let mut recent = samples.to_vec();
            recent.retain(|sample| sample.checked > now - RECENT);
            recent
        };
        assert_eq!(recent(samples), recent(&readings));
    }

    #[test]
    fn a_clock_far_ahead_drops_nothing_until_a_day_later() {
        let now = Utc::now();
        let checked = |minutes| now - TimeDelta::minutes(minutes);
        // A reading a day for the last 170 days, and more in the last hours.
        let old = (0..170).map(|index| checked(1440 * index + 300)).rev();
        let times: Vec<_> = old.chain([90, 80, 70, 60].map(checked)).collect();
        let samples = times.iter().enumerate();
        let samples = samples.map(|(index, time)| sample(*time, 300, index as f64 / 5.0, None));
        let samples: Vec<_> = samples.collect();
        let mut accounts = Accounts::from([("one".to_owned(), samples.clone())]);
        let mut read = |checked, used| {
            let windows = sample(checked, 300, used, None).windows;
            add(&mut accounts, "one", checked, &windows, checked);
            accounts["one"].clone()
        };
        let years = now + TimeDelta::days(900);
        for (minutes, count) in [(0, 1), (5, 2), (600, 3)] {
            let kept = read(years + TimeDelta::minutes(minutes), minutes as f64 / 10.0);
            assert_eq!(kept[..samples.len()], samples);
            assert_eq!(kept.len(), samples.len() + count);
        }
        // The clock is right again, and everything is still there.
        let kept = read(now, 99.0);
        assert_eq!(kept[..samples.len()], samples);
        // The app was off for that long after all.
        let kept = read(years + TimeDelta::days(1), 98.0);
        assert!(kept.iter().all(|sample| sample.checked >= years));
    }

    #[test]
    fn a_new_account_takes_the_place_of_the_oldest() {
        let now = Utc::now();
        let mut accounts = Accounts::new();
        for index in 0..=MAX_ACCOUNTS as i64 {
            let checked = now + TimeDelta::seconds(index);
            let windows = sample(checked, 300, 5.0, None).windows;
            let key = format!("account-{index:02}");
            assert!(add(&mut accounts, &key, checked, &windows, checked).0);
        }
        assert_eq!(accounts.len(), MAX_ACCOUNTS);
        assert!(!accounts.contains_key("account-00") && accounts.contains_key("account-01"));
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
            let yesterday = sample(now - TimeDelta::days(1), 5.0);
            let full: BTreeMap<_, _> = (1..MAX_ACCOUNTS)
                .map(|index| (format!("old-{index}"), vec![expired.clone()]))
                .chain([("recent".into(), vec![yesterday])])
                .collect();
            profile_json::write(&path, &full)?;
            assert_eq!(record(&path, &first, &sample(later, 18.0), later)?.len(), 1);
            let remaining: BTreeMap<String, Vec<Sample>> =
                profile_json::read_limited(&path, FILE_LIMIT)?;
            assert_eq!(remaining.len(), 2);
            assert!(remaining.contains_key(&first.key) && remaining.contains_key("recent"));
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
