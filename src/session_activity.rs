use chrono::{DateTime, Local, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const ACTIVE_WINDOW: TimeDelta = TimeDelta::minutes(10);
const MAX_ENTRIES_PER_DAY: usize = 2048;
const MAX_ROLLOUTS: usize = 24;
const TAIL_BYTES: u64 = 256 * 1024;
const MAX_PENDING: usize = 32;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct Activity {
    pub(crate) running: u8,
    pub(crate) waiting: u8,
}

impl Activity {
    pub(crate) fn active(self) -> bool {
        self.running != 0 || self.waiting != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Idle,
    Running,
    Waiting,
}

#[derive(Default)]
struct Turn {
    stamp: Option<DateTime<Utc>>,
    recheck_at: Option<DateTime<Utc>>,
    ended: bool,
    pending: BTreeSet<String>,
}

#[derive(Deserialize)]
struct Entry<'a> {
    timestamp: Option<&'a str>,
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    #[serde(borrow)]
    payload: Option<Payload<'a>>,
}

#[derive(Deserialize)]
struct Payload<'a> {
    #[serde(rename = "type")]
    kind: Option<&'a str>,
    name: Option<&'a str>,
    call_id: Option<&'a str>,
}

impl Turn {
    fn observe(&mut self, row: &[u8], now: DateTime<Utc>) {
        let Ok(entry) = serde_json::from_slice::<Entry<'_>>(row) else {
            return;
        };
        if !matches!(
            entry.kind,
            Some("event_msg" | "response_item" | "turn_context")
        ) {
            return;
        }
        let Some(stamp) = entry
            .timestamp
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|stamp| stamp.to_utc())
        else {
            return;
        };
        if stamp > now {
            self.recheck_at = Some(self.recheck_at.map_or(stamp, |prior| prior.min(stamp)));
            return;
        }
        if let Some(payload) = entry.payload {
            match payload.kind {
                Some("task_started") => {
                    self.ended = false;
                    self.pending.clear();
                }
                Some("task_complete" | "turn_aborted") => {
                    self.ended = true;
                    self.pending.clear();
                }
                Some("function_call" | "function_call_output") => {
                    if let Some(id) = payload
                        .call_id
                        .filter(|id| !id.is_empty() && id.len() <= 256)
                    {
                        match payload.kind {
                            Some("function_call")
                                if payload.name == Some("request_user_input")
                                    && self.pending.len() < MAX_PENDING =>
                            {
                                self.pending.insert(id.to_owned());
                            }
                            Some("function_call_output") => {
                                self.pending.remove(id);
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        self.stamp = Some(self.stamp.map_or(stamp, |prior| prior.max(stamp)));
    }

    fn state(&self, now: DateTime<Utc>) -> State {
        if self.ended
            || self
                .stamp
                .is_none_or(|stamp| now - stamp > ACTIVE_WINDOW || stamp > now)
        {
            State::Idle
        } else if self.pending.is_empty() {
            State::Running
        } else {
            State::Waiting
        }
    }
}

struct CachedTurn {
    modified: SystemTime,
    length: u64,
    turn: Turn,
}

pub(crate) struct CodexActivity {
    sessions: PathBuf,
    turns: BTreeMap<PathBuf, CachedTurn>,
}

impl CodexActivity {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            sessions: home.join("sessions"),
            turns: BTreeMap::new(),
        }
    }

    pub(crate) fn scan(&mut self, now: DateTime<Utc>) -> Activity {
        let mut activity = Activity::default();
        let Ok(root) = self.sessions.canonicalize() else {
            self.turns.clear();
            return activity;
        };
        let home = self
            .sessions
            .parent()
            .and_then(|path| path.canonicalize().ok());
        if !home.is_some_and(|home| root.starts_with(home)) {
            self.turns.clear();
            return activity;
        }
        let today = now.with_timezone(&Local).date_naive();
        let mut candidates = Vec::new();
        for day in [today, today.pred_opt().unwrap_or(today)] {
            let folder = root.join(day.format("%Y/%m/%d").to_string());
            let Ok(folder) = folder.canonicalize() else {
                continue;
            };
            if !folder.starts_with(&root) {
                continue;
            }
            let Ok(entries) = folder.read_dir() else {
                continue;
            };
            for entry in entries.take(MAX_ENTRIES_PER_DAY).flatten() {
                let named = entry.file_name();
                let Some(name) = named.to_str() else { continue };
                if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                let Ok(modified) = metadata.modified() else {
                    continue;
                };
                if metadata.is_file() && now - DateTime::<Utc>::from(modified) <= ACTIVE_WINDOW {
                    candidates.push((modified, entry.path(), metadata));
                }
            }
        }
        candidates.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut turns = BTreeMap::new();
        for (modified, path, metadata) in candidates.into_iter().take(MAX_ROLLOUTS) {
            if let Ok(path) = path.canonicalize()
                && path.starts_with(&root)
                && !turns.contains_key(&path)
            {
                let cached = self.turns.remove(&path);
                let turn = cached
                    .filter(|old| {
                        old.modified == modified
                            && old.length == metadata.len()
                            && old.turn.recheck_at.is_none_or(|recheck| recheck > now)
                    })
                    .or_else(|| read_turn(&path, &metadata, modified, now).ok());
                if let Some(turn) = turn {
                    match turn.turn.state(now) {
                        State::Running => activity.running += 1,
                        State::Waiting => activity.waiting += 1,
                        State::Idle => {}
                    }
                    turns.insert(path, turn);
                }
            }
        }
        self.turns = turns;
        activity
    }
}

fn read_turn(
    path: &Path,
    metadata: &Metadata,
    modified: SystemTime,
    now: DateTime<Utc>,
) -> io::Result<CachedTurn> {
    let mut file = File::open(path)?;
    let length = metadata.len();
    let offset = length.saturating_sub(TAIL_BYTES);
    file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
    let mut bytes = Vec::new();
    file.take(TAIL_BYTES + 1).read_to_end(&mut bytes)?;
    let mut turn = Turn::default();
    for row in bytes
        .split_inclusive(|&byte| byte == b'\n')
        .skip(usize::from(offset > 0))
    {
        if row.last() == Some(&b'\n') {
            turn.observe(row, now);
        }
    }
    Ok(CachedTurn {
        modified,
        length,
        turn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::io::Write;

    #[test]
    fn waiting_requires_an_unanswered_request_in_the_current_turn() {
        let now = Utc::now();
        let mut turn = Turn::default();
        let mut row = |payload| {
            turn.observe(
                json!({"timestamp": now, "type": "response_item", "payload": payload})
                    .to_string()
                    .as_bytes(),
                now,
            );
            turn.state(now)
        };
        assert_eq!(row(json!({"type":"task_started"})), State::Running);
        assert_eq!(
            row(
                json!({"type":"function_call","name":"request_user_input","call_id":"generated-q"})
            ),
            State::Waiting
        );
        assert_eq!(
            row(json!({"type":"function_call_output","call_id":"generated-other"})),
            State::Waiting
        );
        assert_eq!(
            row(json!({"type":"function_call_output","call_id":"generated-q"})),
            State::Running
        );
        assert_eq!(row(json!({"type":"turn_aborted"})), State::Idle);
        assert_eq!(row(json!({"type":"task_started"})), State::Running);
        assert_eq!(
            turn.state(now + ACTIVE_WINDOW + TimeDelta::seconds(1)),
            State::Idle
        );
    }

    #[test]
    fn observing_a_rollout_expires_and_drops_removed_sources() {
        let home = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let day = now.with_timezone(&Local).format("%Y/%m/%d");
        let root = home.path().join("sessions").join(day.to_string());
        fs::create_dir_all(&root).unwrap();
        let rollout = root.join("rollout-generated.jsonl");
        let mut file = File::create(&rollout).unwrap();
        writeln!(
            file,
            "{}",
            json!({"timestamp": now, "type": "event_msg", "payload": {"type":"task_started"}})
        )
        .unwrap();
        drop(file);
        let mut activity = CodexActivity::new(home.path());
        assert_eq!(activity.scan(now).running, 1);
        assert_eq!(activity.scan(now).waiting, 0);
        assert!(
            !activity
                .scan(now + ACTIVE_WINDOW + TimeDelta::seconds(1))
                .active()
        );
        fs::remove_file(rollout).unwrap();
        assert!(!activity.scan(now).active());
    }

    #[test]
    fn a_large_completion_written_during_a_scan_is_rechecked_without_file_changes() {
        let home = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let completion = now + TimeDelta::milliseconds(1);
        let day = now.with_timezone(&Local).format("%Y/%m/%d");
        let folder = home.path().join("sessions").join(day.to_string());
        fs::create_dir_all(&folder).unwrap();
        let mut file = File::create(folder.join("rollout-late-completion.jsonl")).unwrap();
        writeln!(
            file,
            "{}",
            json!({"timestamp": now, "type": "event_msg", "payload": {"type":"task_started"}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({
                "timestamp": completion,
                "type": "event_msg",
                "payload": {"type":"task_complete", "last_agent_message": "x".repeat(17_000)}
            })
        )
        .unwrap();
        drop(file);
        let mut activity = CodexActivity::new(home.path());
        assert_eq!(activity.scan(now).running, 1);
        assert!(!activity.scan(now + TimeDelta::seconds(2)).active());
    }
}
