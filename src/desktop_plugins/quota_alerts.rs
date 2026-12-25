use super::Preferences;
use crate::desktop_locale::{self, Language, phrase};
use crate::profile_json;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LEDGER_LIMIT: u64 = 16 * 1024;
const ACCOUNT_LIMIT: usize = 32;
const READING_AGE: TimeDelta = TimeDelta::minutes(5);
const DISPLAY_TIME: Duration = Duration::from_secs(12);

pub(crate) struct Reading<'a> {
    pub(crate) account: &'a str,
    pub(crate) checked: DateTime<Utc>,
    pub(crate) reset: DateTime<Utc>,
    pub(crate) remaining: f64,
}

impl Reading<'_> {
    fn usable(&self, now: DateTime<Utc>) -> bool {
        valid_account(self.account)
            && self.checked <= now
            && now - self.checked < READING_AGE
            && self.reset > now
            && (0.0..=100.0).contains(&self.remaining)
    }
}

fn valid_account(account: &str) -> bool {
    account.len() == 64 && account.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Low,
    Restored,
    Full,
}

#[derive(Clone, Copy)]
struct Alert {
    kind: Kind,
    remaining: f64,
    until: Instant,
}

impl Alert {
    fn message(self, language: Language) -> String {
        let text = match self.kind {
            Kind::Low => "Codex session quota is low · {left}% left",
            Kind::Restored => "Codex session quota recovered · {left}% left",
            Kind::Full => "Codex session quota is full",
        };
        let left = language.decimal(format!("{:.1}", self.remaining));
        language.fill(text, &[("left", &left)])
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
struct Seen {
    checked: DateTime<Utc>,
    low: bool,
}

#[derive(Deserialize, Serialize)]
struct Ledger {
    version: u8,
    revision: u64,
    accounts: BTreeMap<String, Seen>,
}

impl Ledger {
    fn empty(revision: u64) -> Self {
        Self {
            version: 1,
            revision,
            accounts: BTreeMap::new(),
        }
    }

    fn load(path: &Path, revision: u64) -> io::Result<Self> {
        let disk: Self = match profile_json::read_limited(path, LEDGER_LIMIT) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::empty(revision));
            }
            Err(error) => return Err(error),
        };
        if disk.version != 1
            || disk.accounts.len() > ACCOUNT_LIMIT
            || !disk.accounts.keys().all(|key| valid_account(key))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if disk.revision == revision {
            Ok(disk)
        } else {
            Ok(Self::empty(revision))
        }
    }
}

pub(super) struct Monitor {
    path: PathBuf,
    revision: Option<u64>,
    baseline: BTreeMap<String, (DateTime<Utc>, f64)>,
    alert: Option<Alert>,
    last: Option<Kind>,
    accepted: u64,
    failed: bool,
}

