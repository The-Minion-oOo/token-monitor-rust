//! Usage of the tasks that ChatGPT's Chat and Work tabs run on this computer, and of Codex's cloud
//! tasks that were started here. Codex leaves no session log of them, so their token counts can only be observed while they run. They are kept
//! as session logs in the app's own folder, which the scanner reads like those of Codex.

mod executors;
mod observer;
mod socket;

pub(super) use observer::Observer;

use super::wsl::RunningDistributions;
use super::{Config, Tool};
use crate::transcripts::{Sources, is_conversation_uuid, ordinary, transcript_id};
use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// The names of these logs, and with them the sessions, start with this. Codex's start with
/// "rollout-".
pub(crate) const PREFIX: &str = "work-";
/// A log that Codex's own log of the same task replaces. The scanner doesn't read it.
const REPLACED: &str = "replaced";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Choice {
    /// Collects the tasks that run on this computer.
    pub collect: bool,
    /// Collects the cloud tasks that were started on it.
    pub cloud: bool,
    /// Counts what was recorded, whether or not more is collected.
    pub show: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            collect: false,
            cloud: false,
            show: true,
        }
    }
}

fn folder(config: &Config) -> PathBuf {
    config.state_root().join("codex-work")
}

pub(super) fn logs(config: &Config) -> PathBuf {
    folder(config).join("sessions")
}

/// The task of a session that was recorded here.
pub(crate) fn thread(session: &str) -> Option<&str> {
    let id = session.strip_prefix(PREFIX)?;
    is_conversation_uuid(id).then_some(id)
}

/// The recorded sessions that count now.
pub(super) fn counted(config: &Config) -> BTreeSet<String> {
    if !config.codex_work.show {
        return BTreeSet::new();
    }
    let entries = fs::read_dir(logs(config)).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let name = entry.file_name();
            let session = name.to_str()?.strip_suffix(".jsonl")?;
            thread(session).map(|_| session.to_owned())
        })
        .collect()
}

/// What earlier walks through the folders of Codex's logs found.
#[derive(Default)]
pub(crate) struct Walk(Mutex<Walked>);

#[derive(Default)]
struct Walked {
    /// The recorded sessions it looked for.
    sessions: BTreeSet<String>,
    since: Option<Instant>,
    /// When each folder last changed, and the folders in it.
    folders: BTreeMap<PathBuf, (SystemTime, Vec<PathBuf>)>,
}

/// A file system that doesn't date its folders is read again after this.
const WALK_AGAIN: Duration = Duration::from_secs(10 * 60);
/// Some file systems count whole seconds, and FAT two of them.
const SAME_TIME: Duration = Duration::from_secs(3);

/// A task with a log of Codex's own counts from that log alone. Only folders that changed are
/// read, and a log that can't be renamed now is tried again before the next scan.
pub(super) fn leave_out_logged(config: &Config, running: &RunningDistributions) {
    let counted = counted(config);
    if counted.is_empty() {
        return;
    }
    let walk = &config.codex_work_walk.0;
    let mut walked = walk.lock().unwrap_or_else(|poison| poison.into_inner());
    if walked.sessions != counted || walked.since.is_none_or(|at| at.elapsed() >= WALK_AGAIN) {
        *walked = Walked {
            sessions: counted.clone(),
            since: Some(Instant::now()),
            folders: BTreeMap::new(),
        };
    }
    let own = logs(config);
    let mut folders: Vec<_> = config
        .roots()
        .filter(|(tool, root)| *tool == Tool::Codex && *root != own && running.reaches(root))
        .map(|(_, root)| (root, 0))
        .collect();
    while let Some((folder, depth)) = folders.pop() {
        let changed = fs::metadata(&folder).and_then(|meta| meta.modified()).ok();
        let known = walked.folders.get(&folder);
        let within = match known.filter(|(at, _)| Some(*at) == changed) {
            Some((_, within)) => within.clone(),
            None => {
                let (within, settled) = leave_out(&folder, &own, &counted);
                // Another file can still come at the same time on the folder's clock.
                let old = |at: &SystemTime| at.elapsed().is_ok_and(|age| age > SAME_TIME);
                if let Some(changed) = changed.filter(|at| settled && old(at)) {
                    walked.folders.insert(folder, (changed, within.clone()));
                }
                within
            }
        };
        if depth < 6 {
            folders.extend(within.into_iter().map(|folder| (folder, depth + 1)));
        }
    }
}

