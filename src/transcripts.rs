mod antigravity;
pub(crate) mod buddy;
mod buddy_extension;
pub(crate) mod claude_desktop;
mod dsh;
mod opencode;
mod pi;
mod reasonix;
mod sqlite;
mod stores;
pub(crate) mod t3;

pub(crate) use crate::platform::ordinary;
use crate::platform::{is_at, open_ordinary, same_directory};
use crate::session_activity::{Context, Reading, Setup, claude_setup, effort, last_time};
use crate::usage::wsl::RunningDistributions;
use crate::usage::{Config, Session, Tokens, Tool, buddy_roots, codex_work, shared_model_label};
pub(crate) use antigravity::archive_fork_candidates;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, ReadDir};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const LINE_LIMIT: u64 = 16 * 1024 * 1024;
/// Far more replies than a session has. It keeps the memory bounded.
const TURN_LIMIT: usize = if cfg!(test) { 1_000 } else { 500_000 };
const TOO_LONG: &str = "This session is too long to show its replies.";

/// How much of a session is read. Its log can be of any length, since it is read line by line.
struct Room {
    deadline: Instant,
    full: Cell<bool>,
}

impl Room {
    fn new() -> Self {
        // A busy PC can take much longer for the long logs of a test.
        let seconds = if cfg!(test) { 600 } else { 20 };
        Self {
            deadline: Instant::now() + Duration::from_secs(seconds),
            full: Cell::new(false),
        }
    }

    /// Whether there is no room after this many replies.
    fn is_full(&self, replies: usize) -> bool {
        let full = replies >= TURN_LIMIT || Instant::now() >= self.deadline;
        self.full.set(self.full.get() || full);
        full
    }

    /// A part of a session would look like the whole one, so it isn't shown.
    fn check(&self) -> Result<(), &'static str> {
        if self.full.get() {
            Err(TOO_LONG)
        } else {
            Ok(())
        }
    }
}

