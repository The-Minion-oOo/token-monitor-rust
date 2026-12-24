use crate::transcripts::ordinary;
use chrono::{DateTime, Days, Local, TimeDelta, Utc};
use serde::Deserialize;
use std::collections::{BinaryHeap, VecDeque};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

pub const MAX_AGE: TimeDelta = TimeDelta::minutes(15);
const MAX_FILES: usize = 8;
const MAX_TAIL: u64 = 192 * 1024;

#[derive(Default)]
pub struct Sources {
    enabled: AtomicBool,
    changed: Mutex<VecDeque<PathBuf>>,
}

impl Sources {
    pub fn set_enabled(&self, enabled: bool) -> bool {
        let changed = self.enabled.swap(enabled, Ordering::Relaxed) != enabled;
        if changed
            && !enabled
            && let Ok(mut names) = self.changed.lock()
        {
            names.clear();
        }
        changed
    }

    pub fn note_changes(&self, root: &Path, paths: &[PathBuf]) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        for path in paths
            .iter()
            .filter(|path| path.starts_with(root) && is_rollout(path))
        {
            if let Ok(mut names) = self.changed.lock() {
                names.retain(|existing| existing != path);
                names.push_front(path.clone());
                names.truncate(MAX_FILES);
            }
        }
    }

    pub fn read(&self, root: &Path, now: DateTime<Utc>) -> Option<Observation> {
        let changed = self.changed.lock().ok()?.clone();
        let canonical_root = root.canonicalize().ok()?;
        let recent = recent_files(root, now).filter(|path| !changed.contains(path));
        changed
            .iter()
            .cloned()
            .chain(recent)
            .filter_map(|path| {
                let within_root = canonical_root.join(path.strip_prefix(root).ok()?);
                // A notification or a directory entry can survive replacement of its file.
                (path.canonicalize().ok()? == within_root)
                    .then(|| read_tail(&within_root, now))
                    .flatten()
            })
            .max_by_key(|reading| reading.at)
    }
}

fn is_rollout(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Window {
    pub used_percent: f64,
    pub window_minutes: u32,
    resets_at: i64,
}

impl Window {
    pub fn reset_at(self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(self.resets_at, 0)
    }
}

pub fn duration_label(minutes: u32) -> String {
    if minutes.is_multiple_of(1440) {
        format!("{}d", minutes / 1440)
    } else if minutes.is_multiple_of(60) {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    at: DateTime<Utc>,
    windows: [Option<Window>; 2],
    /// The plan as Codex names it.
    pub plan: Option<String>,
}

impl Observation {
    pub fn at(&self) -> DateTime<Utc> {
        self.at
    }

    pub fn current(
        &self,
        now: DateTime<Utc>,
    ) -> (impl Iterator<Item = Window> + use<'_>, Option<Duration>) {
        let age_limit = self.at + MAX_AGE;
        let mut next = None;
        if self.at <= now && now < age_limit {
            for window in self.windows.iter().flatten() {
                if let Some(reset) =
                    DateTime::from_timestamp(window.resets_at, 0).filter(|&at| at > now)
                {
                    let expiry = reset.min(age_limit);
                    next =
                        Some(next.map_or(expiry, |previous: DateTime<Utc>| previous.min(expiry)));
                }
            }
        }
        let windows = self.windows.into_iter().flatten().filter(move |window| {
            self.at <= now && now < age_limit && window.resets_at > now.timestamp()
        });
        (
            windows,
            next.and_then(|expiry| (expiry - now).to_std().ok()),
        )
    }
}

#[derive(Deserialize)]
struct Event<'a> {
    timestamp: DateTime<Utc>,
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    payload: Payload<'a>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(borrow)]
    rate_limits: Option<Limits<'a>>,
}

#[derive(Deserialize)]
struct Limits<'a> {
    limit_id: Option<&'a str>,
    primary: Option<serde_json::Value>,
    secondary: Option<serde_json::Value>,
    plan_type: Option<serde_json::Value>,
}

fn record(line: &[u8], now: DateTime<Utc>) -> Option<Observation> {
    let line = std::str::from_utf8(line).ok()?;
    if !line.contains("\"rate_limits\"") {
        return None;
    }
    let event: Event<'_> = serde_json::from_str(line).ok()?;
    let limits = event.payload.rate_limits?;
    if event.kind != "event_msg"
        || event.payload.kind != "token_count"
        || !matches!(limits.limit_id, None | Some("codex"))
        || event.timestamp > now
        || now - event.timestamp >= MAX_AGE
    {
        return None;
    }
    let windows = [limits.primary, limits.secondary].map(|window| {
        let mut window: Window = serde_json::from_value(window?).ok()?;
        window.used_percent = window.used_percent.clamp(0.0, 100.0);
        Some(window).filter(|window| {
            window.window_minutes > 0
                && DateTime::from_timestamp(window.resets_at, 0)
                    .is_some_and(|at| at > event.timestamp)
        })
    });
    Some(Observation {
        at: event.timestamp,
        windows,
        plan: limits
            .plan_type
            .and_then(|plan| Some(plan.as_str()?.to_owned())),
    })
}