/// Leaves out the recorded tasks with a log in this folder. Returns the folders in it, and
/// whether every one of these tasks could be left out.
fn leave_out(folder: &Path, own: &Path, counted: &BTreeSet<String>) -> (Vec<PathBuf>, bool) {
    let (mut within, mut settled) = (Vec::new(), true);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !ordinary(&meta) {
            continue;
        }
        if meta.is_dir() {
            within.push(entry.path());
            continue;
        }
        let name = entry.file_name();
        let log = name.to_str().and_then(|name| name.split('.').next());
        if let Some(session) = log.map(|log| format!("{PREFIX}{}", transcript_id(Tool::Codex, log)))
            && counted.contains(&session)
        {
            let log = own.join(session);
            settled &= replace(&log).is_ok() || !log.with_extension("jsonl").exists();
        }
    }
    (within, settled)
}

fn replace(log: &Path) -> io::Result<()> {
    fs::rename(log.with_extension("jsonl"), log.with_extension(REPLACED))
}

#[derive(Deserialize, Serialize)]
struct Name {
    id: String,
    thread_name: String,
}

fn names(folder: &Path) -> BTreeMap<String, String> {
    let saved = fs::read_to_string(folder.join("names.jsonl")).unwrap_or_default();
    saved
        .lines()
        .filter_map(|line| serde_json::from_str::<Name>(line).ok())
        .map(|name| (name.id, name.thread_name))
        .collect()
}

/// Codex's own names come first.
pub(crate) fn add_titles(config: &Config, sources: &mut Sources) {
    let mut untitled = sources
        .iter_mut()
        .filter(|((tool, _), source)| *tool == Tool::Codex && source.title.is_none())
        .filter_map(|((_, id), source)| Some((thread(id)?, source)))
        .peekable();
    if untitled.peek().is_none() {
        return;
    }
    let names = names(&folder(config));
    for (id, source) in untitled {
        source.title = names.get(id).cloned();
    }
}

/// Input that no cache held, cache reads, cache writes, output, and the reasoning in that output.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct Usage([u64; 5]);

impl Usage {
    /// Reads the server's counts, whose input holds the cache and whose output holds the
    /// reasoning.
    fn read(value: &Value) -> Option<Self> {
        // Every number that JavaScript counts exactly.
        let count = |name| value[name].as_u64().filter(|&count| count < 1 << 53);
        let (input, output) = (count("inputTokens")?, count("outputTokens")?);
        let (cached, reasoning) = (count("cachedInputTokens")?, count("reasoningOutputTokens")?);
        let written = match &value["cacheWriteInputTokens"] {
            Value::Null => 0,
            _ => count("cacheWriteInputTokens")?,
        };
        let fresh = input.checked_sub(cached)?.checked_sub(written)?;
        let valid = reasoning <= output && count("totalTokens")? == input + output;
        valid.then_some(Self([fresh, cached, written, output, reasoning]))
    }

    fn total(&self) -> u64 {
        self.0[..4].iter().sum()
    }

    /// `None` when any count went down.
    fn since(&self, earlier: &Self) -> Option<Self> {
        let mut left = self.0;
        for (count, earlier) in left.iter_mut().zip(earlier.0) {
            *count = count.checked_sub(earlier)?;
        }
        Some(Self(left))
    }

    fn add(&mut self, other: &Self) {
        for (count, more) in self.0.iter_mut().zip(other.0) {
            *count = count.saturating_add(more);
        }
    }

    /// As Codex writes it. Its input holds the cache too.
    fn logged(&self) -> Value {
        let [fresh, cached, written, output, reasoning] = self.0;
        json!({
            "input_tokens": fresh + cached + written,
            "cached_input_tokens": cached,
            "cache_write_input_tokens": written,
            "output_tokens": output,
            "reasoning_output_tokens": reasoning,
            "total_tokens": self.total(),
        })
    }
}