/// What to tell about a log that could not be read to its end.
fn read_error(error: &io::Error, other: &'static str) -> &'static str {
    if error.kind() == io::ErrorKind::FileTooLarge {
        TOO_LONG
    } else {
        other
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Transcript {
    pub tool: Tool,
    pub(crate) path: PathBuf,
    root: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    backing: Backing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Backing {
    Jsonl,
    LiveClaudeJsonl,
    Dsh,
    Reasonix,
    OpenCode(DatabaseRevision),
    Antigravity(DatabaseRevision),
    BuddyExtension {
        trace: String,
        tokens: Tokens,
        last_active_ms: Option<i64>,
        message_revision: u64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct DatabaseRevision {
    session: String,
    tokens: Tokens,
    last_active_ms: Option<i64>,
    wal: Option<(Option<SystemTime>, u64)>,
}

impl Transcript {
    fn checked_path(&self) -> io::Result<PathBuf> {
        let path = self.path.canonicalize()?;
        if !path.starts_with(&self.root) || path != self.path {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(path)
    }

    fn refresh_stamp(&mut self) -> bool {
        let Ok(metadata) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        if !metadata.is_file() || !ordinary(&metadata) {
            return false;
        }
        self.modified = metadata.modified().ok();
        self.len = metadata.len();
        true
    }

    fn open(&self) -> io::Result<File> {
        let path = self.checked_path()?;
        let file = open_local(&path)?;
        if !matches!(self.backing, Backing::LiveClaudeJsonl) {
            return Ok(file);
        }
        if !is_at(&file, &path)? {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(file)
    }

    /// Whether a subagent of this Claude session still writes, after the session's own reply ended.
    pub(crate) fn subagent_works(&self) -> bool {
        let folder = self.path.with_extension("").join("subagents");
        let written = |path: &Path| {
            let meta = fs::symlink_metadata(path).ok()?;
            (meta.is_file() && ordinary(&meta)).then(|| meta.modified().ok())?
        };
        let local = fs::symlink_metadata(&folder).is_ok_and(|meta| ordinary(&meta));
        let (true, Some(ended)) = (local && self.tool == Tool::Claude, written(&self.path)) else {
            return false;
        };
        let Ok(entries) = fs::read_dir(folder) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if !path.extension().is_some_and(|ext| ext == "jsonl")
                || written(&path).is_none_or(|at| at <= ended)
            {
                return false;
            }
            // Without a readable note beside it, the newer transcript is the evidence.
            let note = File::open(path.with_extension("meta.json")).ok();
            let note = note.and_then(|file| serde_json::from_reader(file.take(256 * 1024)).ok());
            note.is_none_or(|note: Value| note["finished"] != true)
        })
    }

    /// What the end of the file says, reusing the previous reading until the file changes.
    pub(crate) fn live(
        &self,
        now: DateTime<Utc>,
        previous: Option<&Reading>,
    ) -> io::Result<Reading> {
        let archived = self.tool == Tool::Codex && self.root.ends_with("archived_sessions");
        if archived || has_extension(&self.path, "zst") {
            return Err(io::ErrorKind::Unsupported.into());
        }
        crate::session_activity::read_live(self.open()?, self.tool, now, previous)
    }
}

fn open_local(path: &Path) -> io::Result<File> {
    let file = open_ordinary(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || !ordinary(&meta) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionSource {
    pub title: Option<String>,
    pub transcript: Option<Transcript>,
    pub setup: Setup,
    /// Codex started this session itself to review another one.
    pub review: bool,
    /// The title is only the first prompt, for want of a better one.
    pub(crate) prompted: bool,
    /// The session that started it as a subagent, if the usage doesn't say it.
    pub(crate) parent: Option<String>,
    pub(crate) context: Option<Context>,
    /// Whether the last turn is over, for a tool that writes it down.
    pub(crate) ended: Option<bool>,
    /// The time of the last line of a log that names itself.
    pub(crate) last_ms: Option<i64>,
}

pub type Sources = BTreeMap<(Tool, String), SessionSource>;

pub struct Catalog {
    pub sources: Sources,
    pub more_titles: bool,
}

/// A log can be locked for a moment, for example by a virus scan or a backup. After this many
/// failed reads it waits for the next regular scan.
const READ_ATTEMPTS: u8 = 3;

#[derive(Default)]
struct ClaudeTitle {
    next: u64,
    done: bool,
    failures: u8,
    custom: Option<String>,
    generated: Option<String>,
    setup: Setup,
    progress: dsh::Progress,
    last_ms: Option<i64>,
}

impl ClaudeTitle {
    /// Whether another read soon can still find something.
    fn pending(&self) -> bool {
        !self.done && self.failures < READ_ATTEMPTS
    }

    fn fill(&self, source: &mut SessionSource) {
        source.title = self.custom.clone().or_else(|| self.generated.clone());
        source.setup = self.setup.clone();
        source.last_ms = self.last_ms;
        // An earlier part of the log says nothing about now.
        if self.done {
            source.context = self.progress.context();
            source.ended = self.progress.ended;
        }
    }
}

#[derive(Default)]
pub struct TitleCache {
    /// Claude Code, CodeBuddy, WorkBuddy and DeepSeek Harness write their titles into their logs.
    claude: BTreeMap<PathBuf, (Transcript, ClaudeTitle)>,
    codex: CodexTitles,
    /// The folder of each DeepSeek Harness session that was found.
    dsh: BTreeMap<String, PathBuf>,
    desktop: claude_desktop::Store,
    home: HomeWalk,
    stores: stores::Stores,
    folders: BTreeMap<(Tool, String), (Transcript, Option<String>)>,
    /// Sessions that had no transcript when their folder was looked for.
    without_transcript: BTreeSet<(Tool, String)>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Walk {
    /// Every transcript, with its title.
    Details,
    /// Stops once each transcript is found, and continues after an interruption.
    Home,
    /// Stops once each transcript is found, without reading titles.
    Locate,
}

/// Where an interrupted Home lookup continues, so a large source is still covered.
#[derive(Default)]
struct HomeWalk {
    keys: BTreeSet<(Tool, String)>,
    found: Sources,
    visited: BTreeSet<(Tool, PathBuf)>,
    current: Option<(Tool, PathBuf)>,
    directories: Vec<(PathBuf, usize)>,
}

#[derive(Default)]
struct CodexTitles {
    stamp: Option<(Option<SystemTime>, u64)>,
    next: u64,
    done: bool,
    failures: u8,
    names: BTreeMap<String, String>,
}

#[derive(Default)]
pub(crate) struct ClaudeActivityCatalog {
    titles: TitleCache,
    sources: Sources,
    keys: Vec<(Tool, String)>,
    roots: Vec<PathBuf>,
    validation_cursor: usize,
    walk: ClaudeActivityWalk,
}

#[derive(Default)]
struct ClaudeActivityWalk {
    next_root: usize,
    entries: Option<(PathBuf, ReadDir)>,
    directory: Option<(PathBuf, PathBuf, usize)>,
    incomplete: bool,
}

impl ClaudeActivityCatalog {
    pub(crate) fn scan(
        &mut self,
        roots: impl Iterator<Item = PathBuf>,
        mut keys: Vec<(Tool, String)>,
        stopped: impl Fn() -> bool,
        budget: Duration,
    ) -> (&Sources, bool) {
        keys.retain(|(tool, id)| *tool == Tool::Claude && is_conversation_uuid(id));
        keys.sort_unstable();
        keys.dedup();
        if keys.is_empty() {
            *self = Self::default();
            return (&self.sources, true);
        }

        let started = Instant::now();
        let deadline = started + budget;
        let cancelled = || stopped() || Instant::now() >= deadline;
        let mut canonical_roots = Vec::new();
        let mut readable = true;
        for path in roots {
            if cancelled() {
                return (&self.sources, false);
            }
            match path.canonicalize() {
                Ok(root) if same_directory(&path, &root) => canonical_roots.push(root),
                Ok(_) => readable = false,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => readable = false,
            }
        }
        if self.keys != keys || self.roots != canonical_roots {
            self.keys = keys;
            self.roots = canonical_roots;
            self.walk = ClaudeActivityWalk::default();
            self.validation_cursor = 0;
            self.sources.retain(|key, source| {
                self.keys.binary_search(key).is_ok()
                    && source
                        .transcript
                        .as_ref()
                        .is_some_and(|transcript| self.roots.contains(&transcript.root))
            });
        }

        let validation_deadline = started + budget / 2;
        let stop_validation = || stopped() || Instant::now() >= validation_deadline;
        let mut search_deadline = Some(validation_deadline);
        for _ in 0..self.keys.len() {
            if stop_validation() {
                break;
            }
            let key = &self.keys[self.validation_cursor];
            self.validation_cursor = (self.validation_cursor + 1) % self.keys.len();
            let Some(source) = self.sources.get_mut(key) else {
                continue;
            };
            if let Some(transcript) = source.transcript.as_mut()
                && transcript.refresh_stamp()
                && transcript.checked_path().is_ok()
            {
                let found = self
                    .titles
                    .claude_title(transcript, &mut search_deadline, &stopped);
                if !found.pending() || found.custom.is_some() || found.generated.is_some() {
                    found.fill(source);
                }
            } else {
                self.sources.remove(key);
            }
        }

        let mut complete = false;
        let mut search_deadline = Some(deadline);
        while !cancelled() {
            if self.sources.len() == self.keys.len() {
                complete = true;
                break;
            }
            if let Some((root, dir, cursor)) = &mut self.walk.directory {
                if let Some(key) = self.keys.get(*cursor) {
                    *cursor += 1;
                    if self.sources.contains_key(key) {
                        continue;
                    }
                    let mut transcript = Transcript {
                        tool: Tool::Claude,
                        path: dir.join(format!("{}.jsonl", key.1)),
                        root: root.clone(),
                        modified: None,
                        len: 0,
                        backing: Backing::LiveClaudeJsonl,
                    };
                    if transcript.refresh_stamp() && transcript.checked_path().is_ok() {
                        let mut source = SessionSource::default();
                        self.titles
                            .claude_title(&transcript, &mut search_deadline, &stopped)
                            .fill(&mut source);
                        source.transcript = Some(transcript);
                        self.sources.insert(key.clone(), source);
                    }
                    continue;
                }
                self.walk.directory = None;
            }
            if let Some((root, entries)) = &mut self.walk.entries {
                match entries.next() {
                    Some(Ok(entry)) => match entry.metadata() {
                        Ok(info) if info.is_dir() && ordinary(&info) => {
                            self.walk.directory = Some((root.clone(), entry.path(), 0));
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(_) => self.walk.incomplete = true,
                    },
                    Some(Err(_)) => self.walk.incomplete = true,
                    None => self.walk.entries = None,
                }
                continue;
            }
            let Some(root) = self.roots.get(self.walk.next_root) else {
                complete = !self.walk.incomplete;
                self.walk = ClaudeActivityWalk::default();
                break;
            };
            self.walk.next_root += 1;
            self.walk.directory = Some((root.clone(), root.clone(), 0));
            match fs::read_dir(root) {
                Ok(entries) => self.walk.entries = Some((root.clone(), entries)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => self.walk.incomplete = true,
            }
        }
        let retained: BTreeSet<_> = self
            .sources
            .values()
            .filter_map(|source| source.transcript.as_ref())
            .map(|source| source.path.as_path())
            .collect();
        self.titles
            .claude
            .retain(|path, _| retained.contains(path.as_path()));
        (&self.sources, complete && readable)
    }
}

/// The conversation whose folder holds this subagent's log, as in
/// `project/conversation/subagents/agent-1.jsonl`.
fn subagent_of<'a>(root: &Path, log: &'a Path) -> Option<&'a str> {
    let folders = log.strip_prefix(root).ok()?.parent()?;
    let parts: Vec<_> = folders.iter().collect();
    let at = parts.iter().skip(2).position(|part| *part == "subagents")?;
    parts[at + 1].to_str()
}

impl TitleCache {
    pub fn scan(
        &mut self,
        config: &Config,
        roots: impl Iterator<Item = (Tool, PathBuf)>,
        sessions: &[Session],
        cancelled: impl Fn() -> bool,
    ) -> Catalog {
        let sources: Sources = sessions
            .iter()
            .map(|s| ((s.tool, s.id.clone()), SessionSource::default()))
            .collect();
        let mut catalog = Catalog {
            sources,
            more_titles: false,
        };
        let sources = &mut catalog.sources;
        if sessions.iter().any(|s| s.tool == Tool::OpenCode) {
            opencode::add_sources(config, sessions, sources, &cancelled);
        }
        let running = RunningDistributions::default();
        let roots: Vec<_> = roots.collect();
        if sessions.iter().any(|s| s.tool == Tool::Antigravity) {
            antigravity::add_sources(config, &roots, sessions, sources, &running, &cancelled);
        }
        let roots = roots
            .into_iter()
            .filter(|(tool, _)| *tool != Tool::Antigravity);
        self.add_dsh(config, &mut catalog, &running, &cancelled);
        if !self.scan_roots(roots, &mut catalog, Walk::Details, &running, &cancelled) {
            return catalog;
        }
        buddy_extension::add_sources(config, sessions, &mut catalog.sources, &cancelled);
        self.add_desktop_titles(config, &mut catalog.sources, &cancelled);
        self.stores
            .add(config, &mut catalog.sources, false, &running, &cancelled);
        catalog
    }

    pub(crate) fn scan_detail_titles<'a>(
        &mut self,
        config: &Config,
        catalog: &mut Catalog,
        retained_codex: impl Iterator<Item = &'a str>,
        cancelled: impl Fn() -> bool,
    ) -> Sources {
        let mut retained = Sources::new();
        let running = RunningDistributions::default();
        if codex_title_source_is_local(config) {
            retained.extend(
                retained_codex
                    .take_while(|_| !cancelled())
                    .filter(|id| codex_title_key(id).is_some())
                    .map(|id| ((Tool::Codex, id.to_owned()), SessionSource::default())),
            );
        }
        catalog.more_titles |= self.codex.scan(
            &config.codex_home,
            &mut catalog.sources,
            &mut retained,
            &running,
            &cancelled,
        );
        codex_work::add_titles(config, &mut catalog.sources);
        self.stores
            .add_t3(config, &mut catalog.sources, &running, &cancelled);
        retained
    }

    pub(crate) fn scan_home(
        &mut self,
        config: &Config,
        keys: impl Iterator<Item = (Tool, String)>,
        running: &RunningDistributions,
        cancelled: impl Fn() -> bool,
    ) -> Catalog {
        let mut catalog = Catalog {
            sources: keys.map(|key| (key, SessionSource::default())).collect(),
            more_titles: false,
        };
        catalog.more_titles = self.codex.scan(
            &config.codex_home,
            &mut catalog.sources,
            &mut Sources::new(),
            running,
            &cancelled,
        );
        codex_work::add_titles(config, &mut catalog.sources);
        self.add_dsh(config, &mut catalog, running, &cancelled);
        let complete = self.scan_roots(
            config
                .roots()
                .chain(buddy_roots(&config.scanner_home))
                .filter(|(tool, _)| tool.records_activity()),
            &mut catalog,
            Walk::Home,
            running,
            &cancelled,
        );
        catalog.more_titles |= !complete;
        let sources = &mut catalog.sources;
        self.add_desktop_titles(config, sources, &cancelled);
        let mut complete = self.stores.add(config, sources, true, running, &cancelled);
        complete &= self.stores.add_t3(config, sources, running, &cancelled);
        catalog.more_titles |= !complete;
        catalog
    }

    /// The names of `keys` that other devices may show, and whether some are still to be read.
    pub(crate) fn shared(
        &mut self,
        config: &Config,
        keys: impl Iterator<Item = (Tool, String)>,
        running: &RunningDistributions,
        cancelled: impl Fn() -> bool,
    ) -> Option<(SharedTitles, bool)> {
        let mut names = shared_codex_titles(config, running, &cancelled)?;
        let catalog = self.scan_home(config, keys, running, &cancelled);
        for ((tool, id), source) in catalog.sources {
            // A title that is only the first prompt is the text of a message.
            if let Some(title) = source.title.filter(|_| !source.prompted)
                && let Some(title) = crate::hub::titles::canonical_title(&title.into())
                && let Some(key) = title_key(tool, &id)
            {
                names.entry(key).or_insert(title);
            }
        }
        Some((names, catalog.more_titles))
    }

    /// Adds the names that T3 Code gave to sessions without usage yet.
    pub(crate) fn add_t3(
        &mut self,
        config: &Config,
        sources: &mut Sources,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) {
        self.stores.add_t3(config, sources, running, cancelled);
    }

    fn add_dsh(
        &mut self,
        config: &Config,
        catalog: &mut Catalog,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) {
        dsh::add_sources(
            config,
            &mut catalog.sources,
            &mut self.dsh,
            running,
            cancelled,
        );
        let mut deadline = None;
        for ((tool, _), source) in &mut catalog.sources {
            if *tool == Tool::Dsh
                && let Some(transcript) = source.transcript.clone()
            {
                let found = self.claude_title(&transcript, &mut deadline, cancelled);
                found.fill(source);
                catalog.more_titles |= found.pending();
            }
        }
    }

    fn add_desktop_titles(
        &mut self,
        config: &Config,
        sources: &mut Sources,
        cancelled: &impl Fn() -> bool,
    ) {
        if sources.keys().any(|(tool, _)| *tool == Tool::Claude) {
            self.desktop.refresh(config, cancelled);
            self.desktop.add_titles(sources);
        }
    }

    /// The folders of the Cowork sessions, by session ID.
    pub(crate) fn cowork(
        &mut self,
        config: &Config,
        cancelled: &impl Fn() -> bool,
    ) -> impl Iterator<Item = (&str, &claude_desktop::Cowork)> {
        self.desktop.refresh(config, cancelled);
        self.desktop.cowork()
    }

    fn scan_roots(
        &mut self,
        roots: impl Iterator<Item = (Tool, PathBuf)>,
        catalog: &mut Catalog,
        purpose: Walk,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> bool {
        let sources = &mut catalog.sources;
        let mut title_deadline = None;
        let mut walk = HomeWalk::default();
        if purpose == Walk::Home {
            let previous = std::mem::take(&mut self.home);
            if previous.keys.iter().eq(sources.keys()) {
                walk = previous;
            }
        }
        for (key, mut source) in walk.found {
            if sources[&key].transcript.is_some() {
                continue;
            }
            let Some(transcript) = &mut source.transcript else {
                continue;
            };
            if !running.reaches(&transcript.path) || !transcript.refresh_stamp() {
                continue;
            }
            if names_logs(key.0) {
                let transcript = transcript.clone();
                let found = self.claude_title(&transcript, &mut title_deadline, cancelled);
                found.fill(&mut source);
                catalog.more_titles |= found.pending();
            }
            sources.insert(key, source);
        }
        // The logs of DeepSeek Harness are in none of these roots, and those of most other tools
        // aren't looked for on Home.
        let listed =
            |tool: Tool| tool != Tool::Dsh && (purpose != Walk::Home || tool.records_activity());
        let mut remaining = sources
            .iter()
            .filter(|((tool, _), source)| listed(*tool) && source.transcript.is_none())
            .count();
        let mut scanned = walk.visited;
        'roots: for (tool, dir) in roots.filter(|(_, dir)| running.reaches(dir)) {
            let mut wanted = sources.iter().filter(|((of, _), _)| *of == tool);
            if purpose != Walk::Details && wanted.all(|(_, source)| source.transcript.is_some()) {
                continue;
            }
            if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir() && ordinary(&meta)) {
                continue;
            }
            let Ok(root) = dir.canonicalize() else {
                continue;
            };
            let current = (tool, root.clone());
            let mut directories = if walk.current.as_ref() == Some(&current) {
                walk.current = None;
                std::mem::take(&mut walk.directories)
            } else if scanned.insert(current.clone()) {
                vec![(root.clone(), 0)]
            } else {
                continue;
            };
            while let Some((dir, depth)) = directories.pop() {
                let Ok(entries) = fs::read_dir(&dir) else {
                    continue;
                };
                let waiting = directories.len();
                for entry in entries.flatten() {
                    if cancelled() {
                        if purpose == Walk::Home {
                            // This folder starts again, without the subfolders it had added.
                            directories.truncate(waiting);
                            directories.push((dir, depth));
                            self.home = HomeWalk {
                                keys: sources.keys().cloned().collect(),
                                found: sources
                                    .iter()
                                    .filter(|(_, source)| source.transcript.is_some())
                                    .map(|(key, source)| (key.clone(), source.clone()))
                                    .collect(),
                                visited: scanned,
                                current: Some(current),
                                directories,
                            };
                        }
                        return false;
                    }
                    let Ok(meta) = entry.metadata() else { continue };
                    if !ordinary(&meta) {
                        continue;
                    }
                    let path = entry.path();
                    if meta.is_dir() && (tool.uses_pi_transcript() || depth < 6) {
                        directories.push((path, depth + 1));
                    } else if meta.is_file()
                        && let Some(log) = log_name(tool, &path)
                        && let Some(stem) = log.file_stem().and_then(|stem| stem.to_str())
                    {
                        let mut key = (tool, stem.to_owned());
                        if tool == Tool::Codex && !sources.contains_key(&key) {
                            key.1 = transcript_id(tool, stem).to_owned();
                        }
                        if tool.uses_pi_transcript() {
                            let Some(id) = crate::usage::pi_header(&path, 64 * 1024, 8)
                                .and_then(|header| header["id"].as_str().map(str::to_owned))
                            else {
                                continue;
                            };
                            key.1 = id;
                        }
                        let mut parent = None;
                        // A subagent's file is named after the agent.
                        if tool.is_buddy()
                            && !sources.contains_key(&key)
                            && (stem.starts_with("agent-")
                                || path.iter().any(|part| part == "subagents"))
                            && let Some(id) = buddy::first_session_id(&path)
                        {
                            // WorkBuddy names the conversation only in the path.
                            parent = subagent_of(&root, &path)
                                .filter(|_| tool == Tool::WorkBuddy)
                                .map(|parent| (tool, parent.to_owned()))
                                .filter(|parent| parent.1 != id && sources.contains_key(parent));
                            key.1 = id;
                        }
                        if let Some(source) = sources.get_mut(&key)
                            && source.transcript.is_none()
                        {
                            if let Some((_, parent)) = parent {
                                source.parent.get_or_insert(parent);
                            }
                            let transcript = Transcript {
                                tool,
                                path,
                                root: root.clone(),
                                modified: meta.modified().ok(),
                                len: meta.len(),
                                backing: Backing::Jsonl,
                            };
                            if names_logs(tool) && purpose != Walk::Locate {
                                let found =
                                    self.claude_title(&transcript, &mut title_deadline, cancelled);
                                found.fill(source);
                                catalog.more_titles |= found.pending();
                            }
                            source.transcript = Some(transcript);
                            remaining -= 1;
                            if purpose != Walk::Details && remaining == 0 {
                                break 'roots;
                            }
                        }
                    }
                }
            }
        }
        if purpose != Walk::Locate {
            let retained: BTreeSet<_> = sources
                .values()
                .filter_map(|row| row.transcript.as_ref().map(|t| &t.path))
                .collect();
            self.claude.retain(|path, _| retained.contains(path));
        }
        true
    }

    /// The folder each session's transcript recorded. A transcript is read again once it changes,
    /// and only the ones missing in `sessions` are looked for. Stopping keeps what was found.
    pub(crate) fn working_folders<R: Iterator<Item = (Tool, PathBuf)>>(
        &mut self,
        config: &Config,
        sessions: Sources,
        roots: impl FnOnce() -> R,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) -> Vec<((Tool, String), String)> {
        let keys: Vec<_> = sessions.keys().cloned().collect();
        let mut catalog = Catalog {
            sources: sessions,
            more_titles: false,
        };
        catalog.sources.retain(|key, _| {
            let Some((transcript, folder)) = self.folders.get_mut(key) else {
                return true;
            };
            if cancelled() || !running.reaches(&transcript.path) {
                return false;
            }
            let mut current = transcript.clone();
            let exists = current.refresh_stamp();
            if exists
                && current != *transcript
                && let Ok(found) = working_folder(&current)
            {
                (*transcript, *folder) = (current, found);
            }
            !exists
        });
        self.read_folders(&mut catalog.sources, running, cancelled);
        let missing = |sources: &Sources| -> BTreeSet<_> {
            let missing = sources.iter().filter(|(_, row)| row.transcript.is_none());
            missing.map(|(key, _)| key.clone()).collect()
        };
        // Looking through every folder again is only worth it for a session not seen before.
        let unknown = missing(&catalog.sources);
        if !unknown.is_subset(&self.without_transcript) {
            let tools: BTreeSet<_> = unknown.iter().map(|(tool, _)| *tool).collect();
            let roots = roots().filter(|(tool, _)| tools.contains(tool));
            self.scan_roots(roots, &mut catalog, Walk::Locate, running, cancelled);
            dsh::add_sources(
                config,
                &mut catalog.sources,
                &mut self.dsh,
                running,
                cancelled,
            );
            if !cancelled() {
                self.without_transcript.extend(missing(&catalog.sources));
            }
            self.read_folders(&mut catalog.sources, running, cancelled);
        }
        keys.into_iter()
            .filter_map(|key| {
                let folder = self.folders.get(&key)?.1.clone()?;
                Some((key, folder))
            })
            .collect()
    }

    /// Reads the folders of the transcripts and keeps the sessions without one.
    fn read_folders(
        &mut self,
        sources: &mut Sources,
        running: &RunningDistributions,
        cancelled: &impl Fn() -> bool,
    ) {
        sources.retain(|key, source| {
            if !cancelled()
                && let Some(transcript) = &source.transcript
                && running.reaches(&transcript.path)
                && let Ok(folder) = working_folder(transcript)
            {
                let known = (transcript.clone(), folder);
                self.folders.insert(key.clone(), known);
                return false;
            }
            true
        });
    }

    fn claude_title(
        &mut self,
        source: &Transcript,
        deadline: &mut Option<Instant>,
        cancelled: impl Fn() -> bool,
    ) -> &ClaudeTitle {
        let (stamp, state) = self
            .claude
            .entry(source.path.clone())
            .or_insert_with(|| (source.clone(), ClaudeTitle::default()));
        if stamp != source {
            // Claude only appends, so the part already read stays valid.
            if source.len > stamp.len {
                state.done = false;
                state.failures = 0;
            } else {
                *state = ClaudeTitle::default();
            }
            *stamp = source.clone();
        }
        if state.done {
            return state;
        }
        let deadline = *deadline.get_or_insert_with(|| Instant::now() + Duration::from_secs(2));
        if Instant::now() < deadline {
            // The last reply can be cut off, so the one before it is kept as well.
            let mut replies = [Vec::new(), Vec::new()];
            // A stop is not an error here, so the next call continues at this line.
            let result = source.open().and_then(|file| {
                for_lines(
                    file,
                    state.next,
                    || Instant::now() >= deadline || cancelled(),
                    |line| {
                        if source.tool == Tool::Dsh {
                            state.progress.observe(line);
                        }
                        // Skip ordinary message records without parsing their content.
                        let kind = claude_line(line);
                        if kind == ClaudeLine::Reply {
                            replies.swap(0, 1);
                            replies[0].clear();
                            replies[0].extend_from_slice(line);
                        } else if kind == ClaudeLine::Title
                            && let Ok(value) = serde_json::from_slice::<Value>(line)
                        {
                            let slot = match value["type"].as_str() {
                                Some("custom-title") => Some((&mut state.custom, "customTitle")),
                                Some("ai-title") => Some((&mut state.generated, "aiTitle")),
                                Some("session/title") => Some((&mut state.generated, "data")),
                                _ => None,
                            };
                            if let Some((slot, key)) = slot
                                && let title = value[key].as_str().or(value[key]["title"].as_str())
                                && let Some(title) = title.and_then(clean_title)
                            {
                                *slot = Some(title);
                            }
                        }
                        true
                    },
                )
            });
            let mut whole = replies
                .iter()
                .filter_map(|line| serde_json::from_slice(line).ok());
            if let Some(reply) = whole.next() {
                state.setup = claude_setup(&reply);
            }
            state.done = match result {
                Ok(scan) => {
                    state.next = scan.next;
                    state.failures = 0;
                    scan.done
                }
                Err(_) => {
                    // Newer usage can interrupt this at any time.
                    let failed = u8::from(!cancelled());
                    state.failures = state.failures.saturating_add(failed);
                    false
                }
            };
            if state.done
                && names_logs(source.tool)
                && let Ok(file) = source.open()
            {
                state.last_ms = last_time(file, source.len);
            }
        }
        state
    }
}

/// Whether a tool writes its titles into its logs like Claude Code.
fn names_logs(tool: Tool) -> bool {
    tool == Tool::Claude || tool.is_buddy()
}

#[derive(Eq, PartialEq)]
enum ClaudeLine {
    Title,
    /// A reply of the session itself, not of a subagent or an error notice.
    Reply,
    Other,
}

/// Tells lines apart by their quoted words, since parsing every message is slow.
fn claude_line(line: &[u8]) -> ClaudeLine {
    let mut role = None;
    let mut own = true;
    let mut words = line.split(|&byte| byte == b'"');
    while let Some(word) = words.next() {
        match word {
            b"custom-title" | b"ai-title" | b"session/title" => return ClaudeLine::Title,
            b"user" | b"assistant" => role = role.or(Some(word)),
            b"isSidechain" | b"isApiErrorMessage" => {
                own &= !words
                    .next()
                    .is_some_and(|value| value.starts_with(b":true"));
            }
            b"<synthetic>" => own = false,
            _ => {}
        }
    }
    if own && role == Some(b"assistant") {
        ClaudeLine::Reply
    } else {
        ClaudeLine::Other
    }
}

/// What Codex's own database says about a thread.
#[derive(Default)]
struct CodexThread {
    live: bool,
    seen: bool,
    title: Option<String>,
    prompted: bool,
    setup: Setup,
    review: bool,
}

impl CodexTitles {
    fn scan(
        &mut self,
        home: &Path,
        sources: &mut Sources,
        retained: &mut Sources,
        running: &RunningDistributions,
        cancelled: impl Fn() -> bool,
    ) -> bool {
        let live = || CodexThread {
            live: true,
            ..Default::default()
        };
        let mut ids: BTreeMap<_, _> = sources
            .keys()
            .filter(|(tool, _)| *tool == Tool::Codex)
            .map(|(tool, id)| (transcript_id(*tool, id).to_owned(), live()))
            .collect();
        if !retained.is_empty() {
            let live_claims: BTreeSet<_> =
                ids.keys().filter_map(|id| codex_title_key(id)).collect();
            let mut retained_claims = BTreeMap::new();
            for (tool, id) in retained.keys() {
                if let Some(key) = codex_title_key(id) {
                    retained_claims
                        .entry(key)
                        .and_modify(|unique| *unique = None)
                        .or_insert_with(|| Some(transcript_id(*tool, id)));
                }
            }
            for (key, candidate) in retained_claims {
                if !live_claims.contains(&key)
                    && let Some(id) = candidate
                {
                    ids.insert(id.to_owned(), CodexThread::default());
                }
            }
        }
        if ids.is_empty() || !running.reaches(home) {
            return false;
        }
        let path = home.join("session_index.jsonl");
        let opened = open_local(&path).and_then(|file| Ok((file.metadata()?, file)));
        if let Ok((meta, file)) = opened {
            let stamp = Some((meta.modified().ok(), meta.len()));
            if self.stamp != stamp {
                *self = Self {
                    stamp,
                    ..Self::default()
                };
            }
            if !self.done {
                let deadline = Instant::now() + Duration::from_secs(2);
                let scan = for_lines(
                    file,
                    self.next,
                    || Instant::now() >= deadline || cancelled(),
                    |line| {
                        if let Ok(value) = serde_json::from_slice::<Value>(line)
                            && let Some(id) = value["id"].as_str()
                            && let Some(title) =
                                value["thread_name"].as_str().and_then(thread_title)
                        {
                            self.names.insert(id.to_owned(), title);
                        }
                        true
                    },
                );
                self.done = match scan {
                    Ok(scan) => {
                        self.next = scan.next;
                        self.failures = 0;
                        scan.done
                    }
                    Err(_) => {
                        self.failures = self.failures.saturating_add(1);
                        false
                    }
                };
            }
        } else if opened.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
            *self = Self {
                done: true,
                ..Self::default()
            };
        } else {
            // The names already read stay valid while the index cannot be opened.
            self.done = false;
            self.failures = self.failures.saturating_add(1);
        }
        for (id, thread) in &mut ids {
            thread.title = self.names.get(id).cloned();
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let stopped = || cancelled() || Instant::now() >= deadline;
        let mut paths = Vec::new();
        for dir in [home.to_path_buf(), home.join("sqlite")] {
            if stopped() {
                break;
            }
            if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir() && ordinary(&meta)) {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            let mut databases: Vec<_> = entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name();
                    let version: u64 = name
                        .to_str()?
                        .strip_prefix("state_")?
                        .strip_suffix(".sqlite")?
                        .parse()
                        .ok()?;
                    let meta = entry.metadata().ok()?;
                    (meta.is_file() && ordinary(&meta)).then(|| (Reverse(version), entry.path()))
                })
                .collect();
            databases.sort_unstable();
            paths.extend(databases.into_iter().map(|(_, path)| path));
        }
        for live in [true, false] {
            for path in &paths {
                if stopped() {
                    break;
                }
                let pending: Vec<_> = ids
                    .iter()
                    .filter(|(_, thread)| {
                        thread.live == live && (thread.title.is_none() || !thread.seen)
                    })
                    .map(|(id, _)| id.clone())
                    .collect();
                if pending.is_empty() {
                    break;
                }
                sqlite::threads(path, &pending, stopped, |id, row| {
                    let Some(thread) = ids.get_mut(id) else {
                        return;
                    };
                    if thread.title.is_none() {
                        thread.title = row.name.and_then(thread_title);
                        thread.prompted = thread.title.is_none();
                        if thread.prompted {
                            thread.title = row.title.and_then(thread_title);
                        }
                    }
                    if !std::mem::replace(&mut thread.seen, true) {
                        thread.review = match row.thread_source {
                            Some("user") => false,
                            Some("guardian_review") => true,
                            _ => row.source.is_some_and(|source| {
                                serde_json::from_str::<Value>(source)
                                    .is_ok_and(|source| source["subagent"]["other"] == "guardian")
                            }),
                        };
                        thread.setup = Setup {
                            model: row.model.filter(|name| !name.is_empty()).map(str::to_owned),
                            effort: row.effort.and_then(effort),
                        };
                    }
                });
            }
        }
        for ((tool, id), source) in sources {
            if *tool == Tool::Codex
                && let Some(thread) = ids.get(transcript_id(*tool, id))
            {
                source.title.clone_from(&thread.title);
                source.prompted = thread.prompted;
                source.setup = thread.setup.clone();
                source.review = thread.review;
            }
        }
        for ((tool, id), source) in retained {
            source.title = ids
                .get(transcript_id(*tool, id))
                .filter(|thread| !thread.live)
                .and_then(|thread| thread.title.clone());
        }
        !self.done && self.failures < READ_ATTEMPTS
    }
}

fn working_folder(source: &Transcript) -> io::Result<Option<String>> {
    let input = dsh::reader(source.open()?)?.take(256 * 1024);
    let mut folder = None;
    for_reader(
        input,
        0,
        || false,
        |line| {
            if let Ok(record) = serde_json::from_slice::<Value>(line) {
                let record = record
                    .get("payload")
                    .filter(|payload| payload.is_object())
                    .unwrap_or(&record);
                folder = [
                    "cwd",
                    "project_path",
                    "projectPath",
                    "workingDirectory",
                    "working_directory",
                ]
                .into_iter()
                .filter_map(|name| record[name].as_str().map(str::trim))
                .find(|path| !path.is_empty())
                .map(str::to_owned);
            }
            folder.is_none()
        },
    )?;
    Ok(folder)
}

pub(crate) fn transcript_id(tool: Tool, stem: &str) -> &str {
    if tool == Tool::Codex
        && (stem.starts_with("rollout-") || stem.starts_with(codex_work::PREFIX))
        && let Some(id) = stem
            .len()
            .checked_sub(36)
            .and_then(|start| stem.get(start..))
        && id.bytes().enumerate().all(|(i, ch)| {
            if [8, 13, 18, 23].contains(&i) {
                ch == b'-'
            } else {
                ch.is_ascii_hexdigit()
            }
        })
    {
        return id;
    }
    stem
}

/// The tool of a session that has no usage yet. Codex names it after its log.
pub(crate) fn process_tool(id: &str) -> Tool {
    if id.starts_with("rollout-") {
        Tool::Codex
    } else {
        Tool::Claude
    }
}

/// The titles that other devices may show, by `title_key`.
pub(crate) type SharedTitles = BTreeMap<[u8; 32], String>;

pub(crate) fn title_key(tool: Tool, id: &str) -> Option<[u8; 32]> {
    if tool == Tool::Codex {
        return codex_title_key(id);
    }
    let mut digest = Sha256::new();
    digest.update(tool.id().as_bytes());
    digest.update(b"\0");
    digest.update(id.as_bytes());
    Some(digest.finalize().into())
}

pub(crate) fn codex_title_key(id: &str) -> Option<[u8; 32]> {
    let id = transcript_id(Tool::Codex, id);
    let id = (id.len() == 36)
        .then(|| uuid::Uuid::parse_str(id).ok())
        .flatten()?;
    Some(Sha256::digest(id.as_bytes()).into())
}

fn codex_title_source_is_local(config: &Config) -> bool {
    !config.scan_wsl
        && config
            .extra_roots
            .get(&Tool::Codex)
            .is_none_or(Vec::is_empty)
}

fn shared_codex_titles(
    config: &Config,
    running: &RunningDistributions,
    cancelled: impl Fn() -> bool,
) -> Option<SharedTitles> {
    // With more than one Codex source, the scanner's accounting IDs do not
    // reliably identify the native index that supplied the title.
    if !codex_title_source_is_local(config) || !running.reaches(&config.codex_home) {
        return Some(BTreeMap::new());
    }
    let path = config.codex_home.join("session_index.jsonl");
    let file = match open_local(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(BTreeMap::new()),
        Err(_) => return None,
    };
    let before = file.metadata().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut titles = BTreeMap::new();
    let complete = for_lines(file, 0, &cancelled, |line| {
        if Instant::now() >= deadline {
            return false;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return false;
        };
        if let Some(key) = value["id"].as_str().and_then(codex_title_key) {
            let title = value["thread_name"].as_str().map(without_file_links);
            if let Some(title) = crate::hub::titles::canonical_title(&title.into()) {
                titles.insert(key, title);
            } else {
                titles.remove(&key);
            }
        }
        titles.len() <= crate::history::MAX_SHARED_SESSIONS
    })
    .ok()?;
    let after = fs::symlink_metadata(path).ok()?;
    (complete.done
        && complete.complete
        && ordinary(&after)
        && before.len() == after.len()
        && before.modified().ok() == after.modified().ok())
    .then_some(titles)
}

fn thread_title(title: &str) -> Option<String> {
    clean_title(&without_file_links(title))
}

/// Codex writes an attached file into the name of a thread as `[@name](file://…)`.
fn without_file_links(title: &str) -> String {
    without(title, "[@", |link| {
        let name = link.find(']')?;
        let end = link[name..]
            .starts_with("](file://")
            .then(|| link[name..].find(')'))??;
        Some(name + end + 1)
    })
}

/// Leaves out what begins with `mark`, up to the end that `end` finds in it.
fn without(text: &str, mark: &str, end: impl Fn(&str) -> Option<usize>) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(mark) {
        let (own, next) = match end(&rest[start..]) {
            Some(end) => (start, start + end),
            None => (start + mark.len(), start + mark.len()),
        };
        kept.push_str(&rest[..own]);
        rest = &rest[next..];
    }
    kept + rest
}

fn after_name<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let own = text.get(..name.len())?;
    own.eq_ignore_ascii_case(name).then(|| &text[name.len()..])
}

/// The text after the closed `<tag>` blocks that a tool put before it.
fn after_blocks<'a>(mut text: &'a str, tags: &[&str]) -> &'a str {
    loop {
        text = text.trim_start();
        let rest = tags.iter().find_map(|tag| {
            let block = after_name(text.strip_prefix('<')?, tag)?;
            if !block.starts_with(['>', ' ', '\n', '\t']) {
                return None;
            }
            let mut ends = block.match_indices("</");
            ends.find_map(|(at, _)| after_name(&block[at + 2..], tag)?.strip_prefix('>'))
        });
        let Some(rest) = rest else { return text };
        text = rest;
    }
}

/// The start of a prompt, from all its text. A prompt can hold a whole transcript.
fn preview<'a>(parts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut text = String::new();
    for part in parts {
        let part = part.trim_start();
        text.push_str(&part[..part.floor_char_boundary(part.len().min(512 - text.len()))]);
        if text.len() >= 512 {
            break;
        }
        text.push(' ');
    }
    clean_title(&text)
}