impl Monitor {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            revision: None,
            baseline: BTreeMap::new(),
            alert: None,
            last: None,
            accepted: 0,
            failed: false,
        }
    }

    pub(super) fn stop(&mut self) {
        self.revision = None;
        self.baseline.clear();
        self.alert = None;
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

    pub(super) fn close_limits(&mut self) {
        self.alert = None;
    }

    pub(super) fn pause(&mut self) {
        self.close_limits();
        self.failed = true;
    }

    pub(super) fn accept(
        &mut self,
        revision: u64,
        preferences: Preferences,
        reading: Reading<'_>,
        now: DateTime<Utc>,
    ) {
        if self.revision != Some(revision) {
            self.stop();
            self.revision = Some(revision);
        }
        if !reading.usable(now) {
            return;
        }
        self.failed = self.evaluate(revision, preferences, reading).is_err();
    }

    fn evaluate(
        &mut self,
        revision: u64,
        preferences: Preferences,
        reading: Reading<'_>,
    ) -> io::Result<()> {
        let mut ledger = Ledger::load(&self.path, revision)?;
        let previous = ledger.accounts.get(reading.account).copied();
        if previous.is_some_and(|seen| reading.checked <= seen.checked) {
            return Ok(());
        }
        if previous.is_none() && ledger.accounts.len() == ACCOUNT_LIMIT {
            let oldest = ledger
                .accounts
                .iter()
                .min_by_key(|(_, seen)| seen.checked)
                .map(|(key, _)| key.clone())
                .ok_or(io::ErrorKind::InvalidData)?;
            ledger.accounts.remove(&oldest);
        }
        let threshold = f64::from(preferences.threshold);
        let low = reading.remaining < threshold;
        let baseline = self.baseline.get(reading.account).filter(|(checked, _)| {
            // Another window may have advanced the ledger since the last local observation.
            previous.is_some_and(|seen| seen.checked == *checked)
        });
        let kind = if low {
            (preferences.low_quota && !previous.is_some_and(|seen| seen.low)).then_some(Kind::Low)
        } else if let Some((_, remaining)) = baseline.filter(|_| preferences.recovery) {
            if reading.remaining == 100.0 && *remaining < 100.0 {
                Some(Kind::Full)
            } else if *remaining < threshold {
                Some(Kind::Restored)
            } else {
                None
            }
        } else {
            None
        };

        ledger.accounts.insert(
            reading.account.into(),
            Seen {
                checked: reading.checked,
                low,
            },
        );
        profile_json::write(&self.path, &ledger)?;
        self.baseline
            .retain(|account, _| ledger.accounts.contains_key(account));
        self.baseline
            .insert(reading.account.into(), (reading.checked, reading.remaining));
        self.accepted = self.accepted.saturating_add(1);
        if let Some(kind) = kind {
            self.last = Some(kind);
            self.alert = Some(Alert {
                kind,
                remaining: reading.remaining,
                until: Instant::now() + DISPLAY_TIME,
            });
        }
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut eframe::egui::Ui) {
        let Some(alert) = self.alert else { return };
        let now = Instant::now();
        if now >= alert.until {
            self.alert = None;
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong(alert.message(desktop_locale::language(ui)));
            if ui.button(phrase(ui, "Dismiss")).clicked() {
                self.alert = None;
            }
        });
        ui.ctx().request_repaint_after(alert.until - now);
    }

    pub(super) fn status(&self) -> &'static str {
        if self.failed {
            "Could not save the alert state. Alerts are paused until the state is available."
        } else if self.baseline.is_empty() {
            "Waiting for a verified reading from Windows Codex Limits."
        } else {
            "Checking verified readings from Windows Codex Limits."
        }
    }

    pub(super) fn evidence(&self) -> serde_json::Value {
        serde_json::json!({"accepted":self.accepted,"last":self.last,"visible":self.alert.is_some(),"failed":self.failed})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn preferences() -> Preferences {
        Preferences {
            low_quota: true,
            threshold: 10,
            recovery: true,
        }
    }

    fn reading(checked: DateTime<Utc>, remaining: f64) -> Reading<'static> {
        Reading {
            account: FIRST,
            checked,
            reset: checked + TimeDelta::hours(1),
            remaining,
        }
    }

    #[test]
    fn crossing_and_full_restore_match_the_stock_plugin() {
        let directory = tempfile::tempdir().unwrap();
        let mut monitor = Monitor::new(directory.path().join("ledger.json"));
        let start = Utc::now();
        let expected = [
            Some(Kind::Low),
            None,
            Some(Kind::Restored),
            Some(Kind::Full),
            None,
        ];
        for (offset, (remaining, expected)) in [9.0, 9.0, 10.0, 100.0, 100.0]
            .into_iter()
            .zip(expected)
            .enumerate()
        {
            let now = start + TimeDelta::seconds(offset as i64);
            monitor.close_limits();
            monitor.accept(3, preferences(), reading(now, remaining), now);
            assert_eq!(monitor.alert.map(|alert| alert.kind), expected);
        }
    }

    #[test]
    fn restart_retains_the_low_latch_but_requires_a_new_recovery_baseline() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.json");
        let now = Utc::now();
        let mut first = Monitor::new(path.clone());
        first.accept(3, preferences(), reading(now, 9.0), now);
        assert_eq!(first.last, Some(Kind::Low));

        let mut second = Monitor::new(path);
        second.accept(3, preferences(), reading(now, 9.0), now);
        assert_eq!(second.accepted, 0);
        let later = now + TimeDelta::seconds(1);
        second.accept(3, preferences(), reading(later, 9.0), later);
        assert_eq!(second.last, None);
        let later = later + TimeDelta::seconds(1);
        second.accept(3, preferences(), reading(later, 100.0), later);
        assert_eq!(second.last, Some(Kind::Full));
    }

    #[test]
    fn inconsistent_or_expired_readings_do_not_create_alert_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.json");
        let now = Utc::now();
        let mut monitor = Monitor::new(path.clone());
        for invalid in [
            reading(now - READING_AGE, 9.0),
            reading(now + TimeDelta::seconds(1), 9.0),
            Reading {
                reset: now,
                ..reading(now, 9.0)
            },
            Reading {
                account: "",
                ..reading(now, 9.0)
            },
            reading(now, f64::NAN),
        ] {
            monitor.accept(3, preferences(), invalid, now);
        }
        assert_eq!(monitor.accepted, 0);
        assert!(!path.exists());
        std::fs::write(&path, b"{invalid").unwrap();
        monitor.accept(3, preferences(), reading(now, 9.0), now);
        assert!(monitor.failed);
        assert_eq!(monitor.last, None);
        assert_eq!(std::fs::read(path).unwrap(), b"{invalid");
    }
}