/// A task that may be recorded.
#[derive(Clone, Debug, PartialEq)]
struct Task {
    id: String,
    model: String,
    name: String,
    folder: String,
    environment: String,
    originator: String,
}

/// One update of a task's token counts.
struct Reading {
    total: Usage,
    last: Usage,
    window: Option<u64>,
}

impl Reading {
    fn read(value: &Value) -> Option<Self> {
        let (total, last) = (Usage::read(&value["total"])?, Usage::read(&value["last"])?);
        total.since(&last)?;
        Some(Self {
            total,
            last,
            window: value["modelContextWindow"].as_u64(),
        })
    }
}

/// What a log holds.
#[derive(Default)]
struct Log {
    /// The server's count at the last update. Only what goes beyond it is new.
    seen: Option<Usage>,
    recorded: Usage,
    exists: bool,
    ended: bool,
}

impl Log {
    /// The last update tells everything about the ones before it.
    fn read(saved: &str) -> Self {
        let mut log = Self::default();
        let rows = saved.lines().rev();
        for row in rows.filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
            let payload = &row["payload"];
            log.ended |= payload["type"] == "task_complete";
            if payload["type"] == "token_count" {
                let count = |name: &str| Usage::deserialize(&payload[name]).ok();
                log.recorded = count("recorded").unwrap_or_default();
                log.seen = count("seen");
                break;
            }
        }
        log
    }
}

/// Writes the logs.
struct Ledger {
    folder: PathBuf,
    logs: BTreeMap<String, Log>,
    names: BTreeMap<String, String>,
}

impl Ledger {
    fn open(config: &Config) -> Self {
        let folder = folder(config);
        Self {
            logs: BTreeMap::new(),
            names: names(&folder),
            folder,
        }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.folder.join("sessions").join(format!("{PREFIX}{id}"))
    }