fn clean_title(title: &str) -> Option<String> {
    let normalized = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = normalized.chars().filter(|ch| !ch.is_control());
    let mut label: String = chars.by_ref().take(96).collect();
    if chars.next().is_some() {
        label.pop();
        label.push('…');
    }
    (!label.is_empty()).then_some(label)
}

struct LineScan {
    next: u64,
    done: bool,
    complete: bool,
    oversized: bool,
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|own| own.eq_ignore_ascii_case(extension))
}

/// The name of a log without its compression. Only those of Claude and Codex are read compressed,
/// and only when the log itself is gone.
fn log_name(tool: Tool, path: &Path) -> Option<PathBuf> {
    let compressed = matches!(tool, Tool::Claude | Tool::Codex) && has_extension(path, "zst");
    let log = if compressed {
        path.with_extension("")
    } else {
        path.to_owned()
    };
    (has_extension(&log, "jsonl") && !(compressed && log.is_file())).then_some(log)
}

/// Keeps one bounded buffer even if a tool writes a large image record. A stop leaves the scan
/// where it was, unless a compressed log hasn't come that far again.
fn for_lines(
    mut file: File,
    next: u64,
    cancelled: impl Fn() -> bool,
    consume: impl FnMut(&[u8]) -> bool,
) -> io::Result<LineScan> {
    let mut start = [0; dsh::ZSTD.len()];
    if file.read(&mut start)? == start.len() && start == dsh::ZSTD {
        file.rewind()?;
        let mut input = dsh::reader(file)?;
        let mut before = input.by_ref().take(next);
        while before.limit() > 0 {
            if cancelled() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if io::copy(&mut before.by_ref().take(1 << 20), &mut io::sink())? == 0 {
                break;
            }
        }
        return for_reader(input, next, cancelled, consume);
    }
    file.seek(SeekFrom::Start(next))?;
    for_reader(file, next, cancelled, consume)
}

