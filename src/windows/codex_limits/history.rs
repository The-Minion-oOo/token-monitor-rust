use super::rpc::Window;
use crate::desktop_locale::Language;
use crate::windows::limit_history::same_cycle;
use crate::windows::limit_readings::{self, Counter, Spend};
use crate::windows::profile_json;
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::Path;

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
    /// It goes by a name that was chosen for the status line of Claude Code.
    pub profile: bool,
    pub email: Option<String>,
    pub preview_name: Option<String>,
    pub presentation_key: Option<String>,
}

impl Account {
    pub fn binding(&self) -> &str {
        &self.key
    }

    /// Its name when the account gives none.
    pub fn label(&self, language: Language) -> String {
        language.fill("Codex account {id}", &[("id", &&self.key[..8])])
    }

    pub fn codex(user: &str, workspace: &str) -> Option<Self> {
        if !valid_id(user, 128) || !valid_id(workspace, 128) {
            return None;
        }
        Self::new(b"codex", &[user.as_bytes(), workspace.as_bytes()])
    }

    /// Codex no longer gives the user's ID, so the address stands for it.
    pub fn codex_email(email: &str, workspace: &str) -> Option<Self> {
        if !valid_id(workspace, 128) {
            return None;
        }
        let email = email.to_lowercase();
        Self::new(b"codex-email", &[email.as_bytes(), workspace.as_bytes()])
    }

    fn new(domain: &[u8], fields: &[&[u8]]) -> Option<Self> {
        Some(Self {
            key: hash(None, domain, fields)?,
            profile: false,
            email: None,
            preview_name: None,
            presentation_key: None,
        })
    }

    /// The account of Claude Code by the key its session of claude.ai has too.
    pub fn claude_key(key: &str) -> Option<Self> {
        Self::new(b"claude-key", &[key.as_bytes()])
    }

