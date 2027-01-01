pub(in crate::windows) mod command;
pub(super) mod sign_in;

use super::history::Account;
use super::rpc::{Error, Snapshot, Window};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::limit_readings::{self, Provider, Quota};
use crate::windows::profile_json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

const INPUT_LIMIT: u64 = 256 * 1024;
const SNAPSHOT_LIMIT: u64 = 4096;
const PROFILE_LIMIT: u64 = 16 * 1024 * 1024;
/// A new sign-in of Claude Code is noticed after this.
const MAX_AGE_OF_KEY: Duration = Duration::from_secs(60);

#[derive(Deserialize, Serialize)]
struct Saved {
    #[serde(flatten)]
    quota: DashboardQuota,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    /// Who was signed in at that time, where no profile was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    account: Option<String>,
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

/// The account Claude Code is signed in to, read again after a while.
#[derive(Default)]
pub(super) struct OwnKey {
    read: Option<Instant>,
    key: Arc<Mutex<Option<String>>>,
}

impl OwnKey {
    pub(super) fn current(&mut self, home: &Path) -> Option<String> {
        if self.read.is_none_or(|at| at.elapsed() >= MAX_AGE_OF_KEY) {
            let first = self.read.replace(Instant::now()).is_none();
            let (home, key) = (home.to_owned(), Arc::clone(&self.key));
            let read = move || {
                let own = signed_in(&home).map(|(key, _)| key);
                *key.lock().unwrap_or_else(PoisonError::into_inner) = own;
            };
            // Only the first answer is waited for, so that no second card shows up.
            if first {
                read();
            } else {
                let _ = thread::Builder::new()
                    .name("claude-account".into())
                    .spawn(read);
            }
        }
        self.key
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The file is beside the usual folder, and inside one that was chosen.
fn account_file(home: &Path, user: Option<PathBuf>) -> PathBuf {
    let name = ".claude.json";
    if user.is_some_and(|user| user.join(".claude") == home) {
        home.with_file_name(name)
    } else {
        home.join(name)
    }
}

/// The account that Claude Code is signed in to, as its own settings name it.
fn signed_in(home: &Path) -> Option<(String, Option<String>)> {
    account_key(&account_file(home, env::home_dir()))
}

/// Which account the file names, by the key its session of claude.ai has too, and its address.
fn account_key(file: &Path) -> Option<(String, Option<String>)> {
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
        #[serde(default)]
        email_address: Option<String>,
    }
    let profile: Profile = profile_json::read_limited(file, PROFILE_LIMIT).ok()?;
    let own = profile.oauth_account;
    let (person, place) = (own.account_uuid, own.organization_uuid);
    let parts = format!("account:{person}:organization:{place}");
    let key = AccountIdentity::from_verified_parts(AccountProvider::Claude, &[&parts]).key;
    let email = own.email_address.filter(|email| {
        !email.is_empty() && email.len() <= 254 && !email.chars().any(char::is_control)
    });
    Some((key, email))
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
    let account = match profile {
        Some(_) => None,
        None => signed_in(home).map(|(key, _)| key),
    };
    let saved = Saved {
        quota: DashboardQuota {
            checked: Utc::now(),
            five_hour: reading("five_hour", 300),
            seven_day: reading("seven_day", 10080),
        },
        profile,
        account,
    };
    let has_reading = |quota: &DashboardQuota| quota.windows().next().is_some();
    if !has_reading(&saved.quota)
        && profile_json::read_limited::<Saved>(&path(home), SNAPSHOT_LIMIT).is_ok_and(|last| {
            (&last.profile, &last.account) == (&saved.profile, &saved.account)
                && has_reading(&last.quota)
        })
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
    let before = signed_in(home);
    let saved = status_line(home);
    let recent = |saved: &Snapshot| {
        let age = (Utc::now() - saved.checked).to_std();
        !saved.windows.is_empty() && age.is_ok_and(|age| age < recent)
    };
    let command = command.filter(|_| !saved.as_ref().is_ok_and(recent));
    let usage = match command.map(|command| command.read(home, cancel)) {
        // Without a Claude Code that knows the command, the status line is all there is.
        None | Some(Err(Error::Missing)) => None,
        Some(usage) => Some(usage?),
    };
    // A reading during another sign-in belongs to neither account.
    let own = before.filter(|own| Some(own) == signed_in(home).as_ref());
    let (key, email) = own.unzip();
    let account = key.and_then(|key| Account::claude_key(&key));
    let mut snapshot = match usage {
        None => saved?,
        Some(usage) => Snapshot {
            checked: Utc::now(),
            windows: usage.windows,
            // A profile that was chosen for the status line has its history under its own name.
            account: match saved.ok().and_then(|saved| saved.account) {
                Some(chosen) if chosen.profile => account.is_some().then_some(chosen),
                _ => account.clone(),
            },
            plan: usage.plan,
            credits: None,
            reset_credits: None,
            reset_ends: Vec::new(),
        },
    };
    if let Some(shown) = &mut snapshot.account
        && (shown.profile || Some(&*shown) == account.as_ref())
    {
        shown.email = email.flatten();
    }
    Ok(snapshot)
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
        account: match (&saved.profile, &saved.account) {
            (Some(profile), _) => Account::claude(home, profile),
            (None, Some(key)) => Account::claude_key(key),
            (None, None) => None,
        },
        plan: None,
        credits: None,
        reset_credits: None,
        reset_ends: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::command::Command;
    use super::{Error, OwnKey, Path, Utc, account_file};
    use super::{dashboard_quota, path, profile_json, read, record};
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
    fn the_account_comes_from_the_file_of_the_folder_in_use() {
        let user = tempfile::tempdir().unwrap();
        let [usual, chosen] = [".claude", "work"].map(|name| user.path().join(name));
        let own = |home: &Path| account_file(home, Some(user.path().to_owned()));
        assert_eq!(own(&usual), user.path().join(".claude.json"));
        assert_eq!(own(&chosen), chosen.join(".claude.json"));

        std::fs::create_dir(&chosen).unwrap();
        let mut key = OwnKey::default();
        // A file beside a chosen folder is of another sign-in.
        let account = json!({"oauthAccount": {"accountUuid": "a", "organizationUuid": "o"}});
        profile_json::write(&own(&usual), &account).unwrap();
        assert!(key.current(&chosen).is_none());
        profile_json::write(&own(&chosen), &account).unwrap();
        assert!(key.current(&chosen).is_none());
        assert!(OwnKey::default().current(&chosen).is_some());
    }

    #[test]
    fn a_reading_belongs_to_the_account_of_its_time() {
        let home = tempfile::tempdir().unwrap();
        let recent = std::time::Duration::from_secs(60);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let account = || read(home.path(), None, recent, &cancel).unwrap().account;
        let sign_in = |person: &str| {
            let own = json!({"oauthAccount": {"accountUuid": person, "organizationUuid": "o",
                "emailAddress": format!("{person}@example.invalid")}});
            profile_json::write(&account_file(home.path(), None), &own).unwrap();
        };
        let reset = (Utc::now() + TimeDelta::hours(2)).timestamp();
        let window = json!({ "used_percentage": 12.0, "resets_at": reset });
        let limits = json!({ "rate_limits": { "five_hour": window } }).to_string();
        let line = |profile: Option<&str>, payload: &str| {
            let profile = profile.map(Into::into);
            record(home.path(), profile, payload.as_bytes(), Vec::new()).unwrap();
        };

        line(None, &limits);
        assert_eq!(account(), None);
        sign_in("a");
        line(None, &limits);
        let first = account().unwrap();
        assert_eq!(first.email.as_deref(), Some("a@example.invalid"));
        // The reading stays with the first account after another sign-in, without its address.
        sign_in("b");
        let kept = account().unwrap();
        assert_eq!((kept.binding(), &kept.email), (first.binding(), &None));
        line(None, "{}");
        assert_eq!(
            read(home.path(), None, recent, &cancel).unwrap().windows,
            []
        );
        assert_ne!(account().unwrap().binding(), first.binding());

        line(Some("work"), &limits);
        let chosen = account().unwrap();
        assert!(chosen.profile && chosen.email.as_deref() == Some("b@example.invalid"));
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
