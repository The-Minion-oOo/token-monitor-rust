//! Which session windows get an alert. The app sends it as a notification of the system.

use super::Preferences;
use crate::desktop_locale::Language;
use crate::profile_json;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

const LEDGER_LIMIT: u64 = 64 * 1024;
const WINDOW_LIMIT: usize = 128;
const KEY_LIMIT: usize = 200;
const READING_AGE: TimeDelta = TimeDelta::minutes(15);
/// Providers that say how long a window still runs give the same reset a little differently each
/// time.
const SAME_RESET: TimeDelta = TimeDelta::minutes(5);

/// The session window of one account.
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    /// Tells it from the other windows of its provider.
    pub(crate) window: String,
    /// `None` when nobody says whose it is.
    pub(crate) account: Option<String>,
    /// The provider, with the account when there are several.
    pub(crate) name: String,
    /// The window with what is left and its reset, in the language of the app.
    pub(crate) text: String,
    /// The same for the other windows of the account, one on each line.
    pub(crate) others: String,
    pub(crate) checked: DateTime<Utc>,
    pub(crate) reset: Option<DateTime<Utc>>,
    pub(crate) remaining: f64,
    /// It is of the Codex profile that is read here, and Codex said whose it is.
    pub(crate) codex: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct LegacyCodex<'a> {
    pub(crate) binding: &'a str,
    pub(crate) checked: DateTime<Utc>,
    pub(crate) reset: DateTime<Utc>,
    pub(crate) started: DateTime<Utc>,
}

impl Reading {
    fn key(&self) -> String {
        format!("{}/{}", self.window, self.account.as_deref().unwrap_or("-"))
    }

    fn usable(&self, now: DateTime<Utc>) -> bool {
        self.key().len() <= KEY_LIMIT
            && self.checked <= now
            && now - self.checked < READING_AGE
            && self.reset.is_none_or(|reset| reset > now)
            && (0.0..=100.0).contains(&self.remaining)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Low,
    Restored,
    Full,
}

#[derive(Clone, Debug)]
pub(crate) struct Alert {
    pub(crate) kind: Kind,
    name: String,
    pub(crate) text: String,
    pub(super) codex: bool,
}

impl Alert {
    pub(crate) fn title(&self, language: Language) -> String {
        let title = match self.kind {
            Kind::Low => "{provider}: quota low",
            Kind::Restored => "{provider}: quota recovered",
            Kind::Full => "{provider}: quota full",
        };
        language.fill(title, &[("provider", &self.name)])
    }
}

/// A window that got below the threshold. It is remembered until the window ends or is full.
#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct Low {
    at: DateTime<Utc>,
    reset: Option<DateTime<Utc>>,
    /// It has not been back above the threshold.
    still: bool,
}

impl Low {
    /// Whether the reading is of the window that was low.
    fn goes_on(&self, reading: &Reading) -> bool {
        match (self.reset, reading.reset) {
            (Some(was), _) if was <= reading.checked => false,
            (Some(was), Some(is)) => (is - was).abs() < SAME_RESET,
            _ => reading.remaining < 100.0 && self.still,
        }
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
struct LegacyLow {
    checked: DateTime<Utc>,
    low: bool,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
struct Ledger {
    version: u8,
    revision: u64,
    low: BTreeMap<String, Low>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    legacy: BTreeMap<String, LegacyLow>,
}

impl Ledger {
    fn empty(revision: u64) -> Self {
        Self {
            version: 2,
            revision,
            low: BTreeMap::new(),
            legacy: BTreeMap::new(),
        }
    }

    fn load(path: &Path, revision: u64) -> io::Result<Self> {
        #[derive(Deserialize)]
        struct Version {
            version: u8,
        }
        let version = match profile_json::read_limited::<Version>(path, LEDGER_LIMIT) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::empty(revision));
            }
            version => version?.version,
        };
        if version == 1 {
            #[derive(Deserialize)]
            struct VersionOne {
                revision: u64,
                accounts: BTreeMap<String, LegacyLow>,
            }
            let old: VersionOne = profile_json::read_limited(path, LEDGER_LIMIT)?;
            let mut ledger = Self::empty(revision);
            if old.revision == revision && old.accounts.len() <= WINDOW_LIMIT {
                ledger.legacy = old
                    .accounts
                    .into_iter()
                    .filter(|(key, entry)| valid_legacy_binding(key) && entry.low)
                    .collect();
            }
            return Ok(ledger);
        }
        let disk: Self = profile_json::read_limited(path, LEDGER_LIMIT)?;
        if disk.version != 2
            || disk.low.len() > WINDOW_LIMIT
            || disk.low.keys().any(|key| key.len() > KEY_LIMIT)
            || disk.legacy.len() > WINDOW_LIMIT
            || disk.legacy.keys().any(|key| !valid_legacy_binding(key))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(if disk.revision == revision {
            disk
        } else {
            Self::empty(revision)
        })
    }