    /// `None` once Codex logs the task itself.
    fn log(&mut self, id: &str) -> io::Result<Option<&mut Log>> {
        let path = self.path(id);
        if path.with_extension(REPLACED).exists() {
            return Ok(None);
        }
        let file = path.with_extension("jsonl");
        let log = match self.logs.entry(id.to_owned()) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => unknown.insert(match fs::read_to_string(&file) {
                Ok(saved) => Log::read(&saved),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Log::default(),
                Err(error) => return Err(error),
            }),
        };
        log.exists = file.is_file();
        Ok(Some(log))
    }

    fn append(&self, id: &str, now: DateTime<Utc>, rows: &[(&str, Value)]) -> io::Result<()> {
        let now = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut text = String::new();
        for (kind, payload) in rows {
            text += &json!({"timestamp": now, "type": kind, "payload": payload}).to_string();
            text.push('\n');
        }
        // Codex's own log can have taken the place of this one meanwhile.
        let starts = rows
            .first()
            .is_some_and(|(kind, _)| *kind == "session_meta");
        append(&self.path(id).with_extension("jsonl"), &text, starts)
    }

    /// Records what is new in an update, and returns whether that was anything. The first update
    /// after subscribing can repeat an earlier one, so it only tells where counting starts.
    fn observe(
        &mut self,
        task: &Task,
        model: &str,
        reading: &Reading,
        first: bool,
        now: DateTime<Utc>,
    ) -> io::Result<bool> {
        let Some(log) = self.log(&task.id)? else {
            return Ok(false);
        };
        let mut usage = reading.last;
        if let Some(seen) = &log.seen {
            let Some(new) = reading.total.since(seen).filter(|new| new.total() > 0) else {
                return Ok(false);
            };
            // A server can report one request in parts, each with the whole request.
            if new.total() < usage.total() {
                if usage.since(&new).is_none() {
                    return Ok(false);
                }
                usage = new;
            }
        }
        if first || usage.total() == 0 {
            log.seen = Some(reading.total);
            return Ok(false);
        }
        let mut recorded = log.recorded;
        recorded.add(&usage);
        let mut rows = Vec::new();
        if !log.exists {
            rows.push((
                "session_meta",
                json!({"id": task.id, "cwd": task.folder, "originator": task.originator,
                    "source": "chatgpt", "model_provider": "openai"}),
            ));
        }
        if !log.exists || log.ended {
            rows.push(("event_msg", json!({"type": "task_started"})));
        }
        // The scanner dates usage by the row before it, so each update brings its own.
        rows.push(("turn_context", json!({"model": model, "cwd": task.folder})));
        rows.push((
            "event_msg",
            json!({"type": "token_count",
                "info": {"total_token_usage": recorded.logged(),
                    "last_token_usage": usage.logged(),
                    "model_context_window": reading.window},
                "recorded": recorded, "seen": reading.total}),
        ));
        self.append(&task.id, now, &rows)?;
        self.logs.insert(
            task.id.clone(),
            Log {
                seen: Some(reading.total),
                recorded,
                exists: true,
                ended: false,
            },
        );
        self.name(&task.id, &task.name)?;
        Ok(true)
    }

    fn end(&mut self, id: &str, now: DateTime<Utc>) -> io::Result<()> {
        if !self.logs.contains_key(id) {
            return Ok(());
        }
        if let Some(log) = self.log(id)?
            && log.exists
            && !std::mem::replace(&mut log.ended, true)
        {
            self.append(id, now, &[("event_msg", json!({"type": "task_complete"}))])?;
        }
        Ok(())
    }

    /// Keeps the name of a recorded task.
    fn name(&mut self, id: &str, name: &str) -> io::Result<()> {
        let name = name.trim();
        let recorded = self.logs.get(id).is_some_and(|log| log.exists);
        if name.is_empty() || !recorded || self.names.get(id).is_some_and(|known| known == name) {
            return Ok(());
        }
        self.names.insert(id.to_owned(), name.to_owned());
        let row = json!({"id": id, "thread_name": name});
        append(&self.folder.join("names.jsonl"), &format!("{row}\n"), true)
    }

    fn replaced(&mut self, id: &str) -> io::Result<()> {
        let path = self.path(id);
        if path.with_extension("jsonl").exists() {
            replace(&path)?;
        }
        self.logs.remove(id);
        Ok(())
    }
}