fn for_reader(
    input: impl Read,
    mut next: u64,
    cancelled: impl Fn() -> bool,
    mut consume: impl FnMut(&[u8]) -> bool,
) -> io::Result<LineScan> {
    let mut reader = BufReader::new(input);
    let mut line = Vec::new();
    let mut complete = true;
    let mut oversized = false;
    loop {
        if cancelled() {
            return Ok(LineScan {
                next,
                done: false,
                complete: false,
                oversized,
            });
        }
        line.clear();
        if (&mut reader)
            .take(LINE_LIMIT + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(LineScan {
                next,
                done: true,
                complete,
                oversized,
            });
        }
        if !line.ends_with(b"\n") {
            if line.len() as u64 <= LINE_LIMIT {
                let accepted = consume(&line);
                return Ok(LineScan {
                    next,
                    done: accepted,
                    complete: complete && accepted,
                    oversized,
                });
            }
            complete = false;
            oversized = true;
            next += line.len() as u64;
            // The rest of the line can be endless. After a stop it goes on from here.
            while !cancelled() {
                let buffer = reader.fill_buf()?;
                let end = buffer.iter().position(|&byte| byte == b'\n');
                let skipped = end.map_or(buffer.len(), |end| end + 1);
                reader.consume(skipped);
                next += skipped as u64;
                if end.is_some() || skipped == 0 {
                    break;
                }
            }
            continue;
        }
        if !consume(&line) {
            return Ok(LineScan {
                next,
                done: false,
                complete: false,
                oversized,
            });
        }
        next += line.len() as u64;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub time: Option<DateTime<Utc>>,
    pub model: Option<String>,
    pub input: u64,
    #[serde(skip_serializing_if = "is_zero")]
    pub input_debit: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reasoning_separate: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<Operation>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unavailable: bool,
    #[serde(skip)]
    pub reported_cost: Option<f64>,
    #[serde(skip)]
    pub tools: Vec<String>,
    /// How the reply starts, for tools whose replies are shown with their words.
    #[serde(skip)]
    pub text: Option<String>,
    #[serde(skip)]
    pub reply_number: usize,
    #[serde(skip)]
    prompt: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    ToolUsage,
    CompactionSummary,
    BranchSummary,
    CacheWarm,
    Usage,
    AssistantAttempt,
}

impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::ToolUsage => "Tool usage",
            Self::CompactionSummary => "Compaction summary",
            Self::BranchSummary => "Branch summary",
            Self::CacheWarm => "Cache warming",
            Self::Usage => "Usage",
            Self::AssistantAttempt => "Model attempt",
        }
    }
}

impl Turn {
    pub fn total(&self) -> u128 {
        [self.input, self.output, self.cache_read, self.cache_write]
            .into_iter()
            .map(u128::from)
            .sum::<u128>()
            .saturating_sub(self.input_debit.into())
            + u128::from(if self.reasoning_separate {
                self.reasoning
            } else {
                0
            })
    }
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn timestamp(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|stamp| *stamp > 0)
        .and_then(DateTime::from_timestamp_millis)
        .or_else(|| value.as_str()?.parse().ok())
}

pub(crate) use reasonix::append_sessions as append_reasonix_sessions;
#[cfg(windows)]
pub(crate) use sqlite::claude_sessions;
pub(crate) use sqlite::{
    ClaudeSession, Unread, claude_sessions_of, editor_state, opencode_costs, opencode_credentials,
    tasks_started_here,
};
#[cfg(test)]
pub(crate) use sqlite::{Sqlite, write_fixture};

pub struct Turns {
    pub canonical_session_id: Option<String>,
    pub rows: Vec<Turn>,
    pub groups: Vec<PromptGroup>,
    pub complete: bool,
    pub total: u128,
}

pub struct PromptGroup {
    pub title: Option<String>,
    pub replies: std::ops::Range<usize>,
    pub reply_count: usize,
    pub started_at: Option<DateTime<Utc>>,
}

struct ClaudeReplyRow {
    index: usize,
    has_split_input: bool,
}

#[derive(Default)]
struct TurnParser {
    model: Option<String>,
    codex_totals: Option<[u64; 4]>,
    claude_rows: HashMap<(bool, String), ClaudeReplyRow>,
    buddy_rows: HashMap<String, usize>,
    /// Tools that ran since the last counted reply.
    tools: Vec<String>,
    codex_prompt: Option<CodexPrompt>,
    prompts: Vec<String>,
    next_prompt: Option<String>,
}

/// Codex can record a prompt as an event, as a message to the model, or as both in any order.
struct CodexPrompt {
    event: bool,
    paired: bool,
    /// Without its images, which the two records can count differently.
    typed: String,
}

/// What Codex itself writes in the name of the user.
const CODEX_CONTEXT: [&str; 8] = [
    "# agents.md instructions",
    "<environment_context>",
    "<hook_prompt",
    "<skill>",
    "<subagent_notification>",
    "<turn_aborted>",
    "<user_instructions>",
    "<user_shell_command>",
];

fn codex_request(text: &str) -> &str {
    text.split_once("## My request for Codex:")
        .map_or(text, |(_, prompt)| prompt)
}

/// A prompt in a Codex log without the context that Codex added: whether its event gave it, what
/// was typed, and that with its images.
fn codex_prompt(value: &Value) -> Option<(bool, String, String)> {
    let payload = &value["payload"];
    let injected = |text: &str| {
        let text = text.trim_start().as_bytes();
        CODEX_CONTEXT.iter().any(|start| {
            text.get(..start.len())
                .is_some_and(|text| text.eq_ignore_ascii_case(start.as_bytes()))
        })
    };
    match (value["type"].as_str()?, payload["type"].as_str()?) {
        ("event_msg", "user_message") => {
            let text = payload["message"].as_str().unwrap_or_default();
            if injected(text) {
                return None;
            }
            let images = ["images", "local_images"].iter();
            let images = images.filter_map(|key| Some(payload[key].as_array()?.len()));
            let marker = image_marker(images.sum());
            let text = codex_request(text);
            let title = preview(marker.as_deref().into_iter().chain([text]))?;
            Some((true, preview([text]).unwrap_or_default(), title))
        }
        ("response_item", "message") if payload["role"] == "user" => {
            // Newer versions name what each part is.
            let kinds = &payload["internal_chat_message_metadata_passthrough"];
            let kinds = kinds["content_item_kinds"].as_array();
            let written = |index: usize, text: Option<&str>| match kinds {
                Some(kinds) => kinds
                    .get(index)
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.starts_with("user.")),
                None => !text.is_some_and(injected),
            };
            let parts = payload["content"].as_array()?.iter().enumerate();
            let parts: Vec<_> = parts
                .filter(|(index, part)| written(*index, part["text"].as_str()))
                .map(|(_, part)| part)
                .collect();
            let images = parts.iter().filter(|part| part["type"] == "input_image");
            let marker = image_marker(images.count());
            let texts = parts.iter().filter(|part| part["type"] == "input_text");
            let texts = texts.filter_map(|part| part["text"].as_str());
            // Codex puts an image between two tags of its own.
            let texts = texts.filter(|text| {
                let tag = text.trim();
                tag != "</image>"
                    && !(tag.starts_with("<image") && tag.find('>') == Some(tag.len() - 1))
            });
            let texts: Vec<_> = texts.map(codex_request).collect();
            let typed = preview(texts.iter().copied()).unwrap_or_default();
            let title = preview(marker.as_deref().into_iter().chain(texts))?;
            Some((false, typed, title))
        }
        _ => None,
    }
}

/// The name of a tool that Codex called.
fn codex_tool(value: &Value) -> Option<String> {
    let payload = &value["payload"];
    let kind = payload["type"].as_str()?;
    let call = match value["type"].as_str()? {
        "response_item" => kind.strip_suffix("_call")?,
        "event_msg" if kind == "mcp_tool_call_end" => "",
        _ => return None,
    };
    let name = ["name", "tool_name", "tool"]
        .iter()
        .find_map(|key| payload[key].as_str());
    // A call of a built-in tool has only a type.
    let unnamed = !matches!(call, "function" | "custom_tool");
    clean_title(name.or(unnamed.then_some(call))?)
}

/// What Claude Code writes as the user around commands, interruptions and skills.
const CLAUDE_NOTICES: [&str; 2] = ["[Request interrupted", "Base directory for this skill:"];
const CLAUDE_COMMANDS: [&str; 9] = [
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "bash-input",
    "bash-stdout",
    "bash-stderr",
];

/// A prompt in a Claude Code log, from all the text that was typed.
fn claude_prompt(value: &Value) -> Option<String> {
    if value["type"] != "user"
        || value["isMeta"] == true
        || value["isSidechain"] == true
        || value["isSynthetic"] == true
    {
        return None;
    }
    let content = &value["message"]["content"];
    let parts = content.as_array();
    let parts = parts.map_or(std::slice::from_ref(content), Vec::as_slice);
    let count = |kind: &str| parts.iter().filter(|part| part["type"] == kind).count();
    if count("tool_result") != 0 {
        return None;
    }
    let texts = parts.iter().filter_map(|part| match &part["type"] {
        kind if kind == "text" => part["text"].as_str(),
        _ => part.as_str(),
    });
    let mut typed = Vec::new();
    let mut notice = false;
    for text in texts {
        let context = ["system-reminder", "ide_opened_file", "ide_selection"];
        let text = after_blocks(text, &context);
        // What follows a command belongs to it.
        notice = CLAUDE_NOTICES.iter().any(|start| text.starts_with(start))
            || after_blocks(text, &CLAUDE_COMMANDS).len() < text.len();
        if notice {
            break;
        }
        if text.starts_with("<system-reminder>") {
            continue;
        }
        // The path of an image that is a part of its own.
        typed.push(without(text, "[Image:", |link| Some(link.find(']')? + 1)));
    }
    let images = if notice { 0 } else { count("image") };
    preview(typed.iter().map(String::as_str)).or_else(|| image_marker(images))
}

fn image_marker(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("[image]".to_owned()),
        _ => Some(format!("[{count} images]")),
    }
}

fn model_name(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(shared_model_label)
        .map(str::to_owned)
}

fn codex_counts(usage: &Value) -> [u64; 4] {
    let mut counts = [
        "input_tokens",
        "output_tokens",
        "cached_input_tokens",
        "reasoning_output_tokens",
    ]
    .map(|key| usage[key].as_u64().unwrap_or_default());
    counts[2] = counts[2].max(
        usage["cache_read_input_tokens"]
            .as_u64()
            .unwrap_or_default(),
    );
    counts
}

