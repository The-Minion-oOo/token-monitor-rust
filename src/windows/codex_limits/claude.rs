use super::history::Account;
use super::rpc::{Error, Snapshot, Window};
use crate::windows::profile_json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const INPUT_LIMIT: u64 = 256 * 1024;
const SNAPSHOT_LIMIT: u64 = 4096;

#[derive(Deserialize, Serialize)]
struct Saved {
    #[serde(flatten)]
    quota: DashboardQuota,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(in crate::windows) struct DashboardQuota {
    checked: DateTime<Utc>,
    five_hour: Option<Reading>,
    seven_day: Option<Reading>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct Reading {
    used_percentage: f64,
    resets_at: i64,
}

impl Reading {
    fn window(&self, minutes: u32) -> Option<Window> {
        if !(0.0..=100.0).contains(&self.used_percentage) || self.resets_at <= 0 {
            return None;
        }
        Some(Window {
            bucket: None,
            minutes,
            used: self.used_percentage,
            reset: Some(DateTime::from_timestamp(self.resets_at, 0)?),
        })
    }
}

pub(in crate::windows) const QUOTA_FILE: &str = "token-monitor-rust-limits.json";

fn path(home: &Path) -> PathBuf {
    home.join(QUOTA_FILE)
}

#[derive(Clone, Copy)]
pub(in crate::windows) struct DashboardWindow {
    pub minutes: u32,
    pub used: f64,
    pub reset: DateTime<Utc>,
}

impl DashboardQuota {
    fn windows(&self) -> impl Iterator<Item = Window> + use<'_> {
        [(self.five_hour, 300), (self.seven_day, 10080)]
            .into_iter()
            .filter_map(|(reading, minutes)| reading?.window(minutes))
    }

    pub(in crate::windows) fn current(
        &self,
        now: DateTime<Utc>,
    ) -> ([Option<DashboardWindow>; 2], Option<Duration>) {
        if self.checked > now {
            return ([None; 2], (self.checked - now).to_std().ok());
        }
        if !super::fresh(self.checked, now) {
            return ([None; 2], None);
        }
        let mut expiry = self.checked + super::MAX_AGE;
        let mut windows = self.windows().filter_map(|window| {
            let reset = window.reset.filter(|&reset| reset > now)?;
            expiry = expiry.min(reset);
            Some(DashboardWindow {
                minutes: window.minutes,
                used: window.used,
                reset,
            })
        });
        let shown = [windows.next(), windows.next()];
        let wait = if shown[0].is_some() {
            (expiry - now).to_std().ok()
        } else {
            None
        };
        (shown, wait)
    }
}

pub(in crate::windows) fn dashboard_quota(home: &Path) -> Option<DashboardQuota> {
    profile_json::read_limited(&path(home), SNAPSHOT_LIMIT).ok()
}

pub(in crate::windows) fn record(
    home: &Path,
    profile: Option<String>,
    input: impl Read,
    mut output: impl Write,
) -> io::Result<()> {
    let mut bytes = Vec::new();
    input.take(INPUT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > INPUT_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    let document = value.as_object().ok_or(io::ErrorKind::InvalidData)?;
    let limits = document.get("rate_limits");
    let reading = |name, minutes| {
        limits
            .and_then(|limits| limits.get(name))
            .and_then(|row| Reading::deserialize(row).ok())
            .filter(|reading| reading.window(minutes).is_some())
    };
    let saved = Saved {
        quota: DashboardQuota {
            checked: Utc::now(),
            five_hour: reading("five_hour", 300),
            seven_day: reading("seven_day", 10080),
        },
        profile,
    };
    profile_json::write(&path(home), &saved)?;
    let display: Vec<_> = [
        (&saved.quota.five_hour, "5h"),
        (&saved.quota.seven_day, "7d"),
    ]
    .into_iter()
    .filter_map(|(reading, label)| {
        let reading = reading.as_ref()?;
        (reading.resets_at > saved.quota.checked.timestamp())
            .then(|| format!("{label} {:.1}% left", 100.0 - reading.used_percentage))
    })
    .collect();
    if !display.is_empty() {
        writeln!(output, "Claude Code {}", display.join(" · "))?;
    }
    Ok(())
}

pub(super) fn read(home: &Path) -> Result<Snapshot, Error> {
    let saved: Saved =
        profile_json::read_limited(&path(home), SNAPSHOT_LIMIT).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                Error::Missing
            } else {
                Error::Unavailable
            }
        })?;
    let windows = saved.quota.windows().collect();
    Ok(Snapshot {
        checked: saved.quota.checked,
        windows,
        quota_session: None,
        account: saved
            .profile
            .as_deref()
            .and_then(|profile| Account::claude(home, profile)),
        credits: None,
        reset_credits: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Duration, Utc, dashboard_quota, path, profile_json};
    use chrono::{DateTime, TimeDelta};
    use serde_json::json;

    #[test]
    fn dashboard_read_ignores_profiles_and_expires_each_window_independently() {
        let dir = tempfile::tempdir().unwrap();
        let at: DateTime<Utc> = "2026-12-15T12:00:00Z".parse().unwrap();
        let reset = at + TimeDelta::minutes(2);
        profile_json::write(&path(dir.path()), &json!({
            "checked": at,
            "profile": { "ignored": true },
            "five_hour": { "used_percentage": 35.5, "resets_at": reset.timestamp() },
            "seven_day": { "used_percentage": 20.0, "resets_at": (at + TimeDelta::days(2)).timestamp() },
        })).unwrap();
        let quota = dashboard_quota(dir.path()).unwrap();
        let (windows, wait) = quota.current(at - TimeDelta::seconds(1));
        assert!(windows[0].is_none());
        assert_eq!(wait, Some(Duration::from_secs(1)));
        let (windows, wait) = quota.current(at);
        assert_eq!(
            windows.map(|window| window.map(|w| w.minutes)),
            [Some(300), Some(10080)]
        );
        assert_eq!(wait, Some(Duration::from_secs(120)));
        let (windows, wait) = quota.current(reset);
        assert_eq!(
            windows.map(|window| window.map(|w| w.minutes)),
            [Some(10080), None]
        );
        assert_eq!(wait, Some(Duration::from_secs(180)));
        assert!(
            quota
                .current(at + TimeDelta::minutes(5))
                .0
                .iter()
                .all(Option::is_none)
        );

        std::fs::write(path(dir.path()), "{").unwrap();
        assert!(dashboard_quota(dir.path()).is_none());
        std::fs::write(path(dir.path()), " ".repeat(4097)).unwrap();
        assert!(dashboard_quota(dir.path()).is_none());
    }
}
