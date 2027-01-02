#[cfg(any(desktop, test))]
use chrono::Local;
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;
#[cfg(any(target_os = "macos", test))]
use serde::Serialize;
use serde_json::Value;
#[cfg(any(target_os = "macos", test))]
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs::File;
#[cfg(any(desktop, test))]
use std::fs::Metadata;
use std::io::{self, Read, Seek, SeekFrom};
#[cfg(any(desktop, test))]
use std::path::{Path, PathBuf};
#[cfg(any(desktop, test))]
use std::time::SystemTime;

const ACTIVE_WINDOW: TimeDelta = TimeDelta::minutes(10);
#[cfg(any(desktop, test))]
const MAX_ENTRIES_PER_DAY: usize = 2048;
#[cfg(any(desktop, test))]
const MAX_ROLLOUTS: usize = 24;
/// How often the older day folders are searched for a resumed session.
#[cfg(any(target_os = "macos", test))]
const RESUMED_CHECK: TimeDelta = TimeDelta::seconds(30);
const TAIL_BYTES: u64 = 1024 * 1024;
#[cfg(desktop)]
const LAST_LINES: u64 = 64 * 1024;
const MAX_PENDING: usize = 32;

#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub(crate) struct Activity {
    pub(crate) running: u8,
    pub(crate) waiting: u8,
}

#[cfg(any(target_os = "macos", test))]
impl Activity {
    pub(crate) fn active(self) -> bool {
        self.running != 0 || self.waiting != 0
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum State {
    #[default]
    Idle,
    Running,
    Waiting,
}

/// The model and reasoning effort a session's own replies last used.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Setup {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Setup {
    #[cfg(desktop)]
    pub(crate) fn or(mut self, older: &Self) -> Self {
        self.model = self.model.or_else(|| older.model.clone());
        self.effort = self.effort.or_else(|| older.effort.clone());
        self
    }
}

pub(crate) fn effort(value: &str) -> Option<String> {
    let value = value.trim();
    let named = value.len() <= 32
        && value.starts_with(|ch: char| ch.is_ascii_alphabetic())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte));
    (named && !value.eq_ignore_ascii_case("unknown")).then(|| value.to_owned())
}

/// How much of its context window a session's last request filled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Context {
    pub(crate) tokens: u64,
    pub(crate) window: u64,
}

impl Context {
    pub(crate) fn new(tokens: u64, window: u64) -> Option<Self> {
        (tokens > 0 && window > 0).then_some(Self { tokens, window })
    }

    pub(crate) fn percent_left(self) -> u8 {
        let left = self.window.saturating_sub(self.tokens);
        (left as f64 / self.window as f64 * 100.0).round() as u8
    }
}

/// What the end of a transcript says about its session.
#[cfg(desktop)]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Live {
    pub(crate) state: State,
    /// The last turn ended, rather than the transcript saying nothing.
    pub(crate) finished: bool,
    /// A subagent still works in the background.
    pub(crate) subagent: bool,
    pub(crate) context: Option<Context>,
    pub(crate) cache: Option<PromptCache>,
    pub(crate) setup: Setup,
}

/// How long the session's next request can reuse what Claude read for the last one.
#[cfg_attr(not(desktop), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PromptCache {
    pub(crate) used_ms: i64,
    pub(crate) seconds: i64,
}

#[cfg(desktop)]
impl PromptCache {
    pub(crate) fn ends_ms(self) -> i64 {
        self.used_ms.saturating_add(self.seconds * 1000)
    }
}

/// A transcript's reading, kept until the file changes.
#[cfg(desktop)]
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    stamp: (Option<std::time::SystemTime>, u64),
    /// When the last line that says it was written, in milliseconds.
    pub(crate) written_ms: Option<i64>,
    recheck_at: Option<DateTime<Utc>>,
    pub(crate) live: Live,
}