    pub fn claude(home: &Path, slot: &str) -> Option<Self> {
        if !valid_slot(slot) {
            return None;
        }
        let home = home.as_os_str().as_encoded_bytes();
        let account = Self::new(b"claude", &[home, slot.as_bytes()])?;
        Some(Self {
            profile: true,
            ..account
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

/// HMAC-SHA-256 with a secret of up to 64 bytes.
fn hmac(secret: &[u8], input: &[u8]) -> [u8; 32] {
    let keyed = |mask: u8| {
        let mut block = [mask; 64];
        block
            .iter_mut()
            .zip(secret)
            .for_each(|(byte, key)| *byte ^= key);
        Sha256::new_with_prefix(block)
    };
    let inner = keyed(0x36).chain_update(input).finalize();
    keyed(0x5c).chain_update(inner).finalize().into()
}

/// Without a secret, whoever knows the fields can find them in a file.
fn hash(secret: Option<&[u8]>, domain: &[u8], fields: &[&[u8]]) -> Option<String> {
    let mut input = b"Token Monitor Rust quota history v1".to_vec();
    input.extend(domain);
    for field in fields {
        input.extend(u32::try_from(field.len()).ok()?.to_le_bytes());
        input.extend(*field);
    }
    let output = match secret {
        Some(secret) => hmac(secret, &input),
        None => Sha256::digest(&input).into(),
    };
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
    /// The balances that a provider gave without the spend of the days.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    amounts: Vec<Amount>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Amount {
    bucket: String,
    amount: f64,
    /// Everything spent since the first reading.
    spent: f64,
    since: DateTime<Utc>,
}

/// Fills in what an account spent today, in seven days, this month and since the first reading.
/// What was used between two readings counts for the day of the second one.
fn add_up(samples: &[Sample], bucket: &str, spend: &mut Spend, now: DateTime<Utc>) {
    let day = |time: DateTime<Utc>| time.with_timezone(&Local).date_naive();
    let amounts = samples.iter().filter(|sample| sample.checked <= now);
    let amounts = amounts.filter_map(|sample| {
        let amount = sample.amounts.iter().find(|own| own.bucket == bucket)?;
        Some((day(sample.checked), amount))
    });
    let amounts: Vec<_> = amounts.collect();
    let Some(((_, first), (_, last))) = amounts.first().zip(amounts.last()) else {
        return;
    };
    let today = day(now);
    let from = |start: NaiveDate| {
        let before = amounts.iter().rev().find(|(day, _)| *day < start);
        last.spent - before.map_or(first.spent, |(_, before)| before.spent)
    };
    spend.today.get_or_insert_with(|| from(today));
    spend
        .week
        .get_or_insert_with(|| from(today - TimeDelta::days(6)));
    spend
        .month
        .get_or_insert_with(|| from(today - TimeDelta::days(today.day0().into())));
    if spend.total.is_none() {
        (spend.total, spend.since) = (Some(last.spent), Some(last.since));
    }
}

pub(in crate::windows) fn spend_key(window: &limit_readings::Window) -> Option<String> {
    let spend = window.spend.as_ref()?;
    Some(format!("{} {}", window.label, spend.currency))
}

/// The balance of a window with its name in the history. A counter of the spend that gets
/// smaller is the same number, so it has only one entry.
pub(in crate::windows) fn balance(window: &limit_readings::Window) -> Option<(String, f64)> {
    let spend = window.spend.as_ref();
    if let Some(Counter::Left(left)) = spend.and_then(|spend| spend.counter) {
        return Some((spend_key(window)?, left));
    }
    let (currency, amount) = match (&window.money, window.credit_balance) {
        _ if window.spent || window.used.is_some() => return None,
        (Some((currency, total)), _) => (currency.as_str(), total.parse().ok()?),
        (None, credits) => ("Credits", credits?),
    };
    Some((format!("{} {currency} left", window.label), amount))
}

/// When each sample read this balance, and how much was left.
pub(in crate::windows) fn balances(
    samples: &[Sample],
    window: &limit_readings::Window,
) -> Vec<(DateTime<Utc>, f64)> {
    let Some((key, _)) = balance(window) else {
        return Vec::new();
    };
    let found = samples.iter().filter_map(|sample| {
        let own = sample.amounts.iter().find(|own| own.bucket == key)?;
        Some((sample.checked, own.amount))
    });
    found.collect()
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
/// exact, because its first and last readings and those around a reset stay. While the time
/// of the last ones isn't sure, the others keep the age they had and none goes for its number.
fn thin(samples: &mut Vec<Sample>, clock: DateTime<Utc>, now: DateTime<Utc>) {
    let day = |sample: &Sample| sample.checked.with_timezone(&Local).date_naive();
    let age = |sample: &Sample| {
        let from = if sample.checked <= clock { clock } else { now };
        from - sample.checked
    };
    let place = |sample: &Sample| {
        let minutes = match age(sample) {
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
                && (age(&sample) >= VISIBLE
                    && (sample.amounts.is_empty() || day(&sample) == day(after))
                    || day(before) == day(after)
                        && joined(before, &sample)
                        && joined(&sample, after))
        });
        if !spare {
            kept.push(sample);
        }
    }
    if clock == now {
        kept.drain(..kept.len().saturating_sub(MAX_SAMPLES));
    }
    *samples = kept;
}

type Accounts = BTreeMap<String, Vec<Sample>>;

/// When the app ran after a long time without a reading, beside the accounts.
const SEEN: &str = "seen";
/// Two such times and their confirmations.
const MAX_SEEN: usize = 4;

/// Drops what is older than the history goes back. Returns the time that ages count from and
/// whether anything changed. After a long gap the clock can be far ahead, so its time only
/// counts once the app has seen a second one that is at least a day later and not years.
fn expire(accounts: &mut Accounts, now: DateTime<Utc>) -> (DateTime<Utc>, bool) {
    let mut seen = accounts.remove(SEEN).unwrap_or_default();
    let times = accounts.values().chain([&seen]).flatten();
    let times = times.map(|sample| sample.checked);
    let mut times: Vec<_> = times.filter(|time| *time < now).chain([now]).collect();
    times.sort_unstable();
    let (mut last, mut clock) = (times[0], times[0]);
    let mut since = None;
    let mut changed = false;
    for time in times {
        let before = since;
        let gap = match since {
            Some(since) => time - since > RETENTION,
            None => time - last > VISIBLE,
        };
        if gap {
            since = Some(time);
        }
        if since.is_none_or(|since| time - since >= TimeDelta::days(1)) {
            (clock, since) = (time, None);
        }
        // This gap or its confirmation has to be known at the next start.
        changed = since != before;
        last = time;
    }
    if changed {
        let windows = Vec::new();
        seen.push(Sample {
            checked: now,
            windows,
            amounts: Vec::new(),
        });
        seen.drain(..seen.len().saturating_sub(MAX_SEEN));
    }
    accounts.retain(|_, samples| {
        let before = samples.len();
        samples.retain(|sample| sample.checked >= clock - RETENTION);
        changed |= samples.is_empty() || samples.len() != before;
        !samples.is_empty()
    });
    if !accounts.is_empty() && !seen.is_empty() {
        accounts.insert(SEEN.into(), seen);
    }
    (clock, changed)
}

/// Makes room by dropping the account that was read the longest ago.
fn drop_oldest(accounts: &mut Accounts) {
    let last = |samples: &[Sample]| samples.last().map(|sample| sample.checked);
    let own = accounts.iter().filter(|(key, _)| *key != SEEN);
    let oldest = own.min_by_key(|(_, samples)| last(samples));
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
    counters: &[(String, Counter)],
    now: DateTime<Utc>,
) -> (bool, Vec<Sample>) {
    let (clock, mut changed) = expire(accounts, now);
    let mut samples = accounts.remove(account).unwrap_or_default();
    let present = samples.partition_point(|sample| sample.checked <= now);
    let windows: Vec<_> = windows
        .iter()
        .filter(|window| window.reset.is_none_or(|reset| reset > now))
        .cloned()
        .collect();
    let amounts = counters.iter().map(|(bucket, counter)| {
        let own = |sample: &'_ Sample| {
            let own = sample.amounts.iter().find(|own| own.bucket == *bucket);
            own.cloned()
        };
        let before = samples[..present].iter().rev().find_map(own);
        let (amount, used) = match (*counter, &before) {
            (Counter::Left(left), Some(before)) => (left, before.amount - left),
            (Counter::Spent(spent), Some(before)) => (spent, spent - before.amount),
            (Counter::Left(amount) | Counter::Spent(amount), None) => (amount, 0.0),
        };
        let (spent, since) = before.map_or((0.0, checked), |own| (own.spent, own.since));
        Amount {
            bucket: bucket.clone(),
            amount,
            // A top-up or a refund isn't spend.
            spent: spent + used.max(0.0),
            since,
        }
    });
    let amounts: Vec<_> = amounts.collect();
    if super::fresh(checked, now, super::MAX_AGE)
        && !(windows.is_empty() && amounts.is_empty())
        && samples[..present].last().is_none_or(|sample| {
            sample.checked < checked && (&sample.windows, &sample.amounts) != (&windows, &amounts)
        })
    {
        let sample = Sample {
            checked,
            windows,
            amounts,
        };
        samples.insert(present, sample);
        thin(&mut samples, clock, now);
        changed = true;
    }
    let visible = visible(&samples, now);
    if !samples.is_empty() {
        while accounts.keys().filter(|key| *key != SEEN).count() >= MAX_ACCOUNTS {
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
    let (changed, visible) = add(&mut accounts, account, checked, windows, &[], now);
    if changed {
        write(path, accounts)?;
    }
    Ok(visible)
}

/// Drops the readings that are too old. A file that can't be read stays as it is.
pub(super) fn prune(path: &Path, now: DateTime<Utc>) -> io::Result<()> {
    let mut accounts = read_accounts(path)?;
    if !expire(&mut accounts, now).1 {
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
    profile_json::write_bytes(path, data, u64::MAX)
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
        Sample {
            checked,
            windows,
            amounts: Vec::new(),
        }
    }

    /// A sample with what was left of the balance.
    pub(in crate::windows) fn left(
        checked: DateTime<Utc>,
        window: &limit_readings::Window,
        amount: f64,
    ) -> Sample {
        let (bucket, _) = balance(window).unwrap();
        let amounts = vec![Amount {
            bucket,
            amount,
            spent: 0.0,
            since: checked,
        }];
        Sample {
            checked,
            windows: Vec::new(),
            amounts,
        }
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
            assert!(add(&mut accounts, "one", checked, windows, &[], checked).0);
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
    fn the_spend_of_the_days_is_what_a_balance_lost_without_its_top_ups() {
        let noon = |day: i64| {
            let start: NaiveDate = "2026-06-20".parse().unwrap();
            let noon = (start + TimeDelta::days(day))
                .and_hms_opt(12, 0, 0)
                .unwrap();
            noon.and_local_timezone(Local).unwrap().to_utc()
        };
        let left = [
            (0, 20.0),
            (10, 19.0),
            (11, 16.0),
            // A top-up.
            (15, 25.0),
            (16, 24.5),
            (17, 24.5),
        ];
        for spends in [false, true] {
            let mut accounts = Accounts::new();
            let mut total = 0.0;
            for (day, amount) in left {
                let counter = if spends {
                    // The same account of a provider that says what was spent.
                    total += if day == 0 { 7.0 } else { 0.5 };
                    Counter::Spent(total)
                } else {
                    Counter::Left(amount)
                };
                let counters = [("balance".to_owned(), counter)];
                add(&mut accounts, "one", noon(day), &[], &counters, noon(day));
            }
            let samples = &accounts["one"];
            // The last one brought nothing new.
            assert_eq!(samples.len(), 5 + usize::from(spends));
            let mut spend = Spend::default();
            // Days begin on 20 June, so day 17 is 7 July.
            add_up(samples, "balance", &mut spend, noon(17));
            let expected = if spends {
                [0.5, 2.0, 2.0, 2.5]
            } else {
                [0.0, 3.5, 3.5, 4.5]
            };
            let found = [spend.today, spend.week, spend.month, spend.total];
            assert_eq!(found, expected.map(Some));
            assert_eq!(spend.since, Some(noon(0)));
            // What the provider says itself stays.
            let mut known = Spend {
                month: Some(9.0),
                total: Some(12.0),
                ..Spend::default()
            };
            add_up(samples, "balance", &mut known, noon(17));
            assert_eq!(
                (known.month, known.total, known.since),
                (Some(9.0), Some(12.0), None)
            );
        }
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
            add(&mut accounts, "one", checked, &windows, &[], checked);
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
    fn old_readings_go_without_new_ones_and_when_the_app_runs_rarely() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("history.json");
        let now = Utc::now();
        let day = |days: i64| now + TimeDelta::days(days);
        let start = |time| prune(&path, time).unwrap();
        let saved = || {
            let mut accounts = read_accounts(&path).unwrap();
            accounts.remove(SEEN);
            accounts.into_values().flatten().count()
        };
        let read = |time, used| {
            let windows = sample(time, 300, used, None).windows;
            record(&path, "one", time, &windows, time).unwrap();
        };
        // Nobody uses the tool any more, and the app starts every other day.
        read(now, 5.0);
        (1..=90).for_each(|days| start(day(2 * days)));
        assert_eq!(saved(), 1);
        // One wrong clock changes nothing, as before.
        start(day(9_000));
        start(day(9_000) + TimeDelta::hours(1));
        assert_eq!(saved(), 1);
        start(day(182));
        assert!(!path.exists());

        // The app opens every three weeks, with a new reading each time.
        (0..20).for_each(|times| read(day(21 * times), times as f64));
        assert!((9..=10).contains(&saved()), "{}", saved());
        // Two starts a day apart are enough after a long time.
        start(day(2_000));
        assert!(saved() >= 9);
        start(day(2_001));
        assert!(!path.exists());
    }

    #[test]
    fn a_clock_that_is_not_sure_pushes_no_reading_out() {
        let now = Utc::now();
        // Each one follows a reset, so none is spare.
        let old = (1..=MAX_SAMPLES as i64).rev().map(|index| {
            let checked = now - TimeDelta::minutes(5 * index);
            sample(checked, 300, index as f64 / 10.0, None)
        });
        let old: Vec<_> = old.collect();
        let mut accounts = Accounts::from([("one".to_owned(), old.clone())]);
        let years = now + TimeDelta::days(900);
        for minutes in 0..200 {
            let checked = years + TimeDelta::minutes(5 * minutes);
            let windows = sample(checked, 300, minutes as f64 / 10.0, None).windows;
            assert!(add(&mut accounts, "one", checked, &windows, &[], checked).0);
        }
        let samples = &accounts["one"];
        assert_eq!(samples[..MAX_SAMPLES], old);
        // The new ones are thinned by their own age.
        let new = samples.iter().filter(|sample| sample.checked >= years);
        assert!((72..100).contains(&new.count()));
    }

    #[test]
    fn a_new_account_takes_the_place_of_the_oldest() {
        let now = Utc::now();
        let mut accounts = Accounts::new();
        for index in 0..=MAX_ACCOUNTS as i64 {
            let checked = now + TimeDelta::seconds(index);
            let windows = sample(checked, 300, 5.0, None).windows;
            let key = format!("account-{index:02}");
            assert!(add(&mut accounts, &key, checked, &windows, &[], checked).0);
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
                amounts: Vec::new(),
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
            let keys: Vec<_> = remaining.keys().map(String::as_str).collect();
            assert_eq!(keys, [first.key.as_str(), "recent", SEEN]);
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
