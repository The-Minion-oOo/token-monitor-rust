use chrono::{Local, NaiveDate};
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecursiveMode, Watcher};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_millis(1500);
const MAX_DEBOUNCE: Duration = Duration::from_secs(5);
const RECONCILE: Duration = Duration::from_secs(300);
const CLOCK_CHECK: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(10);
const SCAN_TIMEOUT: Duration = Duration::from_secs(30);
const REPORT_LIMIT: u64 = 24 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Codex,
    Claude,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
        }
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write + self.reasoning
    }

    fn add(&mut self, other: Self) -> Result<(), &'static str> {
        self.total()
            .checked_add(other.total())
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.reasoning += other.reasoning;
        Ok(())
    }
}

#[derive(Debug)]
pub struct Session {
    pub tool: Tool,
    pub id: String,
    pub last_active_ms: Option<i64>,
    pub tokens: Tokens,
    pub models: BTreeMap<String, Tokens>,
}

#[derive(Debug)]
pub struct Snapshot {
    pub day: NaiveDate,
    pub total: u64,
    pub tools: BTreeMap<Tool, Tokens>,
    pub sessions: Vec<Session>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    group_by: String,
    entries: Vec<ReportEntry>,
    #[serde(default)]
    sessions: Vec<SessionTime>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReportEntry {
    client: Tool,
    session_id: Option<String>,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    #[serde(default)]
    reasoning: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionTime {
    client: Tool,
    session_id: String,
    last_active_ms: Option<i64>,
}

fn parse_report(bytes: &[u8], day: NaiveDate) -> Result<Snapshot, &'static str> {
    let report: Report =
        serde_json::from_slice(bytes).map_err(|_| "The scanner returned an unreadable report.")?;
    if report.group_by != "client,session,model" {
        return Err("The scanner did not return session usage.");
    }
    let times: BTreeMap<_, _> = report
        .sessions
        .into_iter()
        .map(|time| ((time.client, time.session_id), time.last_active_ms))
        .collect();
    let mut by_session = BTreeMap::new();
    let mut tools: BTreeMap<Tool, Tokens> = BTreeMap::new();
    let mut total = 0_u64;
    for row in report.entries {
        // In the pinned report, Codex emits reasoning separately from output.
        let counts = [
            row.input,
            row.output,
            row.cache_read,
            row.cache_write,
            if row.client == Tool::Codex {
                row.reasoning
            } else {
                0
            },
        ];
        total = counts
            .into_iter()
            .try_fold(total, u64::checked_add)
            .ok_or("The scanner returned a token total beyond the supported range.")?;
        let [input, output, cache_read, cache_write, reasoning] = counts;
        let tokens = Tokens {
            input,
            output,
            cache_read,
            cache_write,
            reasoning,
        };
        tools.entry(row.client).or_default().add(tokens)?;
        if let Some(id) = row.session_id.filter(|id| !id.is_empty()) {
            let key = (row.client, id);
            let session = by_session.entry(key.clone()).or_insert_with(|| Session {
                tool: row.client,
                id: key.1.clone(),
                last_active_ms: times.get(&key).copied().flatten(),
                tokens: Tokens::default(),
                models: BTreeMap::new(),
            });
            session.tokens.add(tokens)?;
            session.models.entry(row.model).or_default().add(tokens)?;
        }
    }
    let mut sessions: Vec<_> = by_session.into_values().collect();
    sessions.sort_by_key(|session| std::cmp::Reverse(session.last_active_ms));
    Ok(Snapshot {
        day,
        total,
        tools,
        sessions,
    })
}

pub struct Config {
    pub scanner: PathBuf,
    pub cache: PathBuf,
    pub codex_home: PathBuf,
    pub claude_home: PathBuf,
}

impl Config {
    fn roots(&self) -> [PathBuf; 4] {
        [
            self.codex_home.join("sessions"),
            self.codex_home.join("archived_sessions"),
            self.claude_home.join("projects"),
            self.claude_home.join("transcripts"),
        ]
    }
}

fn scan(config: &Config, day: NaiveDate, stopping: &AtomicBool) -> Result<Snapshot, &'static str> {
    let zone =
        iana_time_zone::get_timezone().map_err(|_| "Could not determine the local time zone.")?;
    let date = day.to_string();
    let mut child = Command::new(&config.scanner)
        .args([
            "--offline",
            "--bucket-timezone",
            &zone,
            "--json",
            "--client",
            "codex,claude",
            "--group-by",
            "client,session,model",
            "--since",
            &date,
            "--until",
            &date,
            "--no-spinner",
        ])
        .env("CODEX_HOME", &config.codex_home)
        .env("CLAUDE_CONFIG_DIR", &config.claude_home)
        .env("TOKSCALE_CONFIG_DIR", &config.cache)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "Could not start Tokscale. Check the scanner path.")?;
    let stdout = child.stdout.take().expect("scanner output is piped");
    let read_report = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(REPORT_LIMIT + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    let result = loop {
        if stopping.load(Ordering::Relaxed) || start.elapsed() >= SCAN_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            break Err("The scanner stopped before returning a report.");
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(_)) => break Err("The scanner could not finish this report."),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err("Could not read the scanner status.");
            }
        }
    };
    let bytes = read_report.join();
    result?;
    let bytes = bytes
        .ok()
        .and_then(Result::ok)
        .ok_or("Could not read the scanner output.")?;
    if bytes.len() as u64 > REPORT_LIMIT {
        return Err("The scanner report is too large for this prototype.");
    }
    parse_report(&bytes, day)
}

enum Request {
    Refresh,
    Changed,
    Stop,
}