    fn was_low_in_v1(&mut self, reading: &Reading, legacy: Option<LegacyCodex<'_>>) -> bool {
        if !reading.codex {
            return false;
        }
        let Some(legacy) = legacy.filter(|legacy| {
            reading.checked == legacy.checked && reading.reset == Some(legacy.reset)
        }) else {
            return false;
        };
        self.legacy
            .remove(legacy.binding)
            .is_some_and(|old| old.low && (legacy.started..=reading.checked).contains(&old.checked))
    }

    /// Whether this window was low already under a reading that did or didn't name the account.
    fn knows_unnamed(&self, reading: &Reading) -> bool {
        self.low.iter().any(|(key, low)| {
            let account = key.strip_prefix(&reading.window);
            let account = account.and_then(|rest| rest.strip_prefix('/'));
            account.is_some_and(|account| account == "-" || reading.account.is_none())
                && low.reset.is_some()
                && low.goes_on(reading)
        })
    }
}

fn valid_legacy_binding(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) struct Monitor {
    path: PathBuf,
    revision: Option<u64>,
    /// The last reading of each window in this run.
    baseline: BTreeMap<String, (DateTime<Utc>, f64)>,
    last: Option<Kind>,
    accepted: u64,
    sent: u64,
    failed: bool,
}

impl Monitor {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            revision: None,
            baseline: BTreeMap::new(),
            last: None,
            accepted: 0,
            sent: 0,
            failed: false,
        }
    }

    pub(super) fn stop(&mut self) {
        self.revision = None;
        self.baseline.clear();
        self.last = None;
        self.failed = false;
    }

    /// Deletes the saved alert history.
    pub(super) fn forget(&mut self) -> io::Result<()> {
        self.stop();
        match std::fs::remove_file(&self.path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    pub(super) fn pause(&mut self) {
        self.failed = true;
    }

    fn is_new(&self, reading: &Reading) -> bool {
        let before = self.baseline.get(&reading.key());
        before.is_none_or(|(checked, _)| reading.checked > *checked)
    }

    /// Whether there is anything to look at. The readings come again with every view.
    pub(super) fn wants(&self, readings: &[Reading], now: DateTime<Utc>) -> bool {
        let mut readings = readings.iter();
        readings.any(|reading| reading.usable(now) && self.is_new(reading))
    }

    /// What there is to say about the readings. It is saved first, so an alert that can't be
    /// shown isn't tried again.
    pub(super) fn accept(
        &mut self,
        revision: u64,
        preferences: Preferences,
        mut readings: Vec<Reading>,
        now: DateTime<Utc>,
        legacy_codex: Option<LegacyCodex<'_>>,
    ) -> Vec<Alert> {
        if self.revision != Some(revision) {
            self.stop();
            self.revision = Some(revision);
        }
        readings.retain(|reading| reading.usable(now));
        // The lowest of two windows with one name counts.
        readings.sort_by(|a, b| a.remaining.total_cmp(&b.remaining));
        let alerts = self.evaluate(revision, preferences, readings, now, legacy_codex);
        self.failed = alerts.is_err();
        alerts.unwrap_or_default()
    }

    fn evaluate(
        &mut self,
        revision: u64,
        preferences: Preferences,
        readings: Vec<Reading>,
        now: DateTime<Utc>,
        legacy_codex: Option<LegacyCodex<'_>>,
    ) -> io::Result<Vec<Alert>> {
        let saved = Ledger::load(&self.path, revision)?;
        let mut ledger = saved.clone();
        ledger
            .low
            .retain(|_, low| now - low.at < TimeDelta::days(35));
        ledger
            .legacy
            .retain(|_, old| old.checked <= now && now - old.checked < TimeDelta::days(1));
        let mut baseline = self.baseline.clone();
        baseline.retain(|_, (checked, _)| now - *checked < TimeDelta::days(1));
        let threshold = f64::from(preferences.threshold);
        let mut alerts = Vec::new();
        let mut accepted = 0;
        for reading in readings {
            if !self.is_new(&reading) {
                continue;
            }
            let key = reading.key();
            if baseline
                .get(&key)
                .is_some_and(|(at, _)| *at == reading.checked)
            {
                continue;
            }
            accepted += 1;
            // Another account can have taken the place of one that nobody names.
            let before = baseline.get(&key).filter(|_| reading.account.is_some());
            let before = before.map(|(_, remaining)| *remaining);
            baseline.insert(key.clone(), (reading.checked, reading.remaining));
            let legacy_low = ledger.was_low_in_v1(&reading, legacy_codex);
            let known = ledger.low.get(&key).copied();
            let goes_on = known.filter(|low| low.goes_on(&reading));
            let kind = if reading.remaining < threshold {
                let told = legacy_low || goes_on.is_some() || ledger.knows_unnamed(&reading);
                if goes_on.is_none() {
                    let low = Low {
                        at: reading.checked,
                        reset: reading.reset,
                        still: true,
                    };
                    ledger.low.insert(key, low);
                }
                (!told && preferences.low_quota).then_some(Kind::Low)
            } else {
                let full = reading.remaining == 100.0;
                match goes_on.filter(|_| !full && reading.reset.is_some()) {
                    Some(low) => {
                        _ = ledger.low.insert(
                            key,
                            Low {
                                still: false,
                                ..low
                            },
                        )
                    }
                    None => _ = ledger.low.remove(&key),
                }
                let again = goes_on.is_some_and(|low| !low.still);
                match before.filter(|_| preferences.recovery) {
                    Some(before) if full && before < 100.0 => Some(Kind::Full),
                    Some(before) if before < threshold && !again => Some(Kind::Restored),
                    _ => None,
                }
            };
            alerts.extend(kind.map(|kind| Alert {
                kind,
                name: reading.name,
                text: if kind == Kind::Low && !reading.others.is_empty() {
                    format!("{}\n{}", reading.text, reading.others)
                } else {
                    reading.text
                },
                codex: reading.codex,
            }));
        }
        while ledger.low.len() > WINDOW_LIMIT {
            let oldest = ledger.low.iter().min_by_key(|(_, low)| low.at);
            let Some(oldest) = oldest.map(|(key, _)| key.clone()) else {
                break;
            };
            ledger.low.remove(&oldest);
        }
        if ledger != saved {
            profile_json::write(&self.path, &ledger)?;
        }
        self.baseline = baseline;
        self.accepted += accepted;
        self.sent += alerts.len() as u64;
        self.last = alerts.last().map(|alert| alert.kind).or(self.last);
        Ok(alerts)
    }

    pub(super) fn status(&self) -> &'static str {
        if self.failed {
            "Could not save the alert state. Alerts are paused until the state is available."
        } else if self.baseline.is_empty() {
            "Waiting for a reading with a session window."
        } else {
            "Checking the session windows in AI Tool Limits."
        }
    }

    pub(super) fn evidence(&self) -> serde_json::Value {
        serde_json::json!({"accepted":self.accepted,"last":self.last,"sent":self.sent,"failed":self.failed})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFERENCES: Preferences = Preferences {
        low_quota: true,
        threshold: 10,
        recovery: true,
    };

    fn reading(checked: DateTime<Utc>, remaining: f64) -> Reading {
        Reading {
            window: "codex session".into(),
            account: Some("first".into()),
            name: "Codex".into(),
            text: format!("Session: {remaining}% left"),
            others: String::new(),
            checked,
            reset: Some(checked + TimeDelta::hours(1)),
            remaining,
            codex: true,
        }
    }

    fn kinds(monitor: &mut Monitor, readings: Vec<Reading>) -> Vec<Kind> {
        let now = readings.iter().map(|reading| reading.checked).max();
        let alerts = monitor.accept(3, PREFERENCES, readings, now.unwrap(), None);
        alerts.iter().map(|alert| alert.kind).collect()
    }

    fn monitor(directory: &tempfile::TempDir) -> Monitor {
        Monitor::new(directory.path().join("ledger.json"))
    }

    #[test]
    fn review_a_the_matching_v1_codex_window_does_not_alert_twice() {
        use serde_json::json;

        let now = Utc::now();
        let old = now - TimeDelta::minutes(8);
        let new = reading(now, 4.0);
        let binding = "a".repeat(64);
        let legacy = LegacyCodex {
            binding: &binding,
            checked: now,
            reset: new.reset.unwrap(),
            started: now - TimeDelta::hours(4),
        };
        let directory = tempfile::tempdir().unwrap();
        let mut monitor = monitor(&directory);
        let old_ledger = json!({"version":1,"revision":3,"accounts":{
            (legacy.binding): {"checked":old,"low":true},
        }});
        profile_json::write(&monitor.path, &old_ledger).unwrap();
        let unrelated = Reading {
            window: "claude session".into(),
            codex: false,
            ..new.clone()
        };
        let alerts = monitor.accept(
            3,
            PREFERENCES,
            vec![unrelated, new.clone()],
            now,
            Some(legacy),
        );
        assert_eq!(alerts.len(), 1);
        assert!(!alerts[0].codex);
        let saved: serde_json::Value = profile_json::read(&monitor.path).unwrap();
        assert_eq!(saved["version"], 2);
        assert!(saved["low"][new.key()].is_object());
        assert!(
            !std::fs::read_to_string(&monitor.path)
                .unwrap()
                .contains(&binding)
        );
    }

    #[test]
    fn review_a_an_old_or_other_account_does_not_suppress_a_new_codex_alert() {
        use serde_json::json;

        let now = Utc::now();
        let reading = reading(now, 4.0);
        let binding = "a".repeat(64);
        let different = "b".repeat(64);
        let directory = tempfile::tempdir().unwrap();
        for (account, checked) in [
            (different.as_str(), now - TimeDelta::minutes(10)),
            (binding.as_str(), now - TimeDelta::hours(5)),
        ] {
            let mut monitor = monitor(&directory);
            let old_ledger = json!({"version":1,"revision":3,"accounts":{
                (account): {"checked":checked,"low":true},
            }});
            profile_json::write(&monitor.path, &old_ledger).unwrap();
            let legacy = LegacyCodex {
                binding: &binding,
                checked: now,
                reset: reading.reset.unwrap(),
                started: now - TimeDelta::hours(4),
            };
            let alerts = monitor.accept(3, PREFERENCES, vec![reading.clone()], now, Some(legacy));
            assert_eq!(alerts.len(), 1);
            assert_eq!(alerts[0].kind, Kind::Low);
        }
    }

    #[test]
    fn crossing_and_full_restore_match_the_stock_plugin() {
        let directory = tempfile::tempdir().unwrap();
        let mut monitor = monitor(&directory);
        let start = Utc::now();
        let steps = [
            (9.0, Some(Kind::Low)),
            (9.0, None),
            (10.0, Some(Kind::Restored)),
            // The same window says each thing once.
            (9.0, None),
            (12.0, None),
            (100.0, Some(Kind::Full)),
            (100.0, None),
            (9.0, Some(Kind::Low)),
        ];
        for (offset, (remaining, expected)) in steps.into_iter().enumerate() {
            let at = start + TimeDelta::seconds(offset as i64);
            let kinds = kinds(&mut monitor, vec![reading(at, remaining)]);
            assert_eq!(kinds, Vec::from_iter(expected), "{offset}");
        }
        assert_eq!((monitor.accepted, monitor.sent), (8, 4));
    }

    #[test]
    fn the_next_window_gets_its_own_alert_and_so_does_every_account() {
        let directory = tempfile::tempdir().unwrap();
        let mut monitor = monitor(&directory);
        let start = Utc::now();
        let low = reading(start, 9.0);
        let other = Reading {
            account: Some("second".into()),
            remaining: 4.0,
            ..low.clone()
        };
        // Two windows with one name are one, and the lowest counts.
        let twice = Reading {
            remaining: 60.0,
            ..low.clone()
        };
        let both = kinds(&mut monitor, vec![twice, low.clone(), other]);
        assert_eq!(both, [Kind::Low; 2]);
        // It went by unseen that the window started again.
        let next = reading(start + TimeDelta::minutes(61), 9.0);
        assert_eq!(kinds(&mut monitor, vec![next]), [Kind::Low]);
        // Without a reset, only a recovery makes room for another one.
        for (minutes, remaining, expected) in [
            (0, 9.0, vec![Kind::Low]),
            (400, 8.0, vec![]),
            (401, 30.0, vec![Kind::Restored]),
            (402, 8.0, vec![Kind::Low]),
        ] {
            let endless = Reading {
                window: "kiro session".into(),
                reset: None,
                ..reading(start + TimeDelta::minutes(minutes), remaining)
            };
            assert_eq!(kinds(&mut monitor, vec![endless]), expected, "{minutes}");
        }
    }

    #[test]
    fn a_reading_without_an_account_only_warns_and_not_twice() {
        let directory = tempfile::tempdir().unwrap();
        let mut monitor = monitor(&directory);
        let start = Utc::now();
        let at = |seconds, remaining, account: Option<&str>| Reading {
            account: account.map(Into::into),
            reset: Some(start + TimeDelta::hours(1)),
            ..reading(start + TimeDelta::seconds(seconds), remaining)
        };
        let mut one = |reading| kinds(&mut monitor, vec![reading]);
        assert_eq!(one(at(0, 9.0, None)), [Kind::Low]);
        assert!(one(at(1, 9.0, Some("first"))).is_empty());
        assert!(one(at(2, 8.0, None)).is_empty());
        assert!(one(at(3, 100.0, None)).is_empty());
    }

    #[test]
    fn restart_retains_the_low_latch_but_requires_a_new_recovery_baseline() {
        let directory = tempfile::tempdir().unwrap();
        let now = Utc::now();
        assert_eq!(
            kinds(&mut monitor(&directory), vec![reading(now, 9.0)]),
            [Kind::Low]
        );
        let mut second = monitor(&directory);
        let after = |seconds| now + TimeDelta::seconds(seconds);
        assert!(kinds(&mut second, vec![reading(after(1), 9.0)]).is_empty());
        assert!(!second.wants(&[reading(after(1), 9.0)], after(1)));
        assert_eq!(
            kinds(&mut second, vec![reading(after(2), 100.0)]),
            [Kind::Full]
        );
        let mut third = monitor(&directory);
        assert!(kinds(&mut third, vec![reading(after(3), 100.0)]).is_empty());
    }

    #[test]
    fn inconsistent_or_expired_readings_do_not_create_alert_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.json");
        let now = Utc::now();
        let mut monitor = Monitor::new(path.clone());
        let invalid = [
            reading(now - READING_AGE, 9.0),
            reading(now + TimeDelta::seconds(1), 9.0),
            Reading {
                reset: Some(now),
                ..reading(now, 9.0)
            },
            Reading {
                account: Some("x".repeat(KEY_LIMIT)),
                ..reading(now, 9.0)
            },
            reading(now, f64::NAN),
        ];
        assert!(!monitor.wants(&invalid, now));
        assert!(
            monitor
                .accept(3, PREFERENCES, invalid.into(), now, None)
                .is_empty()
        );
        assert!(monitor.accepted == 0 && !path.exists());
        std::fs::write(&path, b"{invalid").unwrap();
        assert!(kinds(&mut monitor, vec![reading(now, 9.0)]).is_empty());
        assert!(monitor.failed && monitor.last.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), b"{invalid");
        // The history of the first version starts again.
        std::fs::write(&path, br#"{"version":1,"revision":3,"accounts":{}}"#).unwrap();
        assert_eq!(kinds(&mut monitor, vec![reading(now, 9.0)]), [Kind::Low]);
    }
}