fn read_tail(path: &Path, now: DateTime<Utc>) -> Option<Observation> {
    let mut file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || !ordinary(&metadata) {
        return None;
    }
    let len = metadata.len();
    let start = len.saturating_sub(MAX_TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    file.take(len - start).read_to_end(&mut tail).ok()?;
    let begin = if start == 0 {
        0
    } else {
        tail.iter().position(|&b| b == b'\n')? + 1
    };
    let end = tail.iter().rposition(|&b| b == b'\n')?;
    tail.get(begin..end)?
        .rsplit(|&byte| byte == b'\n')
        .filter_map(|line| record(line, now))
        .max_by_key(|reading| reading.at)
}

fn recent_files(root: &Path, now: DateTime<Utc>) -> impl Iterator<Item = PathBuf> {
    let today = now.with_timezone(&Local).date_naive();
    let modified_after = SystemTime::from(now - MAX_AGE - TimeDelta::minutes(1));
    let mut recent = BinaryHeap::new();
    for day in [today, today - Days::new(1)] {
        let mut folder = root.to_path_buf();
        let parts = [
            day.format("%Y").to_string(),
            day.format("%m").to_string(),
            day.format("%d").to_string(),
        ];
        let ordinary_dir = |path: &Path| {
            fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && ordinary(&meta))
        };
        if !ordinary_dir(&folder)
            || !parts.iter().all(|part| {
                folder.push(part);
                ordinary_dir(&folder)
            })
        {
            continue;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        // Entries usually arrive oldest first, so a cap here would drop the newest file.
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_rollout(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_file()
                && ordinary(&meta)
                && let Ok(modified) = meta.modified()
                && modified >= modified_after
            {
                recent.push(std::cmp::Reverse((modified, path)));
                if recent.len() > MAX_FILES {
                    recent.pop();
                }
            }
        }
    }
    recent.into_iter().map(|std::cmp::Reverse((_, path))| path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn quota(at: DateTime<Utc>, id: &str) -> Value {
        json!({
            "timestamp": at, "type": "event_msg", "payload": {
                "type": "token_count", "rate_limits": {"limit_id": id,
                    "primary": {"used_percent": 30.0, "window_minutes": 300, "resets_at": at.timestamp() + 60},
                    "secondary": {"used_percent": 20.0, "window_minutes": 10080, "resets_at": at.timestamp() + 1000}
                }
            }
        })
    }

    #[test]
    fn each_window_expires_at_its_reset_or_at_maximum_age() {
        let now = Utc::now();
        let quota = record(&serde_json::to_vec(&quota(now, "codex")).unwrap(), now).unwrap();
        let (windows, expiry) = quota.current(now);
        assert_eq!(
            windows
                .map(|window| window.window_minutes)
                .collect::<Vec<_>>(),
            [300, 10080]
        );
        assert!(expiry.unwrap() <= Duration::from_secs(60));
        let (windows, expiry) = quota.current(now + TimeDelta::minutes(1));
        assert_eq!(windows.count(), 1);
        assert_eq!(expiry, Some(Duration::from_secs(840)));
        assert_eq!(quota.current(now + MAX_AGE).0.count(), 0);
    }

    #[test]
    fn reject_future_and_other_buckets_and_keep_the_valid_window() {
        let now = Utc::now();
        let parse = |event: Value| record(&serde_json::to_vec(&event).unwrap(), now);
        assert!(parse(quota(now, "model-only")).is_none());
        assert!(parse(quota(now + TimeDelta::seconds(10), "codex")).is_none());
        assert!(parse(quota(now - MAX_AGE, "codex")).is_none());
        // The plan stands beside the windows, and a reading without one still counts.
        for (plan, expected) in [
            (json!("plus"), Some("plus")),
            (json!(null), None),
            (json!(7), None),
        ] {
            let mut event = quota(now, "codex");
            event["payload"]["rate_limits"]["plan_type"] = plan;
            assert_eq!(parse(event).unwrap().plan.as_deref(), expected);
        }
        let mut event = quota(now, "codex");
        event["payload"]["rate_limits"]["primary"]["window_minutes"] = Value::Null;
        let reading = parse(event).unwrap();
        assert_eq!(reading.current(now).0.next().unwrap().window_minutes, 10080);

        let mut event = quota(now, "codex");
        event["payload"]["rate_limits"]["primary"]["used_percent"] = json!(101.5);
        let reading = parse(event).unwrap();
        let used = reading.current(now).0.next().unwrap().used_percent;
        assert!((100.0..=101.5).contains(&used));
    }

    #[test]
    fn a_busy_day_still_reads_its_newest_rollout() {
        let root = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let day = now.with_timezone(&Local).format("%Y/%m/%d").to_string();
        let folder = root.path().join(day);
        fs::create_dir_all(&folder).unwrap();
        let old = SystemTime::from(now - TimeDelta::hours(2));
        for index in 0..300 {
            let file = File::create(folder.join(format!("rollout-a{index:03}.jsonl"))).unwrap();
            file.set_modified(old).unwrap();
        }
        fs::write(
            folder.join("rollout-b.jsonl"),
            format!("{}\n", quota(now, "codex")),
        )
        .unwrap();
        let reading = Sources::default().read(root.path(), now).unwrap();
        assert_eq!(reading.at, now);
    }
}