#[derive(Default)]
struct Turn {
    context: Option<Context>,
    setup: Setup,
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
        let payload = |name: &str| {
            serde_json::from_slice::<Value>(row)
                .map_or(Value::Null, |mut row| row["payload"][name].take())
        };
        if entry.kind == Some("turn_context") {
            let named = match payload("effort") {
                Value::Null => payload("reasoning_effort"),
                named => named,
            };
            self.setup = Setup {
                model: payload("model").as_str().map(str::to_owned),
                effort: named.as_str().and_then(effort),
            };
        }
        if let Some(payload_kind) = entry.payload.as_ref().and_then(|payload| payload.kind)
            && payload_kind == "token_count"
        {
            let info = payload("info");
            let tokens = info["last_token_usage"]["total_tokens"].as_u64();
            let window = info["model_context_window"].as_u64();
            let context = tokens
                .zip(window)
                .and_then(|(tokens, window)| Context::new(tokens, window));
            self.context = context.or(self.context);
        }
        if let Some(payload) = entry.payload {
            match payload.kind {
                Some("task_started") => {
                    self.setup.effort = None;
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

#[cfg(any(target_os = "macos", test))]
struct CachedTurn {
    modified: SystemTime,
    length: u64,
    turn: Turn,
}

#[cfg(any(target_os = "macos", test))]
pub(crate) struct CodexActivity {
    sessions: PathBuf,
    turns: BTreeMap<PathBuf, CachedTurn>,
    /// Codex keeps writing a resumed session to the file in its first day's folder.
    resumed: Vec<PathBuf>,
    resumed_at: Option<DateTime<Utc>>,
}

#[cfg(any(target_os = "macos", test))]
impl CodexActivity {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            sessions: home.join("sessions"),
            turns: BTreeMap::new(),
            resumed: Vec::new(),
            resumed_at: None,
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
        let recent = recent_days(&root, now);
        if self
            .resumed_at
            .is_none_or(|at| at > now || now - at >= RESUMED_CHECK)
        {
            self.resumed_at = Some(now);
            self.resumed = subfolders(&root)
                .flat_map(|year| subfolders(&year))
                .flat_map(|month| subfolders(&month))
                .filter(|day| !recent.contains(day))
                .flat_map(|day| active_rollouts(&day, now))
                .map(|(_, path, _)| path)
                .collect();
        }
        let mut candidates: Vec<_> = recent
            .iter()
            .filter_map(|folder| folder.canonicalize().ok())
            .filter(|folder| folder.starts_with(&root))
            .flat_map(|folder| active_rollouts(&folder, now))
            .collect();
        candidates.extend(self.resumed.iter().filter_map(|path| {
            let metadata = path.symlink_metadata().ok()?;
            Some((active_since(&metadata, now)?, path.clone(), metadata))
        }));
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

#[cfg(any(target_os = "macos", test))]
fn subfolders(path: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    path.read_dir()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
}

/// The last write to a file, if it is recent enough for a running session.
#[cfg(any(desktop, test))]
fn active_since(metadata: &Metadata, now: DateTime<Utc>) -> Option<SystemTime> {
    metadata.modified().ok().filter(|&modified| {
        metadata.is_file() && now - DateTime::<Utc>::from(modified) <= ACTIVE_WINDOW
    })
}

#[cfg(any(desktop, test))]
/// The folders where Codex starts a session today or started one yesterday.
fn recent_days(sessions: &Path, now: DateTime<Utc>) -> [PathBuf; 2] {
    let today = now.with_timezone(&Local).date_naive();
    [today, today.pred_opt().unwrap_or(today)]
        .map(|day| sessions.join(day.format("%Y/%m/%d").to_string()))
}

/// The names of the Codex logs from today and yesterday that were just written, the newest first.
#[cfg(desktop)]
pub(crate) fn recent_rollouts(sessions: &Path, now: DateTime<Utc>) -> Vec<String> {
    let mut logs: Vec<_> = recent_days(sessions, now)
        .iter()
        .flat_map(|day| active_rollouts(day, now))
        .filter_map(|(written, path, _)| Some((written, path.file_stem()?.to_str()?.to_owned())))
        .collect();
    logs.sort_unstable_by(|a, b| b.cmp(a));
    logs.truncate(MAX_ROLLOUTS);
    logs.into_iter().map(|(_, name)| name).collect()
}

#[cfg(any(desktop, test))]
fn active_rollouts(
    folder: &Path,
    now: DateTime<Utc>,
) -> impl Iterator<Item = (SystemTime, PathBuf, Metadata)> + use<> {
    folder
        .read_dir()
        .into_iter()
        .flat_map(|entries| entries.take(MAX_ENTRIES_PER_DAY))
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
        })
        .filter_map(move |entry| {
            let metadata = entry.metadata().ok()?;
            Some((active_since(&metadata, now)?, entry.path(), metadata))
        })
}

#[cfg(any(target_os = "macos", test))]
fn read_turn(
    path: &Path,
    metadata: &Metadata,
    modified: SystemTime,
    now: DateTime<Utc>,
) -> io::Result<CachedTurn> {
    let file = File::open(path)?;
    let length = metadata.len();
    Ok(CachedTurn {
        modified,
        length,
        turn: read_codex_tail(file, length, now)?,
    })
}

fn read_codex_tail(file: File, len: u64, now: DateTime<Utc>) -> io::Result<Turn> {
    let (bytes, partial) = read_tail(file, len)?;
    let mut turn = Turn::default();
    for row in complete_lines(&bytes, partial) {
        turn.observe(row, now);
    }
    Ok(turn)
}

pub(crate) fn read_tail(file: File, len: u64) -> io::Result<(Vec<u8>, bool)> {
    read_end(file, len, TAIL_BYTES)
}

fn read_end(mut file: File, len: u64, most: u64) -> io::Result<(Vec<u8>, bool)> {
    let offset = len.saturating_sub(most);
    file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    Ok((bytes, offset > 0))
}

/// The time of the last line that has one. The scanner only knows when the last reply began.
#[cfg(desktop)]
pub(crate) fn last_time(file: File, len: u64) -> Option<i64> {
    let (bytes, partial) = read_end(file, len, LAST_LINES).ok()?;
    let lines: Vec<_> = complete_lines(&bytes, partial).collect();
    lines.into_iter().rev().find_map(|line| {
        let entry: Value = serde_json::from_slice(line).ok()?;
        let time = &entry["timestamp"];
        let text = time.as_str().and_then(|text| text.parse().ok());
        text.map(|at: DateTime<Utc>| at.timestamp_millis())
            .or_else(|| time.as_i64())
    })
}

pub(crate) fn complete_lines(bytes: &[u8], partial: bool) -> impl Iterator<Item = &[u8]> {
    bytes
        .split_inclusive(|&byte| byte == b'\n')
        .skip(usize::from(partial))
        .filter(|line| line.last() == Some(&b'\n'))
}

#[cfg(desktop)]
pub(crate) fn read_live(
    file: File,
    tool: crate::usage::Tool,
    now: DateTime<Utc>,
    previous: Option<&Reading>,
) -> io::Result<Reading> {
    let meta = file.metadata()?;
    let stamp = (meta.modified().ok(), meta.len());
    if let Some(reading) = previous.filter(|reading| {
        reading.stamp == stamp && reading.recheck_at.is_none_or(|recheck| recheck > now)
    }) {
        return Ok(reading.clone());
    }
    let written_ms = file
        .try_clone()
        .ok()
        .and_then(|file| last_time(file, stamp.1))
        .or_else(|| Some(DateTime::<Utc>::from(stamp.0?).timestamp_millis()));
    let mut recheck_at = None;
    let live = match tool {
        crate::usage::Tool::Codex => {
            let turn = read_codex_tail(file, stamp.1, now)?;
            recheck_at = turn.recheck_at;
            Live {
                state: turn.state(now),
                finished: turn.ended,
                subagent: false,
                context: turn.context,
                cache: None,
                setup: turn.setup,
            }
        }
        crate::usage::Tool::Claude => {
            let (bytes, partial) = read_tail(file, stamp.1)?;
            let mut live = claude_live(complete_lines(&bytes, partial));
            // A long tool result can fill the whole tail here too.
            if partial && live.state == State::Idle && !live.finished {
                live.state = State::Running;
            }
            live
        }
        tool if tool.is_buddy() => {
            let (bytes, partial) = read_tail(file, stamp.1)?;
            let state = crate::transcripts::buddy::state(complete_lines(&bytes, partial));
            Live {
                // A long tool result can fill the whole tail, so a recent session runs until
                // its transcript says otherwise.
                state: state.unwrap_or(State::Running),
                finished: state == Some(State::Idle),
                ..Live::default()
            }
        }
        _ => Live::default(),
    };
    Ok(Reading {
        stamp,
        written_ms,
        recheck_at,
        live,
    })
}

/// The window Claude Code assumes for a model, which the transcript doesn't record.
#[cfg(desktop)]
fn claude_window(model: &str) -> u64 {
    const NATIVE: [&str; 11] = [
        "opus-5",
        "opus-4-7",
        "opus-4-8",
        "sonnet-5",
        "fable-5",
        "fable-5-1",
        "fable-5.1",
        "mythos-5",
        "mythos-5-1",
        "mythos-5.1",
        "mythos-preview",
    ];
    const REGIONS: [&str; 7] = ["", "global.", "us.", "eu.", "apac.", "au.", "jp."];
    let model = model.to_lowercase();
    let ends = |rest: &str| rest.is_empty() || rest.starts_with(['-', '@', ':', '[']);
    let native = model.strip_prefix("claude-").is_some_and(|name| {
        NATIVE
            .iter()
            .any(|known| name.strip_prefix(known).is_some_and(ends))
    });
    let provider = model
        .split_once("anthropic.claude-sonnet-5")
        .is_some_and(|(region, rest)| REGIONS.contains(&region) && ends(rest));
    if model.is_empty() {
        0
    } else if native || provider || model.contains("[1m]") {
        1_000_000
    } else {
        200_000
    }
}

#[cfg(desktop)]
impl Live {
    /// Reads the settings and usage of one Claude reply.
    fn observe_reply(&mut self, entry: &Value, last_message: &mut String) {
        if entry["isApiErrorMessage"].as_bool() == Some(true) {
            return;
        }
        let setup = claude_setup(entry);
        self.setup.model = setup.model.or(self.setup.model.take());
        let message = &entry["message"];
        let answered = message["stop_reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty());
        if answered || entry.get("effort").is_some() || !entry["perTurnEffort"].is_null() {
            self.setup.effort = setup.effort;
        }
        // Usage rolls up every iteration of a request, and each one holds the context again.
        let usage = message["usage"]["iterations"]
            .as_array()
            .and_then(|all| {
                all.iter().rfind(|item| {
                    matches!(item["type"].as_str(), Some("message" | "fallback_message"))
                })
            })
            .unwrap_or(&message["usage"]);
        if !usage.is_object() {
            return;
        }
        let count = |name: &str| match usage.get(name) {
            None => Some(0),
            Some(count) => count.as_u64(),
        };
        let written = count("cache_creation_input_tokens");
        let read = count("cache_read_input_tokens");
        if let (Some(input), Some(written), Some(read)) =
            (usage["input_tokens"].as_u64(), written, read)
        {
            let window = claude_window(message["model"].as_str().unwrap_or_default());
            self.context = Context::new(input + written + read, window).or(self.context);
        }
        // One response can be saved several times. The first copy is nearest its real time.
        let id = message["id"].as_str().unwrap_or_default();
        let time = entry["timestamp"]
            .as_str()
            .and_then(|time| DateTime::parse_from_rfc3339(time).ok());
        if let Some(time) = time
            && (id.is_empty() || id != last_message)
        {
            id.clone_into(last_message);
            let used = |name: &str| usage["cache_creation"][name].as_u64().unwrap_or(0) > 0;
            let seconds = if written.zip(read).is_none_or(|counts| counts == (0, 0)) {
                None
            } else if used("ephemeral_5m_input_tokens") {
                Some(300)
            } else {
                used("ephemeral_1h_input_tokens").then_some(3600)
            };
            self.cache = seconds.map(|seconds| PromptCache {
                used_ms: time.timestamp_millis(),
                seconds,
            });
        }
    }
}

/// The settings one Claude reply recorded.
#[cfg(desktop)]
pub(crate) fn claude_setup(entry: &Value) -> Setup {
    let named = if entry["perTurnEffort"].is_null() {
        &entry["effort"]
    } else {
        &entry["perTurnEffort"]
    };
    Setup {
        model: entry["message"]["model"]
            .as_str()
            .filter(|model| !model.trim().is_empty() && *model != "<synthetic>")
            .map(str::to_owned),
        effort: named.as_str().and_then(effort),
    }
}

#[cfg(desktop)]
fn claude_live<'a>(rows: impl Iterator<Item = &'a [u8]>) -> Live {
    let mut live = Live::default();
    let mut last_message = String::new();
    let mut state = None;
    let mut local_caveat = false;
    for row in rows {
        let Ok(entry) = serde_json::from_slice::<Value>(row) else {
            continue;
        };
        if entry["isSidechain"].as_bool() == Some(true) {
            continue;
        }
        if entry["subtype"] == "compact_boundary"
            || entry["isCompactSummary"].as_bool() == Some(true)
        {
            live.context = None;
            live.cache = None;
            last_message.clear();
        }
        let content = &entry["message"]["content"];
        let meta = entry["isMeta"].as_bool() == Some(true);
        let was_local = local_caveat;
        let text = content
            .as_str()
            .or_else(|| {
                content
                    .as_array()
                    .and_then(|items| items.first()?.get("text")?.as_str())
            })
            .map(str::trim_start)
            .unwrap_or_default();
        match entry["type"].as_str() {
            Some("assistant") => {
                local_caveat = false;
                live.observe_reply(&entry, &mut last_message);
                if let Some(reason) = entry["message"]["stop_reason"]
                    .as_str()
                    .filter(|reason| !reason.is_empty())
                {
                    state = Some(if reason == "tool_use" {
                        State::Running
                    } else {
                        State::Idle
                    });
                } else if entry["message"]["role"] == "assistant"
                    && entry["message"]["usage"].is_object()
                {
                    state.get_or_insert(State::Running);
                }
            }
            Some("user") => {
                local_caveat = meta && text.starts_with("<local-command-caveat>");
                if meta || entry["isCompactSummary"].as_bool() == Some(true) {
                    continue;
                }
                if text.starts_with("[Request interrupted by user") {
                    state = Some(State::Idle);
                } else if !was_local
                    && !text.starts_with("<local-command-stdout>")
                    && !text.starts_with("<local-command-stderr>")
                {
                    let asked = content
                        .as_str()
                        .is_some_and(|value| !value.trim().is_empty())
                        || content.as_array().is_some_and(|items| {
                            !items.iter().any(|item| item["type"] == "tool_result")
                                && items.iter().any(|item| {
                                    matches!(item["type"].as_str(), Some("text" | "image"))
                                })
                        });
                    if asked {
                        live.setup.effort = None;
                        state = Some(State::Running);
                    }
                }
            }
            _ => {}
        }
    }
    live.finished = state == Some(State::Idle);
    live.state = state.unwrap_or_default();
    live
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::io::Write;

    #[cfg(desktop)]
    #[test]
    fn a_tool_result_as_long_as_the_tail_keeps_claude_running() {
        let folder = tempfile::tempdir().unwrap();
        let read = |last: &str| {
            let long = "x".repeat(TAIL_BYTES as usize);
            let path = folder.path().join("session.jsonl");
            fs::write(&path, format!("{{\"text\":\"{long}\"}}\n{last}\n")).unwrap();
            let file = File::open(&path).unwrap();
            read_live(file, crate::usage::Tool::Claude, Utc::now(), None)
                .unwrap()
                .live
                .state
        };
        assert_eq!(read(r#"{"type":"custom-title"}"#), State::Running);
        let stopped = r#"{"type":"user","message":{"content":"[Request interrupted by user]"}}"#;
        assert_eq!(read(stopped), State::Idle);
    }

    #[cfg(desktop)]
    #[test]
    fn claude_activity_requires_a_message_or_prompt() {
        let malformed = b"partial";
        let metadata = br#"{"type":"custom-title","customTitle":"Generated title"}"#;
        let sidechain =
            br#"{"type":"assistant","isSidechain":true,"message":{"role":"assistant","usage":{}}}"#;
        let live =
            br#"{"type":"assistant","message":{"role":"assistant","usage":{"input_tokens":10}}}"#;
        assert_eq!(claude_live(std::iter::empty()), Live::default());
        assert_eq!(
            claude_live([malformed.as_slice(), metadata, sidechain].into_iter()).state,
            State::Idle
        );
        assert_eq!(
            claude_live([live.as_slice()].into_iter()).state,
            State::Running
        );
    }

    #[cfg(desktop)]
    #[test]
    fn claude_completion_stays_ended_until_a_new_prompt() {
        let reply = br#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#;
        let partial = br#"{"type":"assistant","message":{"stop_reason":null}}"#;
        let prompt = br#"{"type":"user","message":{"content":"Generated prompt"}}"#;
        let sidechain =
            br#"{"type":"user","isSidechain":true,"message":{"content":"Generated prompt"}}"#;
        assert_eq!(
            claude_live([reply.as_slice(), partial, sidechain].into_iter()).state,
            State::Idle
        );
        assert_eq!(
            claude_live([reply.as_slice(), prompt, partial].into_iter()).state,
            State::Running
        );
    }

    #[test]
    fn context_colours_follow_the_rounded_share_that_is_left() {
        let left = |tokens| Context::new(tokens, 200_000).unwrap().percent_left();
        assert_eq!(left(139_000), 31);
        assert_eq!(left(139_100), 30);
        assert_eq!(left(179_100), 10);
        assert_eq!(left(250_000), 0);
        assert_eq!(Context::new(0, 200_000), None);
        assert_eq!(Context::new(10, 0), None);
    }

    #[test]
    fn codex_turns_carry_their_model_effort_and_context() {
        let now = Utc::now();
        let mut turn = Turn::default();
        let mut row = |kind: &str, payload| {
            turn.observe(
                json!({"timestamp": now, "type": kind, "payload": payload})
                    .to_string()
                    .as_bytes(),
                now,
            );
            (turn.setup.clone(), turn.context)
        };
        row(
            "turn_context",
            json!({"model":"gpt-5.5","effort":"high","summary":"auto"}),
        );
        let (setup, context) = row(
            "event_msg",
            json!({"type":"token_count","info":{
                "total_token_usage":{"total_tokens":900_000},
                "last_token_usage":{"total_tokens":64_000},
                "model_context_window":258_400}}),
        );
        assert_eq!(setup.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(setup.effort.as_deref(), Some("high"));
        assert_eq!(context, Context::new(64_000, 258_400));
        // A count without usage keeps the last known context.
        let (_, context) = row("event_msg", json!({"type":"token_count","info":null}));
        assert_eq!(context, Context::new(64_000, 258_400));
        let (setup, _) = row("event_msg", json!({"type":"task_started"}));
        assert_eq!(setup.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(setup.effort, None, "each turn chooses its own effort");
        let (setup, _) = row(
            "turn_context",
            json!({"model":"gpt-5.6","reasoning_effort":"low"}),
        );
        assert_eq!(setup.effort.as_deref(), Some("low"));
    }

    #[cfg(desktop)]
    #[test]
    fn claude_replies_carry_their_model_effort_context_and_cache() {
        let reply = |id: &str, time: &str, read: u64, extra: Value| {
            let mut entry = json!({
                "type":"assistant","timestamp":time,"effort":"high",
                "message":{"id":id,"model":"claude-opus-4-6","stop_reason":"end_turn","usage":{
                    "input_tokens":2_000,"cache_read_input_tokens":read,
                    "cache_creation_input_tokens":8_000,
                    "cache_creation":{"ephemeral_1h_input_tokens":8_000}}}});
            for (name, value) in extra.as_object().unwrap() {
                entry[name] = value.clone();
            }
            entry.to_string()
        };
        let read = |rows: &[String]| claude_live(rows.iter().map(String::as_bytes));
        let first = "2026-12-20T10:00:00Z";
        let hour = |time: &str| {
            let time = DateTime::parse_from_rfc3339(time).unwrap();
            Some(time.timestamp_millis() + 3_600_000)
        };
        let mut rows = vec![
            reply("m1", first, 90_000, json!({})),
            // The same response saved again must not restart its cache.
            reply("m1", "2026-12-20T10:05:00Z", 90_000, json!({})),
            reply("m2", "2026-12-20T10:09:00Z", 1, json!({"isSidechain":true})),
            reply(
                "m3",
                "2026-12-20T10:09:00Z",
                1,
                json!({"isApiErrorMessage":true}),
            ),
        ];
        let live = read(&rows);
        assert!(live.finished);
        assert_eq!(live.setup.model.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(live.setup.effort.as_deref(), Some("high"));
        assert_eq!(live.context, Context::new(100_000, 200_000));
        assert_eq!(live.cache.map(PromptCache::ends_ms), hour(first));
        // A row that is still being written changes nothing.
        let next = reply("m4", "2026-12-20T10:10:00Z", 1, json!({}));
        rows.push(next[..next.len() - 12].to_owned());
        assert_eq!(read(&rows), live);

        rows.push(reply(
            "m4",
            "2026-12-20T10:10:00Z",
            90_000,
            json!({"perTurnEffort":"max"}),
        ));
        let live = read(&rows);
        assert_eq!(live.setup.effort.as_deref(), Some("max"));
        assert_eq!(
            live.cache.map(PromptCache::ends_ms),
            hour("2026-12-20T10:10:00Z")
        );

        rows.push(json!({"type":"system","subtype":"compact_boundary"}).to_string());
        let live = read(&rows);
        assert_eq!((live.context, live.cache), (None, None));

        rows.push(json!({"type":"user","message":{"content":"Next prompt"}}).to_string());
        let live = read(&rows);
        assert!(!live.finished);
        assert_eq!(live.setup.effort, None);

        for (model, window) in [
            ("claude-opus-4-7", 1_000_000),
            ("claude-sonnet-5-20260901", 1_000_000),
            ("us.anthropic.claude-sonnet-5-v1:0", 1_000_000),
            ("claude-sonnet-4-5[1m]", 1_000_000),
            ("claude-opus-51", 200_000),
            ("claude-haiku-4-5", 200_000),
        ] {
            assert_eq!(claude_window(model), window, "{model}");
        }
    }

    #[cfg(desktop)]
    #[test]
    fn an_unchanged_transcript_is_read_once() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("generated.jsonl");
        let reply = |tokens: u64| {
            let usage = json!({"input_tokens":tokens});
            json!({"type":"assistant","message":{
                "model":"claude-haiku-4-5","stop_reason":"end_turn","usage":usage}})
            .to_string()
                + "\n"
        };
        fs::write(&path, reply(10_000)).unwrap();
        let now = Utc::now();
        let read = |previous: Option<&Reading>| {
            let file = File::open(&path).unwrap();
            read_live(file, crate::usage::Tool::Claude, now, previous).unwrap()
        };
        let mut reading = read(None);
        assert_eq!(reading.live.context, Context::new(10_000, 200_000));
        // A marked reading shows whether the file was parsed again.
        reading.live.context = Context::new(1, 2);
        assert_eq!(read(Some(&reading)).live.context, Context::new(1, 2));
        fs::write(&path, reply(10_000) + &reply(20_000)).unwrap();
        assert_eq!(
            read(Some(&reading)).live.context,
            Context::new(20_000, 200_000)
        );
    }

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
    fn a_session_resumed_from_an_older_day_counts_as_running() {
        let home = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let folder = home.path().join("sessions/2026/01/05");
        fs::create_dir_all(&folder).unwrap();
        let rollout = folder.join("rollout-resumed.jsonl");
        let write = |kind: &str, at: DateTime<Utc>| {
            let row = json!({"timestamp": at, "type": "event_msg", "payload": {"type": kind}});
            let mut file = File::options()
                .create(true)
                .append(true)
                .open(&rollout)
                .unwrap();
            writeln!(file, "{row}").unwrap();
        };
        write("task_complete", now - TimeDelta::days(3));
        let mut activity = CodexActivity::new(home.path());
        assert!(!activity.scan(now).active());
        write("task_started", now);
        assert_eq!(activity.scan(now + TimeDelta::seconds(2)).running, 1);
        // The next folder search is not due yet, but a known session is followed at every scan.
        write("task_complete", now + TimeDelta::seconds(3));
        assert!(!activity.scan(now + TimeDelta::seconds(4)).active());

        let mut later = CodexActivity::new(home.path());
        fs::rename(&rollout, home.path().join("away")).unwrap();
        assert!(!later.scan(now).active());
        fs::rename(home.path().join("away"), &rollout).unwrap();
        write("task_started", now + TimeDelta::seconds(5));
        assert!(!later.scan(now + TimeDelta::seconds(6)).active());
        assert_eq!(later.scan(now + RESUMED_CHECK).running, 1);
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
