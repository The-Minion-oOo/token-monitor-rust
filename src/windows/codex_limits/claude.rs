pub(in crate::windows) mod command;
#[cfg(windows)]
pub(super) mod sign_in;

use super::history::Account;
use super::rpc::{Error, Snapshot, Window};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::limit_readings::{self, Provider, Quota};
use crate::windows::profile_json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const INPUT_LIMIT: u64 = 256 * 1024;
const SNAPSHOT_LIMIT: u64 = 4096;
const PROFILE_LIMIT: u64 = 16 * 1024 * 1024;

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
            reset: Some(
                DateTime::from_timestamp(self.resets_at, 0).filter(limit_readings::plausible)?,
            ),
        })
    }
}

pub(in crate::windows) const QUOTA_FILE: &str = "token-monitor-rust-limits.json";

fn path(home: &Path) -> PathBuf {
    home.join(QUOTA_FILE)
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
}

/// Which account Claude Code is signed in to, by the key its session of claude.ai has too.
pub(super) fn account_key(home: &Path) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Profile {
        oauth_account: Names,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Names {
        account_uuid: String,
        organization_uuid: String,
    }
    // The file is beside the usual folder, and inside one that was chosen.
    let name = ".claude.json";
    let mut files = [home.join(name), home.with_file_name(name)].into_iter();
    let own: Names = files.find_map(|file| {
        let profile = profile_json::read_limited::<Profile>(&file, PROFILE_LIMIT);
        profile.ok().map(|profile| profile.oauth_account)
    })?;
    let (person, place) = (own.account_uuid, own.organization_uuid);
    let parts = format!("account:{person}:organization:{place}");
    Some(AccountIdentity::from_verified_parts(AccountProvider::Claude, &[&parts]).key)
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

/// The last reading of the status line. When that is older than `recent`, Claude Code is asked
/// with `command`, whose reading is newer.
pub(super) fn read(
    home: &Path,
    command: Option<&command::Command>,
    recent: Duration,
    cancel: &AtomicBool,
) -> Result<Snapshot, Error> {
    let saved = status_line(home);
    let recent = |saved: &Snapshot| {
        let age = (Utc::now() - saved.checked).to_std();
        !saved.windows.is_empty() && age.is_ok_and(|age| age < recent)
    };
    let command = command.filter(|_| !saved.as_ref().is_ok_and(recent));
    match command.map(|command| command.read(home, cancel)) {
        // Without a Claude Code that knows the command, the status line is all there is.
        None | Some(Err(Error::Missing)) => saved,
        Some(usage) => {
            let usage = usage?;
            Ok(Snapshot {
                checked: Utc::now(),
                windows: usage.windows,
                account: None,
                plan: usage.plan,
                credits: None,
                reset_credits: None,
                reset_ends: Vec::new(),
            })
        }
    }
}

fn status_line(home: &Path) -> Result<Snapshot, Error> {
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
        account: saved
            .profile
            .as_deref()
            .and_then(|profile| Account::claude(home, profile)),
        plan: None,
        credits: None,
        reset_credits: None,
        reset_ends: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::command::Command;
    use super::{Error, Utc, dashboard_quota, path, profile_json, read, record};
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
    fn claude_code_is_asked_once_the_status_line_is_old() {
        let dir = tempfile::tempdir().unwrap();
        // There is no such program, so asking it ends with an error of its own.
        let folder = dir.path().join("claude-probe");
        let command = Command::stand_in(folder.clone(), dir.path().join("missing"));
        let read = |command| {
            let recent = std::time::Duration::from_secs(60);
            let cancel = std::sync::atomic::AtomicBool::new(false);
            read(dir.path(), command, recent, &cancel).map(|snapshot| snapshot.windows.len())
        };
        assert_eq!(read(None), Err(Error::Missing));
        assert_eq!(read(Some(&command)), Err(Error::Unavailable));
        let reset = (Utc::now() + TimeDelta::hours(2)).timestamp();
        for (age, asked) in [(0, Ok(1)), (61, Err(Error::Unavailable))] {
            let window = json!({ "used_percentage": 12.0, "resets_at": reset });
            let checked = Utc::now() - TimeDelta::seconds(age);
            let saved = json!({ "checked": checked, "five_hour": window });
            profile_json::write(&path(dir.path()), &saved).unwrap();
            assert_eq!(read(Some(&command)), asked);
            assert_eq!(read(None), Ok(1));
        }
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
        assert!(quota.quota(at - TimeDelta::seconds(1)).is_none());
        for (now, minutes, until) in [
            (at, &[300, 10080][..], reset),
            (reset, &[10080], at + TimeDelta::minutes(5)),
        ] {
            let quota = quota.quota(now).unwrap();
            let shown: Vec<_> = quota.windows.iter().map(|window| window.minutes).collect();
            assert_eq!((&shown[..], quota.until), (minutes, until));
        }
        assert!(quota.quota(at + TimeDelta::minutes(5)).is_none());

        std::fs::write(path(dir.path()), "{").unwrap();
        assert!(dashboard_quota(dir.path()).is_none());
        std::fs::write(path(dir.path()), " ".repeat(4097)).unwrap();
        assert!(dashboard_quota(dir.path()).is_none());
    }
}