impl TurnParser {
    fn push_buddy(&mut self, value: &Value, rows: &mut Vec<Turn>) {
        if let Some(prompt) = buddy::prompt(value) {
            self.tools.clear();
            self.next_prompt = Some(prompt);
            return;
        }
        let Some(response) = buddy::response(value) else {
            return;
        };
        let Some(id) = response.id else {
            if let Some(mut turn) = response.turn {
                turn.tools = std::mem::take(&mut self.tools);
                add_tool(&mut turn.tools, response.tool);
                self.push_reply(turn, rows);
            } else {
                add_tool(&mut self.tools, response.tool);
            }
            return;
        };
        let index = *self.buddy_rows.entry(id.to_owned()).or_insert(rows.len());
        if index == rows.len() {
            self.push_reply(
                Turn {
                    unavailable: true,
                    time: response.time,
                    ..Turn::default()
                },
                rows,
            );
        }
        let row = &mut rows[index];
        if let Some(mut turn) = response.turn
            && (row.unavailable || turn.total() >= row.total())
        {
            turn.prompt = row.prompt;
            turn.time = turn.time.or(row.time);
            turn.tools = std::mem::take(&mut row.tools);
            *row = turn;
        }
        row.time = row.time.or(response.time);
        add_tool(&mut row.tools, response.tool);
    }

    fn codex(&mut self, value: &Value) -> Option<Turn> {
        let payload = &value["payload"];
        if value["type"] == "turn_context" {
            self.model = model_name(&payload["model"]);
            return None;
        }
        if value["type"] != "event_msg" || payload["type"] != "token_count" {
            return None;
        }
        let info = &payload["info"];
        let last = &info["last_token_usage"];
        let total = &info["total_token_usage"];
        let last = last.is_object().then(|| codex_counts(last));
        let total = total.is_object().then(|| codex_counts(total));
        if (last.is_none() && total.is_none())
            || last == Some([0; 4])
            || (last.is_none() && total == Some([0; 4]))
        {
            return None;
        }
        let previous = self.codex_totals;
        if let Some(total) = total {
            if previous == Some(total) {
                return None;
            }
            if let (Some(previous), Some(last)) = (previous, last)
                && total.iter().zip(previous).any(|(&now, old)| now < old)
            {
                let sum = |row: [u64; 4]| row.into_iter().map(u128::from).sum::<u128>();
                let (now, old, last) = (sum(total), sum(previous), sum(last));
                if now > 0
                    && old > 0
                    && last > 0
                    && (now * 100 >= old * 98 || now + 2 * last >= old)
                {
                    return None;
                }
            }
            self.codex_totals = Some(total);
        } else if let (Some(previous), Some(last)) = (previous, last) {
            self.codex_totals = Some(std::array::from_fn(|i| previous[i].saturating_add(last[i])));
        } else {
            self.codex_totals = last;
        }
        let [input, output, cache_read, reasoning] = if let Some(last) = last {
            last
        } else {
            let total = total?;
            if let Some(previous) = previous {
                let [a, b, c, d] = std::array::from_fn(|i| total[i].checked_sub(previous[i]));
                [a?, b?, c?, d?]
            } else {
                total
            }
        };
        let cache_read = cache_read.min(input);
        Some(Turn {
            input: input - cache_read,
            output,
            cache_read,
            reasoning: reasoning.min(output),
            model: self.model.clone(),
            tools: std::mem::take(&mut self.tools),
            ..Turn::default()
        })
    }

    /// Starts a prompt unless another Codex record already gave it.
    fn push_codex_prompt(&mut self, event: bool, typed: String, title: String) {
        if let Some(last) = &mut self.codex_prompt {
            if last.event != event && !last.paired && last.typed == typed {
                last.paired = true;
                last.event = true;
                if event && let Some(shown) = &mut self.next_prompt {
                    *shown = title;
                }
                return;
            }
            // Context that Codex adds to a prompt doesn't rename it.
            if last.event && !event && self.next_prompt.is_some() {
                return;
            }
        }
        self.tools.clear();
        self.next_prompt = Some(title);
        self.codex_prompt = Some(CodexPrompt {
            event,
            paired: false,
            typed,
        });
    }

    fn claude(value: &Value) -> Option<Turn> {
        if value["type"] != "assistant" {
            return None;
        }
        let message = &value["message"];
        let usage = message["usage"].as_object()?;
        let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or_default();
        let mut tools = Vec::new();
        for part in message["content"].as_array().into_iter().flatten() {
            if part["type"] == "tool_use" {
                add_tool(&mut tools, part["name"].as_str().and_then(clean_title));
            }
        }
        Some(Turn {
            input: count("input_tokens"),
            output: count("output_tokens"),
            cache_read: count("cache_read_input_tokens"),
            cache_write: count("cache_creation_input_tokens"),
            model: model_name(&message["model"]),
            tools,
            ..Turn::default()
        })
    }

    fn push(&mut self, tool: Tool, value: &Value, rows: &mut Vec<Turn>) {
        if tool.is_buddy() {
            self.push_buddy(value, rows);
            return;
        }
        if tool == Tool::Codex {
            if let Some((event, typed, title)) = codex_prompt(value) {
                self.push_codex_prompt(event, typed, title);
                return;
            }
            add_tool(&mut self.tools, codex_tool(value));
        }
        let prompt = match tool {
            Tool::Claude => claude_prompt(value),
            tool if tool.uses_pi_transcript() => pi::prompt(value),
            _ => None,
        };
        if prompt.is_some() {
            self.next_prompt = prompt;
            return;
        }
        let turn = match tool {
            Tool::Codex => self.codex(value),
            Tool::Claude => Self::claude(value),
            tool if tool.uses_pi_transcript() => pi::turn(value),
            _ => None,
        };
        let Some(mut turn) = turn else { return };
        turn.time = value["timestamp"]
            .as_str()
            .and_then(|time| time.parse().ok());
        if tool == Tool::Claude {
            let key = value["message"]["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(|id| (true, id.to_owned()))
                .or_else(|| {
                    value["uuid"]
                        .as_str()
                        .filter(|id| !id.is_empty())
                        .map(|id| (false, id.to_owned()))
                });
            if let Some(key) = key {
                let usage = &value["message"]["usage"];
                let has_split_input = usage["input_tokens"].as_u64().is_some()
                    && (usage["cache_read_input_tokens"].as_u64().is_some()
                        || usage["cache_creation_input_tokens"].as_u64().is_some());
                match self.claude_rows.entry(key) {
                    std::collections::hash_map::Entry::Occupied(mut entry) => {
                        let saved = entry.get_mut();
                        let row = &mut rows[saved.index];
                        // A whole-prompt count includes the cache tokens already.
                        match (saved.has_split_input, has_split_input) {
                            (false, true) => row.input = turn.input,
                            (true, false) => (),
                            _ => row.input = row.input.max(turn.input),
                        }
                        saved.has_split_input |= has_split_input;
                        row.output = row.output.max(turn.output);
                        row.cache_read = row.cache_read.max(turn.cache_read);
                        row.cache_write = row.cache_write.max(turn.cache_write);
                        if row.model.is_none() {
                            row.model = turn.model;
                        }
                        for tool in turn.tools {
                            add_tool(&mut row.tools, Some(tool));
                        }
                        return;
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(ClaudeReplyRow {
                            index: rows.len(),
                            has_split_input,
                        });
                    }
                }
            }
        }
        self.push_reply(turn, rows);
    }

    fn push_reply(&mut self, mut turn: Turn, rows: &mut Vec<Turn>) {
        if let Some(title) = self.next_prompt.take() {
            self.prompts.push(title);
        }
        turn.prompt = self.prompts.len();
        rows.push(turn);
    }
}

fn add_tool(names: &mut Vec<String>, name: Option<String>) {
    if let Some(name) = name
        && !names.contains(&name)
    {
        names.push(name);
    }
}

pub(crate) const WSL_STOPPED: &str = "The WSL distribution is stopped.";

pub fn read_turns(
    source: &Transcript,
    cancelled: impl Fn() -> bool,
) -> Result<Turns, &'static str> {
    if !crate::usage::wsl::path_is_available(&source.path) {
        return Err(WSL_STOPPED);
    }
    match &source.backing {
        Backing::Dsh => return dsh::read_turns(source, cancelled),
        Backing::Reasonix => return reasonix::read_turns(source, cancelled),
        Backing::OpenCode(db) => return opencode::read_turns(source, db, cancelled),
        Backing::Antigravity(_) => return antigravity::read_turns(source, cancelled),
        Backing::BuddyExtension { trace, .. } => {
            return buddy_extension::read_turns(source, trace, cancelled);
        }
        Backing::Jsonl | Backing::LiveClaudeJsonl => (),
    }
    let file = source.open().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "Transcript not found on this machine.",
        _ => "Could not read the transcript. Please try again.",
    })?;
    let room = Room::new();
    let mut parser = TurnParser::default();
    let mut rows = Vec::new();
    let mut records_valid = true;
    let mut saw_session_meta = false;
    let mut canonical_session_id = None;
    let work_thread = source
        .path
        .file_stem()
        .and_then(|name| name.to_str())
        .and_then(crate::usage::codex_work::thread);
    let mut observed_work = false;
    let scan = for_lines(
        file,
        0,
        || cancelled() || room.is_full(0),
        |line| {
            if room.is_full(rows.len()) {
                return false;
            }
            let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
            let Ok(value) = serde_json::from_slice::<Value>(line) else {
                records_valid &= line.iter().all(u8::is_ascii_whitespace);
                return true;
            };
            if source.tool == Tool::Codex && !saw_session_meta && value["type"] == "session_meta" {
                saw_session_meta = true;
                let payload = &value["payload"];
                let id = payload["id"].as_str();
                observed_work = payload["source"] == "chatgpt"
                    && work_thread.is_some_and(|thread| id == Some(thread));
                canonical_session_id = id
                    .map(str::trim)
                    .filter(|id| is_conversation_uuid(id))
                    .map(str::to_owned);
            }
            parser.push(source.tool, &value, &mut rows);
            true
        },
    )
    .map_err(|error| read_error(&error, "Could not read the transcript. Please try again."))?;
    if scan.oversized {
        return Err(
            "A transcript entry exceeds the 16 MiB limit. Session details cannot be loaded.",
        );
    }
    room.check()?;
    if observed_work {
        for row in &mut rows {
            row.operation.get_or_insert(Operation::AssistantAttempt);
        }
    }
    let mut turns = finish_turns(
        rows,
        parser.prompts,
        scan.complete && records_valid,
        source.tool.uses_pi_transcript(),
    );
    turns.canonical_session_id = canonical_session_id;
    Ok(turns)
}

pub(crate) fn is_conversation_uuid(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()
}

