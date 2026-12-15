use super::history::Account;
use super::rpc::{Error, Snapshot, Window};
use crate::windows::profile_json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const INPUT_LIMIT: u64 = 256 * 1024;
const SNAPSHOT_LIMIT: u64 = 4096;

#[derive(Deserialize, Serialize)]
struct Saved {
    checked: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    five_hour: Option<Reading>,
    seven_day: Option<Reading>,
}

#[derive(Deserialize, Serialize)]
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

fn path(home: &Path) -> PathBuf {
    home.join("token-monitor-rust-limits.json")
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
        checked: Utc::now(),
        profile,
        five_hour: reading("five_hour", 300),
        seven_day: reading("seven_day", 10080),
    };
    profile_json::write(&path(home), &saved)?;
    let display: Vec<_> = [(&saved.five_hour, "5h"), (&saved.seven_day, "7d")]
        .into_iter()
        .filter_map(|(reading, label)| {
            let reading = reading.as_ref()?;
            (reading.resets_at > saved.checked.timestamp())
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
    let windows = [(saved.five_hour, 300), (saved.seven_day, 10080)]
        .into_iter()
        .filter_map(|(reading, minutes)| reading?.window(minutes))
        .collect();
    Ok(Snapshot {
        checked: saved.checked,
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
