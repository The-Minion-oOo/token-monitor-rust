use super::history::Account;
use super::rpc::{Error, Snapshot, Window};
use crate::windows::limit_readings::{self, Provider, Quota};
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

    pub(in crate::windows) fn quota(&self, now: DateTime<Utc>) -> Option<Quota> {
        let windows = self
            .windows()
            .map(|window| limit_readings::Window::timed(window.minutes, window.used, window.reset));
        Quota::new(Provider::CLAUDE, self.checked, super::MAX_AGE, windows, now)
    }

    pub(in crate::windows) fn current(
        &self,
        now: DateTime<Utc>,
    ) -> ([Option<DashboardWindow>; 2], Option<Duration>) {
        if self.checked > now {
            return ([None; 2], (self.checked - now).to_std().ok());
        }
        if !super::fresh(self.checked, now, super::MAX_AGE) {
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
            .map(|reading| Reading {
                used_percentage: reading.used_percentage.clamp(0.0, 100.0),
                ..reading
            })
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
    let has_reading = |quota: &DashboardQuota| quota.windows().next().is_some();
    if !has_reading(&saved.quota)
        && profile_json::read_limited::<Saved>(&path(home), SNAPSHOT_LIMIT)
            .is_ok_and(|last| last.profile == saved.profile && has_reading(&last.quota))
    {
        // Keep the last reading with its own check time, so it still expires.
        return Ok(());
    }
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
    use super::{Duration, Utc, dashboard_quota, path, profile_json, record};
    use chrono::{DateTime, TimeDelta};
    use serde_json::json;

    #[test]
    fn a_payload_without_limits_keeps_the_last_reading_of_the_same_profile() {
        let dir = tempfile::tempdir().unwrap();
        let reset = (Utc::now() + TimeDelta::hours(2)).timestamp();
        let window = |used: f64| json!({ "used_percentage": used, "resets_at": reset });
        let send = |profile: &str, payload: serde_json::Value| {
            record(
                dir.path(),
                Some(profile.into()),
                payload.to_string().as_bytes(),
                Vec::new(),
            )
            .unwrap();
            dashboard_quota(dir.path()).unwrap()
        };
        let both =
            json!({ "rate_limits": { "five_hour": window(12.0), "seven_day": window(34.5) } });
        let first = send("work", both);
        assert_eq!(first.windows().count(), 2);
        assert_eq!(send("work", json!({})), first);
        assert_eq!(send("work", json!({ "rate_limits": null })), first);

        // A window missing from a real reading is not carried under the new check time.
        let weekly = send(
            "work",
            json!({ "rate_limits": { "seven_day": window(35.0) } }),
        );
        assert!(weekly.checked >= first.checked);
        assert_eq!(
            weekly.windows().map(|w| w.minutes).collect::<Vec<_>>(),
            [10080]
        );
        assert_eq!(send("personal", json!({})).windows().count(), 0);
    }

    #[test]
    fn a_window_reported_over_its_limit_is_shown_as_spent() {
        let dir = tempfile::tempdir().unwrap();
        let reset = (Utc::now() + TimeDelta::hours(2)).timestamp();
        let payload = json!({"rate_limits":{
            "five_hour":{"used_percentage":100.4,"resets_at":reset},
            "seven_day":{"used_percentage":40.0,"resets_at":reset},
        }});
        let mut line = Vec::new();
        record(dir.path(), None, payload.to_string().as_bytes(), &mut line).unwrap();
        assert_eq!(
            String::from_utf8(line).unwrap(),
            "Claude Code 5h 0.0% left · 7d 60.0% left\n"
        );
        let quota = dashboard_quota(dir.path()).unwrap();
        assert_eq!(
            quota
                .windows()
                .map(|window| window.used)
                .collect::<Vec<_>>(),
            [100.0, 40.0]
        );
    }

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