fn finish_turns(
    mut rows: Vec<Turn>,
    mut prompts: Vec<String>,
    complete: bool,
    keep_empty: bool,
) -> Turns {
    if !keep_empty {
        rows.retain(|row| row.total() != 0 || row.unavailable);
    }
    let mut reply_number = 0;
    for row in &mut rows {
        if row.operation.is_none() {
            reply_number += 1;
            row.reply_number = reply_number;
        }
    }
    let total = rows.iter().map(Turn::total).sum();
    let mut groups = Vec::new();
    let mut start = 0;
    for group in rows.chunk_by(|left, right| left.prompt == right.prompt) {
        let end = start + group.len();
        groups.push(PromptGroup {
            title: group[0]
                .prompt
                .checked_sub(1)
                .map(|index| std::mem::take(&mut prompts[index]))
                .filter(|title| !title.is_empty()),
            replies: start..end,
            reply_count: group.iter().filter(|row| row.operation.is_none()).count(),
            started_at: group.iter().filter_map(|row| row.time).min(),
        });
        start = end;
    }
    Turns {
        canonical_session_id: None,
        rows,
        groups,
        complete,
        total,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(windows)]
    #[test]
    fn titles_are_not_read_in_a_stopped_distribution() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let id = uuid::Uuid::new_v4().to_string();
        let index = json!({"id": id, "thread_name": "Generated"}).to_string() + "\n";
        fs::create_dir_all(&config.codex_home).unwrap();
        fs::write(config.codex_home.join("session_index.jsonl"), index).unwrap();
        let session = config.scanner_home.join(".dsh/sessions/one");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("session.jsonl"),
            "{\"type\":\"session\",\"id\":\"one\"}\n",
        )
        .unwrap();
        let codex = (Tool::Codex, id);
        let dsh = (Tool::Dsh, "one".to_owned());
        let found = |running: RunningDistributions| {
            let mut titles = TitleCache::default();
            let keys = [codex.clone()].into_iter();
            let named = titles.scan_home(&config, keys, &running, || false).sources[&codex]
                .title
                .is_some();
            let mut sources = Sources::from([(dsh.clone(), SessionSource::default())]);
            dsh::add_sources(
                &config,
                &mut sources,
                &mut BTreeMap::new(),
                &running,
                &|| false,
            );
            let shared = shared_codex_titles(&config, &running, || false).unwrap();
            (named, sources[&dsh].transcript.is_some(), shared.len())
        };
        assert_eq!(found(RunningDistributions::default()), (true, true, 1));
        let stopped = RunningDistributions::without(root.path());
        assert_eq!(found(stopped), (false, false, 0));
    }

    #[test]
    fn paused_title_scan_resumes_at_the_first_unprocessed_line() {
        let data = b"prefix\nsaved title\n";
        let paused = for_reader(&data[..], 0, || false, |line| line != b"saved title\n").unwrap();
        assert_eq!(paused.next, 7);
        assert!(!paused.done);
        let mut title = None;
        let completed = for_reader(
            &data[paused.next as usize..],
            paused.next,
            || false,
            |line| {
                title = Some(line.to_vec());
                true
            },
        )
        .unwrap();
        assert!(completed.done);
        assert_eq!(title.as_deref(), Some(b"saved title\n".as_slice()));
    }

    #[test]
    fn claude_activity_finds_an_exact_prompt_only_transcript() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap().join("projects");
        let project = root.join("z-fixture");
        let nested = project.join("nested");
        fs::create_dir_all(&nested).unwrap();
        for index in 0..260 {
            fs::write(root.join(format!("a-{index:03}.jsonl")), "").unwrap();
            fs::create_dir(root.join(format!("project-{index:03}"))).unwrap();
        }
        let id = "990e64b1-34cd-4188-9d9c-c0938e23ef10".to_owned();
        let other = "e7d1b16e-64ec-436c-b08e-285eb11d7e2c".to_owned();
        let text = concat!(
            r#"{"type":"ai-title","aiTitle":"Generated name"}"#,
            "\n",
            r#"{"type":"custom-title","customTitle":"Inventory aisle review"}"#,
            "\n",
            r#"{"type":"user","timestamp":"2026-12-16T15:00:00Z","message":{"content":[{"type":"text","text":"List the open aisles."}]}}"#,
            "\n",
        );
        fs::write(project.join(format!("{id}.jsonl")), text).unwrap();
        fs::write(nested.join(format!("{other}.jsonl")), text).unwrap();
        let unrelated = (Tool::Claude, "unrelated-local-note".to_owned());
        fs::write(root.join(format!("{}.jsonl", unrelated.1)), text).unwrap();
        let mut cache = ClaudeActivityCatalog::default();
        let key = (Tool::Claude, id);
        let other = (Tool::Claude, other);
        let mut keys = vec![key.clone(), other.clone(), unrelated.clone()];
        keys.sort_unstable();
        let mut finished = false;
        for pass in 0..64 {
            let steps = std::cell::Cell::new(0);
            let (_, complete) = cache.scan(
                [root.clone()].into_iter(),
                keys.clone(),
                || {
                    steps.set(steps.get() + 1);
                    steps.get() > 64
                },
                Duration::from_secs(2),
            );
            if complete {
                assert!(
                    pass > 0,
                    "the first partial scan must leave work for a later poll"
                );
                finished = true;
                break;
            }
        }
        assert!(finished);
        let sources = &cache.sources;
        let source = &sources[&key];
        assert_eq!(source.title.as_deref(), Some("Inventory aisle review"));
        assert_eq!(source.last_ms, Some(1_797_433_200_000));
        let turns = read_turns(source.transcript.as_ref().unwrap(), || false).unwrap();
        assert!(turns.complete);
        assert!(turns.rows.is_empty());
        assert_eq!(turns.total, 0);
        assert!(!sources.contains_key(&other));
        assert!(!sources.contains_key(&unrelated));

        let (sources, complete) = cache.scan(
            [root.clone()].into_iter(),
            keys.clone(),
            || false,
            Duration::ZERO,
        );
        assert!(!complete);
        assert_eq!(
            sources[&key].title.as_deref(),
            Some("Inventory aisle review")
        );

        fs::remove_file(project.join(format!("{}.jsonl", key.1))).unwrap();
        let (sources, complete) =
            cache.scan([root].into_iter(), keys, || false, Duration::from_secs(2));
        assert!(complete);
        assert!(!sources.contains_key(&key));
    }

    #[test]
    fn prompt_boundaries_skip_tool_results_and_repeated_reply_records() {
        let mut parser = TurnParser::default();
        let mut rows = Vec::new();
        let prompt = |text: &str| json!({"type":"user","message":{"content":text}});
        let reply =
            |id: &str| json!({"type":"assistant","message":{"id":id,"usage":{"output_tokens":10}}});
        parser.push(Tool::Claude, &prompt("First request"), &mut rows);
        parser.push(Tool::Claude, &reply("a"), &mut rows);
        parser.push(
            Tool::Claude,
            &json!({"type":"user","message":{"content":[
                {"type":"tool_result"}, {"type":"text","text":"Injected summary"}
            ]}}),
            &mut rows,
        );
        parser.push(Tool::Claude, &reply("b"), &mut rows);
        parser.push(Tool::Claude, &prompt("Second request"), &mut rows);
        parser.push(Tool::Claude, &reply("b"), &mut rows);
        parser.push(Tool::Claude, &reply("c"), &mut rows);
        assert_eq!(parser.prompts, ["First request", "Second request"]);
        assert_eq!(
            rows.iter().map(|row| row.prompt).collect::<Vec<_>>(),
            [1, 1, 2]
        );
        let event = codex_event("Editor context\n## My request for Codex: Summarize the count.");
        let title = "Summarize the count.".to_owned();
        assert_eq!(codex_prompt(&event), Some((true, title.clone(), title)));
    }

    /// Reads Codex records like a whole log, and gives its groups with the tools of each reply.
    fn codex_groups(records: &[Value]) -> Vec<(Option<String>, Vec<Vec<String>>)> {
        let mut parser = TurnParser::default();
        let mut rows = Vec::new();
        for record in records {
            parser.push(Tool::Codex, record, &mut rows);
        }
        let turns = finish_turns(rows, parser.prompts, true, false);
        let tools = |group: &PromptGroup| turns.rows[group.replies.clone()].to_vec();
        turns
            .groups
            .iter()
            .map(|group| {
                let tools = tools(group).into_iter().map(|row| row.tools).collect();
                (group.title.clone(), tools)
            })
            .collect()
    }

    fn codex_event(text: &str) -> Value {
        json!({"type":"event_msg","payload":{"type":"user_message","message":text}})
    }

    fn codex_item(parts: &[&str]) -> Value {
        let parts: Vec<_> = parts
            .iter()
            .map(|text| json!({"type":"input_text","text":text}))
            .collect();
        json!({"type":"response_item","payload":{"type":"message","role":"user","content":parts}})
    }

    fn codex_reply(input: u64) -> Value {
        json!({"type":"event_msg","payload":{"type":"token_count","info":{
            "last_token_usage":{"input_tokens":input,"output_tokens":0}}}})
    }

    #[test]
    fn codex_replies_name_the_tools_that_ran_before_them() {
        let call = |kind: &str, name: Value| json!({"type":"response_item","payload":{"type":kind,"name":name}});
        let groups = codex_groups(&[
            codex_event("Count the shelves"),
            call("function_call", "shell".into()),
            call("function_call", "shell".into()),
            call("custom_tool_call", "apply_patch".into()),
            call("web_search_call", Value::Null),
            call("function_call_output", "ignored".into()),
            codex_reply(10),
            codex_reply(20),
            // An empty count is not a reply, so the tools stay for the next one.
            call("function_call", "view_image".into()),
            codex_reply(0),
            codex_reply(30),
            call("function_call", "update_plan".into()),
            codex_event("Count the boxes"),
            codex_reply(40),
        ]);
        let first = ["shell", "apply_patch", "web_search"];
        assert_eq!(
            groups,
            [
                (
                    Some("Count the shelves".to_owned()),
                    vec![
                        first.into_iter().map(str::to_owned).collect(),
                        vec![],
                        vec!["view_image".to_owned()]
                    ]
                ),
                (Some("Count the boxes".to_owned()), vec![vec![]]),
            ]
        );
    }

    #[test]
    fn codex_prompts_are_read_from_either_record_and_counted_once() {
        let titles = |records: &[Value]| -> Vec<_> {
            let groups = codex_groups(records).into_iter();
            groups.map(|(title, _)| title.unwrap_or_default()).collect()
        };
        // Only the message to the model, with what Codex put before it.
        let own = [
            codex_item(&["# AGENTS.md instructions for C:/shop\n\nBe brief."]),
            codex_item(&["<environment_context>\n<cwd>C:/shop</cwd>\n</environment_context>"]),
            codex_item(&["Sort the", "shelves"]),
            codex_reply(10),
            codex_item(&["<turn_aborted>\nStopped\n</turn_aborted>"]),
            codex_reply(20),
            codex_item(&["continue"]),
            codex_reply(30),
            codex_item(&["continue"]),
            codex_reply(40),
        ];
        assert_eq!(titles(&own), ["Sort the shelves", "continue", "continue"]);
        // Both records in either order, with a reply or added context between them.
        let both = [
            codex_item(&["Sort the shelves"]),
            codex_event("Sort the shelves"),
            codex_item(&["<new_context>Added</new_context>"]),
            codex_reply(10),
            codex_event("continue"),
            codex_reply(20),
            codex_item(&["continue"]),
            codex_reply(30),
            codex_event("continue"),
            codex_item(&["continue"]),
            codex_reply(40),
        ];
        assert_eq!(titles(&both), ["Sort the shelves", "continue", "continue"]);
        // Newer versions say which parts were typed.
        let mut named = codex_item(&["<new_context>Added</new_context>", "<skill> is a tag"]);
        named["payload"]["internal_chat_message_metadata_passthrough"] =
            json!({"content_item_kinds":["context.new","user.text"]});
        assert_eq!(titles(&[named, codex_reply(10)]), ["<skill> is a tag"]);
    }

    #[test]
    fn claude_prompts_keep_all_typed_text_and_name_images() {
        let prompt =
            |content: Value| claude_prompt(&json!({"type":"user","message":{"content":content}}));
        let text = |text: &str| json!({"type":"text","text":text});
        let image = || json!({"type":"image","source":{}});
        for (content, title) in [
            (
                json!([text("Sort"), text("the shelves")]),
                Some("Sort the shelves"),
            ),
            (
                json!([
                    text("<ide_opened_file>The user opened a.rs</ide_opened_file>"),
                    text("<system-reminder>Be brief</system-reminder>\nSort the shelves"),
                    image(),
                    text("[Image: source: C:/shop/a.png]")
                ]),
                Some("Sort the shelves"),
            ),
            (
                "See [Image: source: C:/a.png] and [1]".into(),
                Some("See and [1]"),
            ),
            (json!([image()]), Some("[image]")),
            (json!([text(" "), image(), image()]), Some("[2 images]")),
            // These come from Claude Code itself.
            (json!([text("[Image: source: C:/shop/a.png]")]), None),
            (json!([text("[Request interrupted by user]")]), None),
            (
                json!([
                    text("<command-name>/sort</command-name>"),
                    text("Its body"),
                    image()
                ]),
                None,
            ),
            // Only that part is left out.
            (
                json!([text("Sort"), text("<command-name>/clear</command-name>")]),
                Some("Sort"),
            ),
            (
                json!([text("<system-reminder>Be brief"), text("Sort")]),
                Some("Sort"),
            ),
            (
                json!([text("<command-line> flags"), text("fail")]),
                Some("<command-line> flags fail"),
            ),
            ("<system-reminder>Be brief</system-reminder>".into(), None),
            (json!([{"type":"tool_result"}, image()]), None),
        ] {
            assert_eq!(prompt(content.clone()).as_deref(), title, "{content}");
        }
        assert_eq!(claude_prompt(&json!({"type":"user"})), None);
    }

    #[test]
    fn codex_names_the_images_of_a_prompt_in_both_records() {
        let event = |text: &str| {
            let mut event = codex_event(text);
            event["payload"]["images"] = json!([]);
            event["payload"]["local_images"] = json!(["C:/shop/a.png"]);
            event
        };
        let item = |text: &str| {
            let mut item = codex_item(&["<image name=[Image #1]>", "", "</image>", text]);
            item["payload"]["content"][1] = json!({"type":"input_image","image_url":"data:"});
            item
        };
        for (text, title) in [("", "[image]"), ("Sort this", "[image] Sort this")] {
            let found = |event| Some((event, text.to_owned(), title.to_owned()));
            assert_eq!(codex_prompt(&event(text)), found(true));
            assert_eq!(codex_prompt(&item(text)), found(false));
            // The two records can name a different number of images.
            let mut two = event(text);
            two["payload"]["local_images"] = json!(["a.png", "b.png"]);
            for records in [[two.clone(), item(text)], [item(text), two]] {
                let mut parser = TurnParser::default();
                let mut rows = Vec::new();
                for record in records.iter().chain([&codex_reply(1)]) {
                    parser.push(Tool::Codex, record, &mut rows);
                }
                let title = title.replace("[image]", "[2 images]");
                assert_eq!(parser.prompts, [title]);
            }
        }
    }

    #[test]
    fn blocks_are_left_out_wherever_a_character_ends() {
        for tag in ["ide_selection", "system-reminder", "b"] {
            // A tag that is cut off at any place, before characters of several bytes.
            for length in 0..=tag.len() + 1 {
                for start in ["<", "</"] {
                    for text in ["你好世界", "é你", "🦀🦀"] {
                        let name = &tag[..length.min(tag.len())];
                        let text = format!("{start}{name}{text}");
                        assert_eq!(after_blocks(&text, &[tag]), text);
                        let block = format!("<{tag}>{text}</{}> {text}", tag.to_uppercase());
                        assert_eq!(after_blocks(&block, &[tag]), text);
                    }
                }
            }
        }
        // Many blocks are left out in one pass.
        let blocks = "<b>1</b>\n".repeat(200_000);
        let started = Instant::now();
        assert_eq!(after_blocks(&(blocks + "Sort"), &["b"]), "Sort");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_stop_is_noticed_within_an_endless_line_and_the_scan_goes_on_there() {
        let line = LINE_LIMIT + (4 << 20);
        let data = [vec![b'x'; line as usize], b"\nsaved title\n".to_vec()].concat();
        let checks = Cell::new(0);
        let stop = || checks.replace(checks.get() + 1) > 3;
        let paused = for_reader(&data[..], 0, stop, |_| true).unwrap();
        assert!(!paused.done && paused.oversized);
        assert!(paused.next > LINE_LIMIT && paused.next < line);
        let mut lines = Vec::new();
        let rest = &data[paused.next as usize..];
        let done = for_reader(
            rest,
            paused.next,
            || false,
            |line| {
                lines.push(line.to_vec());
                true
            },
        )
        .unwrap();
        assert!(done.done);
        assert_eq!(lines.last().unwrap(), b"saved title\n");
    }

    #[test]
    fn a_compressed_log_is_read_up_to_a_limit() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let path = root.join("rollout.jsonl.zst");
        let mut file = zstd::stream::Encoder::new(File::create(&path).unwrap(), 1).unwrap();
        let blank = [vec![b' '; (1 << 20) - 1], vec![b'\n']].concat();
        for _ in 0..=dsh::EXPANDED_LIMIT >> 20 {
            io::Write::write_all(&mut file, &blank).unwrap();
        }
        file.finish().unwrap();
        let open = || File::open(&path).unwrap();
        let error = for_lines(open(), 0, || false, |_| true).err().unwrap();
        assert_eq!(read_error(&error, ""), TOO_LONG);
        // Coming back to a place in it can be stopped as well.
        let error = for_lines(open(), 1 << 20, || true, |_| true).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn codex_keeps_reasoning_in_output_and_skips_repeated_counters() {
        let mut parser = TurnParser::default();
        parser.codex(&json!({"type":"turn_context","payload":{"model":"gpt-5.4"}}));
        let usage = json!({"input_tokens":120,"cached_input_tokens":20,
                           "output_tokens":40,"reasoning_output_tokens":8});
        let record = json!({"type":"event_msg","payload":{"type":"token_count","info":{
            "last_token_usage":usage,"total_token_usage":usage
        }}});
        let turn = parser.codex(&record).unwrap();
        assert_eq!(
            (
                turn.input,
                turn.cache_read,
                turn.output,
                turn.reasoning,
                turn.total()
            ),
            (100, 20, 40, 8, 160)
        );
        assert_eq!(turn.model.as_deref(), Some("gpt-5.4"));
        assert!(
            parser
                .codex(&json!({"type":"event_msg","payload":{"type":"token_count","info":null}}))
                .is_none()
        );
        assert!(parser.codex(&record).is_none());
    }

    #[test]
    fn codex_keeps_a_baseline_across_last_only_and_total_only_records() {
        let mut parser = TurnParser::default();
        let mut event = json!({"type":"event_msg","payload":{"type":"token_count","info":{}}});
        let usage = |total, last| json!({"total_token_usage":total, "last_token_usage":last});
        event["payload"]["info"] =
            usage(json!({"input_tokens":90,"output_tokens":10}), Value::Null);
        assert_eq!(parser.codex(&event).unwrap().total(), 100);
        event["payload"]["info"] = usage(Value::Null, json!({"input_tokens":15,"output_tokens":5}));
        assert_eq!(parser.codex(&event).unwrap().total(), 20);
        event["payload"]["info"] = usage(
            json!({"input_tokens":120,"output_tokens":25,"cache_read_input_tokens":10}),
            Value::Null,
        );
        let turn = parser.codex(&event).unwrap();
        assert_eq!((turn.input, turn.cache_read, turn.total()), (5, 10, 25));
    }

    #[test]
    fn claude_counts_a_split_response_once_and_keeps_cache_tokens_separate() {
        let mut parser = TurnParser::default();
        let mut record = json!({"type":"assistant","uuid":"first","message":{
            "id":"reply-1","model":"claude-sonnet-4-6","usage":{
                "input_tokens":75,"output_tokens":35,"cache_read_input_tokens":12,
                "cache_creation_input_tokens":8
            }
        }});
        let mut rows = Vec::new();
        parser.push(Tool::Claude, &record, &mut rows);
        let turn = &rows[0];
        assert_eq!(
            (turn.input, turn.cache_read, turn.cache_write, turn.total()),
            (75, 12, 8, 130)
        );
        parser.push(Tool::Claude, &record, &mut rows);
        record["uuid"] = json!("second block");
        record["message"]["usage"]["output_tokens"] = json!(300);
        record["message"]["content"] = json!([{"type":"tool_use","name":"Read"}]);
        parser.push(Tool::Claude, &record, &mut rows);
        parser.push(Tool::Claude, &record, &mut rows);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].output, 300);
        assert_eq!(rows[0].tools, ["Read"]);
    }

    #[test]
    fn claude_prefers_split_input_to_the_whole_prompt_in_either_order() {
        let whole = json!({"type":"assistant","uuid":"whole","message":{
            "id":"reply","usage":{"input_tokens":95,"output_tokens":35}
        }});
        for (split_input, expected_input) in [(Some(75), 75), (Some(0), 0), (None, 95)] {
            let split = json!({"type":"assistant","uuid":"split","message":{
                "id":"reply","usage":{
                    "input_tokens":split_input,"output_tokens":300,"cache_read_input_tokens":12,
                    "cache_creation_input_tokens":8
                },"content":[{"type":"tool_use","name":"Read"}]
            }});
            for (first, second) in [(&whole, &split), (&split, &whole)] {
                let mut parser = TurnParser::default();
                let mut rows = Vec::new();
                for record in [first, first, second, second] {
                    parser.push(Tool::Claude, record, &mut rows);
                }
                assert_eq!(rows.len(), 1);
                let reply = &rows[0];
                assert_eq!(reply.input, expected_input);
                assert_eq!(reply.total(), u128::from(expected_input) + 300 + 12 + 8);
                assert_eq!(reply.tools, ["Read"]);
            }
        }
    }

    #[test]
    fn an_interrupted_home_lookup_continues_where_it_stopped() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let codex = config.codex_home.join("sessions");
        let claude = config.claude_home.join("projects");
        let ids: Vec<_> = (0..40).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        for (index, id) in ids.iter().enumerate() {
            for (folder, name) in [
                (&codex, format!("rollout-2026-12-01T00-00-00-{id}.jsonl")),
                (&claude, format!("{id}.jsonl")),
            ] {
                let folder = folder.join(format!("{index:02}"));
                fs::create_dir_all(&folder).unwrap();
                let title = json!({"type":"ai-title","aiTitle":format!("Title {index}")});
                fs::write(folder.join(name), format!("{title}\n")).unwrap();
            }
        }
        let keys: Vec<_> = [Tool::Codex, Tool::Claude]
            .into_iter()
            .flat_map(|tool| [0, 20, 39].map(|index| (tool, ids[index].clone())))
            .collect();
        let mut titles = TitleCache::default();
        // Each pass stops after about one source's folder list.
        let mut pass = || {
            let checks = std::cell::Cell::new(0);
            titles.scan_home(&config, keys.iter().cloned(), &Default::default(), || {
                checks.set(checks.get() + 1);
                checks.get() > 60
            })
        };
        let mut passes = 1;
        let mut catalog = pass();
        assert!(catalog.more_titles);
        while catalog.more_titles && passes < 10 {
            catalog = pass();
            passes += 1;
        }
        assert!(!catalog.more_titles);
        assert!(catalog.sources.values().all(|s| s.transcript.is_some()));
        for index in [0, 20, 39] {
            let source = &catalog.sources[&(Tool::Claude, ids[index].clone())];
            assert_eq!(source.title, Some(format!("Title {index}")));
        }
    }

    #[test]
    fn a_home_lookup_gets_through_long_files_that_keep_growing() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let ids: Vec<_> = (0..3).map(|_| uuid::Uuid::new_v4().to_string()).collect();
        let write = |path: PathBuf, title: Value| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let lines = "{\"type\":\"generated\"}\n".repeat(200);
            fs::write(path, format!("{lines}{title}\n")).unwrap();
        };
        let claude = config.claude_home.join("projects/generated");
        for id in &ids[..2] {
            let title = json!({"type":"ai-title","aiTitle":format!("Title {id}")});
            write(claude.join(format!("{id}.jsonl")), title);
        }
        write(
            config.codex_home.join("session_index.jsonl"),
            json!({"id":ids[2],"thread_name":format!("Title {}", ids[2])}),
        );
        let keys = [Tool::Claude, Tool::Claude, Tool::Codex];
        let keys: Vec<_> = keys.into_iter().zip(ids.iter().cloned()).collect();
        let mut titles = TitleCache::default();
        let mut named = 0;
        // Each pass stops within one file, and one session is written to in between.
        for _ in 0..20 {
            let checks = std::cell::Cell::new(0);
            let catalog =
                titles.scan_home(&config, keys.iter().cloned(), &Default::default(), || {
                    checks.set(checks.get() + 1);
                    checks.get() > 60
                });
            named = keys
                .iter()
                .filter(|key| catalog.sources[key].title == Some(format!("Title {}", key.1)))
                .count();
            let path = claude.join(format!("{}.jsonl", ids[0]));
            let mut log = fs::OpenOptions::new().append(true).open(path).unwrap();
            log.write_all(b"{\"type\":\"generated\"}\n").unwrap();
        }
        assert_eq!(named, 3);
    }

    #[test]
    fn buddy_and_dsh_titles_come_from_their_logs() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let write = |path: &str, rows: &[Value]| {
            let path = config.home.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
            let packed = has_extension(&path, "zstd");
            let bytes = zstd::stream::encode_all(text.as_bytes(), 1).unwrap();
            fs::write(path, if packed { bytes } else { text.into_bytes() }).unwrap();
        };
        let named = |title: &str| json!({"type":"ai-title","aiTitle":title});
        write(
            ".codebuddy/projects/shop/first.jsonl",
            &[named("Sort"), named("Sort shelves")],
        );
        let custom = json!({"type":"custom-title","customTitle":"My shelves"});
        write(
            ".workbuddy/projects/shop/second.jsonl",
            &[custom, named("Sort shelves")],
        );
        let header = json!({"type":"session","id":"third"});
        let title = |title: &str| json!({"type":"session/title","data":{"title":title}});
        let dsh = ".dsh/sessions/shop/a";
        write(
            &format!("{dsh}/session.jsonl"),
            &[header.clone(), title("Count"), title("")],
        );
        let keys = [
            (Tool::CodeBuddy, "first".to_owned()),
            (Tool::WorkBuddy, "second".to_owned()),
            (Tool::Dsh, "third".to_owned()),
        ];
        let mut cache = TitleCache::default();
        let mut titles = || {
            let wanted = keys.iter().cloned();
            let found = cache.scan_home(&config, wanted, &Default::default(), || false);
            assert!(!found.more_titles);
            keys.clone()
                .map(|key| found.sources[&key].title.clone().unwrap())
        };
        assert_eq!(titles(), ["Sort shelves", "My shelves", "Count"]);
        // A newer log in the same folder takes over.
        write(
            &format!("{dsh}/session.v2.jsonl.zstd"),
            &[header, title("Count boxes")],
        );
        assert_eq!(titles(), ["Sort shelves", "My shelves", "Count boxes"]);
    }

    #[test]
    fn a_subagent_of_workbuddy_belongs_to_the_conversation_beside_it() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let ids = ["chat", "helper", "nested", "stray"];
        let projects = config.home.join(".workbuddy/projects/shop");
        for (file, id) in [
            ("chat.jsonl", "chat"),
            ("chat/subagents/agent-1.jsonl", "helper"),
            ("chat/subagents/team/agent-2.jsonl", "nested"),
            // The conversation of this one is not known.
            ("gone/subagents/agent-3.jsonl", "stray"),
        ] {
            let path = projects.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, format!("{}\n", json!({"sessionId": id}))).unwrap();
        }
        let keys = ids.map(|id| (Tool::WorkBuddy, id.to_owned()));
        let catalog = TitleCache::default().scan_home(
            &config,
            keys.iter().cloned(),
            &Default::default(),
            || false,
        );
        let parents = keys.map(|key| catalog.sources[&key].parent.clone());
        let chat = Some("chat".to_owned());
        assert_eq!(parents, [None, chat.clone(), chat, None]);
    }

    // Elsewhere a locked file can still be read.
    #[cfg(windows)]
    #[test]
    fn titles_in_a_file_that_is_locked_for_a_moment_are_read_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let id = uuid::Uuid::new_v4().to_string();
        let claude = config
            .claude_home
            .join(format!("projects/generated/{id}.jsonl"));
        let codex = config.codex_home.join("session_index.jsonl");
        let write = |path: &Path, line: Value| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{line}\n")).unwrap();
        };
        write(&claude, json!({"type":"ai-title","aiTitle":"Generated"}));
        write(&codex, json!({"id":id,"thread_name":"Generated"}));
        // The first lock lets nobody open the file. The second one fails only the reads.
        for (tool, path, share) in [
            (Tool::Claude, &claude, false),
            (Tool::Claude, &claude, true),
            (Tool::Codex, &codex, false),
            (Tool::Codex, &codex, true),
        ] {
            let key = (tool, id.clone());
            let read = |titles: &mut TitleCache| {
                let catalog = titles.scan_home(
                    &config,
                    [key.clone()].into_iter(),
                    &Default::default(),
                    || false,
                );
                let named = catalog.sources[&key].title.as_deref() == Some("Generated");
                (named, catalog.more_titles)
            };
            let lock = || {
                let mut options = fs::OpenOptions::new();
                options.read(true).write(true);
                if !share {
                    options.share_mode(0);
                }
                let file = options.open(path).unwrap();
                if share {
                    file.lock().unwrap();
                }
                file
            };
            let mut titles = TitleCache::default();
            let locked = lock();
            assert_eq!(read(&mut titles), (false, true));
            drop(locked);
            assert_eq!(read(&mut titles), (true, false));

            // A file that stays locked asks for a few attempts and is read with a later scan.
            let mut titles = TitleCache::default();
            let locked = lock();
            let pending = [0; 4].map(|_| read(&mut titles).1);
            assert_eq!(pending, [true, true, false, false]);
            drop(locked);
            assert_eq!(read(&mut titles), (true, false));
        }
    }

    #[test]
    fn retained_codex_titles_skip_live_and_ambiguous_id_matches() {
        let home = tempfile::tempdir().unwrap();
        let live_id = "4f5aea05-a01b-49b0-8d13-42f88c390af1";
        let retained_id = "5687452b-8905-491f-9990-401988ad71be";
        let duplicate_id = "fcf448a0-6a86-4d61-836b-b5141492941f";
        let names = [
            (live_id, "Active"),
            (retained_id, "Saved"),
            (duplicate_id, "Ambiguous"),
        ]
        .map(|(id, title)| json!({"id":id,"thread_name":title}).to_string())
        .join("\n");
        fs::write(home.path().join("session_index.jsonl"), names).unwrap();
        let live_key = (Tool::Codex, live_id.to_owned());
        let retained_key = (Tool::Codex, format!("rollout-fixture-{retained_id}"));
        let mut live = BTreeMap::from([(live_key.clone(), SessionSource::default())]);
        let mut retained: Sources = [
            retained_key.clone(),
            (
                Tool::Codex,
                format!("rollout-fixture-{}", live_id.to_uppercase()),
            ),
            (Tool::Codex, duplicate_id.to_owned()),
            (Tool::Codex, format!("rollout-fixture-{duplicate_id}")),
        ]
        .into_iter()
        .map(|key| (key, SessionSource::default()))
        .collect();
        CodexTitles::default().scan(
            home.path(),
            &mut live,
            &mut retained,
            &Default::default(),
            || false,
        );
        assert_eq!(live[&live_key].title.as_deref(), Some("Active"));
        assert_eq!(retained[&retained_key].title.as_deref(), Some("Saved"));
        assert!(retained.values().all(|source| source.transcript.is_none()));
        assert!(
            retained
                .iter()
                .filter(|(key, _)| **key != retained_key)
                .all(|(_, source)| source.title.is_none())
        );
    }

    #[test]
    fn a_codex_name_loses_the_links_to_its_files() {
        let link = "[@plan [v2].md](file:///C:/shop/plan.md)";
        for (name, title) in [
            (
                "[@plan.md](file:///C:/shop/plan.md) Sort  [@a](file://b)the shelves",
                Some("Sort the shelves"),
            ),
            ("[@plan.md](file:///C:/shop/plan.md)", None),
            (
                "Ask [@sam] about [x](file://y) [@",
                Some("Ask [@sam] about [x](file://y) [@"),
            ),
            (link, Some(link)),
        ] {
            assert_eq!(thread_title(name).as_deref(), title, "{name}");
        }
    }

    #[test]
    fn a_compressed_codex_log_is_read_once_the_log_itself_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let folder = config.codex_home.join("sessions/2026/12/14");
        fs::create_dir_all(&folder).unwrap();
        let id = "rollout-2026-12-14T00-00-00-990e64b1-34cd-4188-9d9c-c0938e23ef10";
        let text = [codex_event("Sort the shelves"), codex_reply(10)]
            .map(|row| row.to_string() + "\n")
            .concat();
        let log = folder.join(format!("{id}.jsonl"));
        let archive = folder.join(format!("{id}.jsonl.zst"));
        fs::write(
            &archive,
            zstd::stream::encode_all(text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        fs::write(&log, &text).unwrap();
        let key = (Tool::Codex, id.to_owned());
        let source = || {
            let keys = [key.clone()].into_iter();
            let mut found =
                TitleCache::default().scan_home(&config, keys, &Default::default(), || false);
            found.sources.remove(&key).unwrap().transcript.unwrap()
        };
        assert!(source().path.ends_with(log.file_name().unwrap()));
        fs::remove_file(&log).unwrap();
        let found = source();
        assert!(found.path.ends_with(archive.file_name().unwrap()));
        let turns = read_turns(&found, || false).unwrap();
        assert_eq!(turns.groups[0].title.as_deref(), Some("Sort the shelves"));
        assert_eq!((turns.total, turns.complete), (10, true));
    }

    #[test]
    fn codex_threads_give_the_model_effort_and_reviews_from_new_and_old_databases() {
        let home = tempfile::tempdir().unwrap();
        let guardian = r#"{"subagent":{"other":"guardian"}}"#;
        sqlite::write_fixture(
            &home.path().join("state_7.sqlite"),
            &[
                "CREATE TABLE threads (id TEXT, name TEXT, title TEXT, thread_source TEXT, \
                 source TEXT, model TEXT, reasoning_effort TEXT)",
                "INSERT INTO threads VALUES ('plain', NULL, 'Sort the shelves', 'user', 'cli', \
                 'gpt-5.5', 'high')",
                "INSERT INTO threads VALUES ('review', NULL, 'Review', 'guardian_review', '', \
                 'gpt-5.5-mini', NULL)",
                &format!(
                    "INSERT INTO threads VALUES ('asked', '', 'Asked', 'user', '{guardian}', '', '')"
                ),
            ],
        );
        sqlite::write_fixture(
            &home.path().join("state_4.sqlite"),
            &[
                "CREATE TABLE threads (id TEXT, title TEXT, source TEXT)",
                &format!("INSERT INTO threads VALUES ('old', 'Old review', '{guardian}')"),
                "INSERT INTO threads VALUES ('plain', 'Older title', 'cli')",
            ],
        );
        let mut sources: Sources = ["plain", "review", "asked", "old"]
            .map(|id| ((Tool::Codex, id.to_owned()), SessionSource::default()))
            .into();
        CodexTitles::default().scan(
            home.path(),
            &mut sources,
            &mut Sources::new(),
            &Default::default(),
            || false,
        );
        let source = |id: &str| &sources[&(Tool::Codex, id.to_owned())];
        assert_eq!(source("plain").title.as_deref(), Some("Sort the shelves"));
        assert_eq!(source("plain").setup.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(source("plain").setup.effort.as_deref(), Some("high"));
        let reviews = ["plain", "review", "asked", "old"].map(|id| source(id).review);
        assert_eq!(reviews, [false, true, false, true]);
        assert_eq!(source("old").title.as_deref(), Some("Old review"));
        assert_eq!(source("old").setup, Setup::default());
    }

    #[test]
    fn the_title_pass_keeps_the_settings_of_the_last_own_reply() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let folder = config.claude_home.join("projects").join("generated");
        fs::create_dir_all(&folder).unwrap();
        let id = "990e64b1-34cd-4188-9d9c-c0938e23ef10";
        let reply = |model: &str, sidechain: bool| {
            json!({"type":"assistant","isSidechain":sidechain,"effort":"medium",
                   "message":{"role":"assistant","model":model}})
        };
        let rows = [
            json!({"type":"ai-title","aiTitle":"Generated name"}),
            reply("claude-haiku-4-5", false),
            reply("claude-opus-4-7", false),
            reply("claude-sonnet-5", true),
            reply("<synthetic>", false),
            json!({"type":"user","message":{"role":"user","content":"Say \"assistant\""}}),
        ];
        let text = rows.map(|row| row.to_string()).join("\n") + "\n";
        fs::write(folder.join(format!("{id}.jsonl")), text).unwrap();
        let key = (Tool::Claude, id.to_owned());
        let catalog = TitleCache::default().scan_home(
            &config,
            [key.clone()].into_iter(),
            &Default::default(),
            || false,
        );
        let source = &catalog.sources[&key];
        assert_eq!(source.title.as_deref(), Some("Generated name"));
        assert_eq!(source.setup.model.as_deref(), Some("claude-opus-4-7"));
        assert_eq!(source.setup.effort.as_deref(), Some("medium"));
    }

    #[test]
    fn a_compressed_claude_transcript_is_read_like_the_log_itself() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let folder = config.claude_home.join("projects").join("generated");
        fs::create_dir_all(&folder).unwrap();
        let id = "990e64b1-34cd-4188-9d9c-c0938e23ef10";
        let usage = json!({"input_tokens":7,"output_tokens":2});
        let rows = [
            json!({"type":"ai-title","aiTitle":"Generated name"}),
            json!({"type":"assistant","requestId":"r1","message":{"id":"m1","role":"assistant",
                   "model":"claude-opus-4-7","usage":usage}}),
        ];
        let text = rows.map(|row| row.to_string()).join(
            "
",
        ) + "
";
        let log = folder.join(format!("{id}.jsonl"));
        let archive = folder.join(format!("{id}.jsonl.zst"));
        fs::write(
            &archive,
            zstd::stream::encode_all(text.as_bytes(), 1).unwrap(),
        )
        .unwrap();
        fs::write(&log, &text).unwrap();
        let key = (Tool::Claude, id.to_owned());
        let mut cache = TitleCache::default();
        let mut source = || {
            let keys = [key.clone()].into_iter();
            let mut catalog = cache.scan_home(&config, keys, &Default::default(), || false);
            catalog.sources.remove(&key).unwrap()
        };
        let own = source();
        assert!(
            own.transcript
                .as_ref()
                .unwrap()
                .path
                .ends_with(log.file_name().unwrap())
        );
        fs::remove_file(&log).unwrap();
        let compressed = source();
        let transcript = compressed.transcript.as_ref().unwrap();
        assert!(transcript.path.ends_with(archive.file_name().unwrap()));
        assert_eq!(
            (&compressed.title, &compressed.setup),
            (&own.title, &own.setup)
        );
        assert_eq!(compressed.title.as_deref(), Some("Generated name"));
        let turns = read_turns(transcript, || false).unwrap();
        assert_eq!((turns.rows.len(), turns.rows[0].total()), (1, 9));
        assert!(turns.complete);
        // Nothing is added to it any more.
        assert!(transcript.live(Utc::now(), None).is_err());
        // One that was cut off is not shown as a whole session.
        let whole = fs::read(&archive).unwrap();
        fs::write(&archive, &whole[..whole.len() / 2]).unwrap();
        assert!(read_turns(source().transcript.as_ref().unwrap(), || false).is_err());
    }

    #[test]
    fn a_reply_that_is_still_being_written_keeps_the_settings_of_the_one_before() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let folder = config.claude_home.join("projects").join("generated");
        fs::create_dir_all(&folder).unwrap();
        let id = "990e64b1-34cd-4188-9d9c-c0938e23ef10";
        let path = folder.join(format!("{id}.jsonl"));
        let key = (Tool::Claude, id.to_owned());
        let reply = |model: &str, effort: &str| {
            let message = json!({"role":"assistant","model":model});
            json!({"type":"assistant","effort":effort,"message":message}).to_string() + "\n"
        };
        let first = reply("claude-opus-4-7", "medium");
        let second = reply("claude-sonnet-5", "high");
        let mut cache = TitleCache::default();
        let mut settings = |text: String| {
            fs::write(&path, text).unwrap();
            let catalog = cache.scan_home(
                &config,
                [key.clone()].into_iter(),
                &Default::default(),
                || false,
            );
            let setup = catalog.sources[&key].setup.clone();
            (setup.model.unwrap(), setup.effort.unwrap())
        };
        let cut = &second[..second.len() - 12];
        let before = settings(first.clone() + cut);
        assert_eq!(before, ("claude-opus-4-7".into(), "medium".into()));
        let after = settings(first + &second);
        assert_eq!(after, ("claude-sonnet-5".into(), "high".into()));
    }

    #[test]
    fn a_long_log_is_read_to_its_end_or_not_shown() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("long.jsonl");
        let mut source = Transcript {
            tool: Tool::Codex,
            root: path.parent().unwrap().to_owned(),
            path: path.clone(),
            modified: None,
            len: 0,
            backing: Backing::Jsonl,
        };
        // More than 128 MiB, most of it between two replies.
        let mut file = io::BufWriter::new(File::create(&path).unwrap());
        let mut gap = vec![b' '; 1024 * 1024];
        *gap.last_mut().unwrap() = b'\n';
        writeln!(file, "{}", codex_reply(1)).unwrap();
        for _ in 0..129 {
            file.write_all(&gap).unwrap();
        }
        writeln!(file, "{}", codex_reply(2)).unwrap();
        file.into_inner().unwrap();
        assert!(source.refresh_stamp());
        let turns = read_turns(&source, || false).unwrap();
        assert_eq!((turns.total, turns.complete), (3, true));

        let mut file = io::BufWriter::new(File::create(&path).unwrap());
        let reply = codex_reply(1).to_string();
        for _ in 0..=TURN_LIMIT {
            writeln!(file, "{reply}").unwrap();
        }
        file.into_inner().unwrap();
        assert_eq!(read_turns(&source, || false).err(), Some(TOO_LONG));
    }

    #[test]
    fn an_entry_over_the_limit_is_named_as_the_reason() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let path = root.join("generated.jsonl");
        let line = json!({"type":"user","message":{"content":"x".repeat(LINE_LIMIT as usize)}});
        fs::write(&path, format!("{line}\n")).unwrap();
        let mut source = Transcript {
            tool: Tool::Claude,
            path,
            root,
            modified: None,
            len: 0,
            backing: Backing::Jsonl,
        };
        assert!(source.refresh_stamp());
        assert_eq!(
            read_turns(&source, || false).err(),
            Some("A transcript entry exceeds the 16 MiB limit. Session details cannot be loaded.")
        );
    }

    #[test]
    fn prompt_start_stays_on_the_first_operation_when_a_reply_arrives() {
        let first = DateTime::from_timestamp(1_700_000_000, 0).unwrap();
        let reply = DateTime::from_timestamp(1_700_000_010, 0).unwrap();
        let operation = Turn {
            time: Some(first),
            prompt: 1,
            operation: Some(Operation::CacheWarm),
            ..Turn::default()
        };
        let response = Turn {
            time: Some(reply),
            prompt: 1,
            input: 17,
            ..Turn::default()
        };
        let before = finish_turns(
            vec![operation.clone()],
            vec!["Generated prompt".into()],
            true,
            true,
        );
        let after = finish_turns(
            vec![operation, response],
            vec!["Generated prompt".into()],
            true,
            true,
        );
        assert_eq!(before.groups[0].started_at, Some(first));
        assert_eq!(after.groups[0].started_at, Some(first));
        assert_eq!(after.groups[0].reply_count, 1);
    }

    #[test]
    fn session_detail_id_uses_only_the_first_codex_metadata_record() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join("generated-rollout.jsonl");
        let canonical_id = "12345678-abcd-4abc-8234-000000000001";
        let later_id = "12345678-abcd-4abc-8234-000000000002";
        for (tool, first_id, expected) in [
            (Tool::Codex, format!(" {canonical_id} "), Some(canonical_id)),
            (Tool::Codex, "malformed first record".into(), None),
            (Tool::Claude, canonical_id.into(), None),
        ] {
            let contents = [first_id.as_str(), later_id]
                .map(|id| json!({"type":"session_meta", "payload":{"id":id}}).to_string())
                .join("\n");
            fs::write(&path, contents).unwrap();
            let source = Transcript {
                tool,
                path: path.clone(),
                root: root.clone(),
                modified: None,
                len: 0,
                backing: Backing::Jsonl,
            };
            let result = read_turns(&source, || false).unwrap();
            assert_eq!(result.canonical_session_id.as_deref(), expected);
            assert!(result.rows.is_empty());
        }
    }

    #[test]
    fn a_missing_transcript_is_a_recoverable_error() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let source = Transcript {
            tool: Tool::Codex,
            path: root.join(format!(
                "token-monitor-missing-{}.jsonl",
                std::process::id()
            )),
            root,
            modified: None,
            len: 0,
            backing: Backing::Jsonl,
        };
        assert_eq!(
            read_turns(&source, || false).err(),
            Some("Transcript not found on this machine.")
        );
    }
}