fn append(path: &Path, text: &str, create: bool) -> io::Result<()> {
    fs::create_dir_all(path.parent().expect("a file in the app's folder"))?;
    let mut file = File::options().append(true).create(create).open(path)?;
    file.write_all(text.as_bytes())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::transcripts::{SessionSource, TitleCache, read_turns};

    pub(in crate::usage) const TASK: &str = "01a2b3c4-0000-7000-8000-000000000001";

    fn task() -> Task {
        Task {
            id: TASK.into(),
            model: "gpt-generated".into(),
            name: "Generated task".into(),
            folder: "C:\\generated".into(),
            environment: "here".into(),
            originator: "codex_work_desktop".into(),
        }
    }

    fn reading(total: [u64; 5], last: [u64; 5]) -> Reading {
        Reading {
            total: Usage(total),
            last: Usage(last),
            window: Some(1000),
        }
    }

    fn at(minute: u32) -> DateTime<Utc> {
        let time = format!("2026-12-01T10:{minute:02}:00Z");
        DateTime::parse_from_rfc3339(&time).unwrap().to_utc()
    }

    /// A folder with one recorded task, and its session.
    fn recorded() -> (tempfile::TempDir, Config, String) {
        let temp = tempfile::tempdir().unwrap();
        let config = Config::fixture(temp.path());
        let session = record(&config, at(1));
        (temp, config, session)
    }

    /// Records 34 tokens of a task, and returns its session.
    pub(in crate::usage) fn record(config: &Config, now: DateTime<Utc>) -> String {
        let mut ledger = Ledger::open(config);
        let mut see = |reading, first| {
            let task = task();
            let seen = ledger.observe(&task, &task.model, &reading, first, now);
            seen.unwrap()
        };
        let start = reading([50, 10, 0, 20, 5], [10, 5, 0, 5, 1]);
        assert!(!see(start, true));
        let next = reading([60, 20, 4, 30, 9], [10, 10, 4, 10, 4]);
        assert!(see(next, false));
        format!("{PREFIX}{TASK}")
    }

    #[test]
    fn counts_that_contradict_each_other_are_not_read() {
        let counts = |input: u64, cached: u64, output: u64, reasoning: u64, total: u64| {
            Usage::read(&json!({"inputTokens": input, "cachedInputTokens": cached,
                "outputTokens": output, "reasoningOutputTokens": reasoning, "totalTokens": total}))
        };
        assert_eq!(counts(10, 4, 5, 2, 15), Some(Usage([6, 4, 0, 5, 2])));
        assert_eq!(counts(10, 11, 5, 2, 15), None);
        assert_eq!(counts(10, 4, 5, 6, 15), None);
        assert_eq!(counts(10, 4, 5, 2, 17), None);
        assert_eq!(Usage::read(&json!({"inputTokens": 1})), None);
    }

    #[test]
    fn a_recorded_task_is_read_like_a_session_of_codex() {
        let (_temp, config, session) = recorded();
        let extra = config.scan_path_env([]);
        assert_eq!(extra, format!("codex:{}", logs(&config).display()));
        let key = (Tool::Codex, session);
        let keys = [key.clone()].into_iter();
        let found = TitleCache::default().scan_home(&config, keys, &Default::default(), || false);
        let source: &SessionSource = &found.sources[&key];
        assert_eq!(source.title.as_deref(), Some("Generated task"));
        let transcript = source.transcript.as_ref().unwrap();
        let live = transcript.live(at(2), None).unwrap().live;
        assert_eq!(live.state, crate::session_activity::State::Running);
        assert_eq!(live.context.unwrap().tokens, 34);
        let turns = read_turns(transcript, || false).unwrap();
        assert_eq!(turns.total, 34);
        let attempt = crate::transcripts::Operation::AssistantAttempt;
        assert_eq!(turns.rows[0].operation, Some(attempt));
        assert_eq!(turns.groups[0].reply_count, 0);
        assert!(turns.groups[0].title.is_none());

        let mut ledger = Ledger::open(&config);
        let more = reading([70, 30, 4, 40, 10], [10, 10, 0, 10, 1]);
        assert!(
            ledger
                .observe(&task(), "gpt-generated", &more, false, at(3))
                .unwrap()
        );
        let turns = read_turns(transcript, || false).unwrap();
        assert_eq!(turns.total, 64);
        assert_eq!(turns.rows.len(), 2);
        assert!(turns.rows.iter().all(|row| row.operation == Some(attempt)));
        assert_eq!(turns.groups[0].reply_count, 0);
    }

    #[test]
    fn a_restart_goes_on_where_the_log_ends() {
        let (_temp, config, session) = recorded();
        let mut ledger = Ledger::open(&config);
        let task = task();
        let mut see = |reading, first| {
            let seen = ledger.observe(&task, "gpt-generated", &reading, first, at(3));
            seen.unwrap()
        };
        // An old count that the server repeats is no place to start from.
        let old = [50, 10, 0, 20, 5];
        assert!(!see(reading(old, [10, 5, 0, 5, 1]), true));
        assert!(!see(reading([60, 20, 4, 30, 9], [10, 10, 4, 10, 4]), false));
        assert!(see(reading([61, 20, 4, 32, 9], [1, 0, 0, 2, 0]), false));
        let saved = fs::read_to_string(logs(&config).join(session + ".jsonl")).unwrap();
        let last: Value = serde_json::from_str(saved.lines().last().unwrap()).unwrap();
        assert_eq!(
            last["payload"]["info"]["total_token_usage"]["total_tokens"],
            37
        );
        assert_eq!(saved.matches("session_meta").count(), 1);
    }

    // Elsewhere a file that is in use can be renamed.
    #[cfg(windows)]
    #[test]
    fn a_log_that_is_in_use_stops_no_scan() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_temp, config, session) = recorded();
        let running = RunningDistributions::default();
        let day = config.codex_home.join("sessions/2026/12/01");
        fs::create_dir_all(&day).unwrap();
        fs::write(
            day.join(format!("rollout-2026-12-01T10-00-00-{TASK}.jsonl")),
            "",
        )
        .unwrap();
        // Others may read and write the file, but not rename it.
        let log = logs(&config).join(session + ".jsonl");
        let held = File::options().read(true).share_mode(3).open(log).unwrap();
        leave_out_logged(&config, &running);
        assert_eq!(counted(&config).len(), 1);
        drop(held);
        leave_out_logged(&config, &running);
        assert!(counted(&config).is_empty());
    }

    #[test]
    fn only_folders_that_changed_are_read_again() {
        let (_temp, config, _) = recorded();
        let running = RunningDistributions::default();
        let day = config.codex_home.join("sessions/2026/12/01");
        fs::create_dir_all(&day).unwrap();
        let earlier = SystemTime::now() - Duration::from_secs(60);
        let date = |folder: &Path, at| {
            let mut options = File::options();
            options.read(true);
            // Windows only opens a folder with FILE_FLAG_BACKUP_SEMANTICS.
            #[cfg(windows)]
            std::os::windows::fs::OpenOptionsExt::custom_flags(options.write(true), 0x0200_0000);
            options.open(folder).unwrap().set_modified(at).unwrap();
        };
        let read = || {
            leave_out_logged(&config, &running);
            config.codex_work_walk.0.lock().unwrap().folders.len()
        };
        // These have just changed, so they are read again.
        assert_eq!(read(), 0);
        day.ancestors()
            .take(4)
            .for_each(|folder| date(folder, earlier));
        assert_eq!(read(), 4);
        let own = format!("rollout-2026-12-01T10-00-00-{TASK}.jsonl");
        fs::write(day.join(own), "").unwrap();
        // This folder looks unchanged, so what it holds is not looked at.
        date(&day, earlier);
        read();
        assert_eq!(counted(&config).len(), 1);
        date(&day, earlier + Duration::from_secs(9));
        read();
        assert!(counted(&config).is_empty());
    }

    #[test]
    fn the_end_of_a_task_does_not_bring_a_replaced_log_back() {
        let (_temp, config, session) = recorded();
        let mut ledger = Ledger::open(&config);
        let more = reading([90, 20, 4, 40, 9], [30, 0, 0, 10, 0]);
        ledger.observe(&task(), "gpt", &more, false, at(5)).unwrap();
        let log = logs(&config).join(session);
        replace(&log).unwrap();
        ledger.end(TASK, at(6)).unwrap();
        assert!(!log.with_extension("jsonl").exists());
    }

    #[test]
    fn a_hidden_task_or_one_that_codex_logs_itself_does_not_count() {
        let (_temp, mut config, session) = recorded();
        let running = RunningDistributions::default();
        leave_out_logged(&config, &running);
        assert_eq!(counted(&config), [session.clone()].into());
        config.codex_work.show = false;
        assert!(counted(&config).is_empty());
        assert_eq!(config.scan_path_env([]), "");
        config.codex_work.show = true;
        let day = config.codex_home.join("sessions/2026/12/01");
        fs::create_dir_all(&day).unwrap();
        fs::write(day.join("rollout-other.jsonl"), "").unwrap();
        leave_out_logged(&config, &running);
        assert_eq!(counted(&config).len(), 1);
        let own = format!("rollout-2026-12-01T10-00-00-{TASK}.jsonl");
        fs::write(day.join(own), "").unwrap();
        leave_out_logged(&config, &running);
        assert!(counted(&config).is_empty());
        // The recording stays, but nothing is added to it.
        assert!(logs(&config).join(session + ".replaced").is_file());
        let mut ledger = Ledger::open(&config);
        let more = reading([90, 20, 4, 40, 9], [30, 0, 0, 10, 0]);
        let task = task();
        assert!(!ledger.observe(&task, "gpt", &more, false, at(5)).unwrap());
        assert!(counted(&config).is_empty());
    }
}