pub enum Update {
    Data(Snapshot),
    Error(&'static str),
}

pub struct Collector {
    requests: Sender<Request>,
    pub updates: Receiver<Update>,
    stopping: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Collector {
    pub fn start(config: Config, wake: impl Fn() + Send + 'static) -> Self {
        let (requests, incoming) = mpsc::channel();
        let (publish, updates) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stopping);
        let forward = requests.clone();
        let worker = thread::spawn(move || {
            let pending = Arc::new(AtomicBool::new(false));
            let pending_event = Arc::clone(&pending);
            let reset = Arc::new(AtomicBool::new(false));
            let reset_event = Arc::clone(&reset);
            let roots = config.roots();
            let event_roots = roots.clone();
            let mut watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    let relevant = match event {
                        Ok(event) => {
                            let topology = matches!(
                                event.kind,
                                EventKind::Create(CreateKind::Folder | CreateKind::Any)
                                    | EventKind::Remove(RemoveKind::Folder | RemoveKind::Any)
                                    | EventKind::Modify(ModifyKind::Name(_))
                            ) && event
                                .paths
                                .iter()
                                .any(|path| event_roots.iter().any(|root| root.starts_with(path)));
                            if topology {
                                reset_event.store(true, Ordering::Relaxed);
                            }
                            !matches!(event.kind, EventKind::Access(_))
                                && (event.paths.is_empty()
                                    || event.paths.iter().any(|path| {
                                        event_roots.iter().any(|root| {
                                            path.starts_with(root) || root.starts_with(path)
                                        })
                                    }))
                        }
                        Err(_) => {
                            reset_event.store(true, Ordering::Relaxed);
                            true
                        }
                    };
                    if relevant && !pending_event.swap(true, Ordering::Relaxed) {
                        let _ = forward.send(Request::Changed);
                    }
                })
                .ok();
            let mut watched = BTreeMap::new();
            let mut day = Local::now().date_naive();
            let mut deadline = Instant::now();
            let mut event_limit = None;
            while !stop_worker.load(Ordering::Relaxed) {
                let now = Instant::now();
                if now >= deadline || day != Local::now().date_naive() {
                    day = Local::now().date_naive();
                    if let Some(watcher) = watcher.as_mut() {
                        update_watches(
                            watcher,
                            &roots,
                            &mut watched,
                            reset.swap(false, Ordering::Relaxed),
                        );
                    }
                    let update = scan(&config, day, &stop_worker);
                    if stop_worker.load(Ordering::Relaxed) {
                        break;
                    }
                    if day != Local::now().date_naive() {
                        continue;
                    }
                    let delay = if update.is_ok() { RECONCILE } else { RETRY };
                    let update = match update {
                        Ok(snapshot) => Update::Data(snapshot),
                        Err(message) => Update::Error(message),
                    };
                    if publish.send(update).is_err() {
                        break;
                    }
                    wake();
                    deadline = Instant::now() + delay;
                    event_limit = None;
                }
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(CLOCK_CHECK);
                match incoming.recv_timeout(wait) {
                    Ok(Request::Refresh) => deadline = Instant::now(),
                    Ok(Request::Changed) => {
                        pending.store(false, Ordering::Relaxed);
                        let now = Instant::now();
                        let limit = *event_limit.get_or_insert(now + MAX_DEBOUNCE);
                        deadline = (now + DEBOUNCE).min(limit);
                    }
                    Ok(Request::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => (),
                }
            }
        });
        Self {
            requests,
            updates,
            stopping,
            worker: Some(worker),
        }
    }

    pub fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
    }
}

fn update_watches(
    watcher: &mut notify::RecommendedWatcher,
    roots: &[PathBuf],
    watched: &mut BTreeMap<PathBuf, RecursiveMode>,
    reset: bool,
) {
    let mut desired = BTreeMap::new();
    for root in roots {
        if let Some(parent) = root.ancestors().skip(1).find(|parent| parent.is_dir()) {
            desired
                .entry(parent.to_path_buf())
                .or_insert(RecursiveMode::NonRecursive);
        }
        if root.is_dir() {
            desired.insert(root.clone(), RecursiveMode::Recursive);
        }
    }
    watched.retain(|path, mode| {
        if !reset && desired.get(path) == Some(mode) {
            return true;
        }
        let _ = watcher.unwatch(path);
        false
    });
    for (path, mode) in desired {
        if let std::collections::btree_map::Entry::Vacant(entry) = watched.entry(path)
            && watcher.watch(entry.key(), mode).is_ok()
        {
            entry.insert(mode);
        }
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Relaxed);
        let _ = self.requests.send(Request::Stop);
        if let Some(thread) = self.worker.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_model_rows_without_double_counting_reasoning() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 11).unwrap();
        let data = br#"{
          "groupBy":"client,session,model",
          "entries":[
            {"client":"claude","sessionId":"same","model":"a","input":150,"output":60,"cacheRead":0,"cacheWrite":10,"reasoning":7},
            {"client":"codex","sessionId":"same","model":"b","input":90,"output":30,"cacheRead":10,"cacheWrite":0,"reasoning":10},
            {"client":"codex","sessionId":"same","model":"c","input":2,"output":1,"cacheRead":3,"cacheWrite":0,"reasoning":0}
          ],
          "sessions":[{"client":"codex","sessionId":"same","lastActiveMs":42}]
        }"#;
        let usage = parse_report(data, day).unwrap();
        assert_eq!(usage.total, 366);
        assert_eq!(usage.sessions.len(), 2);
        assert_eq!(usage.sessions[0].tool, Tool::Codex);
        assert_eq!(usage.sessions[0].models.len(), 2);
        assert_eq!(usage.sessions[0].tokens.total(), 146);
    }
}
