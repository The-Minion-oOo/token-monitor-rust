pub(crate) use crate::calendar::activity_start;
use crate::profile_json::{self, DirectoryLock};
use crate::scanner_report::{Counters, ModelReport};
use crate::transcripts::ClaudeSession;
use crate::usage::opencode_claims::OpenCodeClaims;
use crate::usage::{
    ByTool, Session, Snapshot, Tokens, Tool, codex_work, dashboard_token_parts, empty_tool_counts,
    kept,
};
use chrono::{Datelike, Days, NaiveDate};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const ARCHIVE_PREFIX: &str = "history-v1-";
const LOCK_FILE: &str = "write.lock";
const TODAY_FILE: &str = "today.json";
const MODELS_FILE: &str = "models.json";
const STAGING_FILE: &str = "pending.tmp";
/// What is known of the sessions that the scanner can move to another day.
const SETTLED_FILE: &str = "settled.json";
/// The folders of deleted worktrees and the projects they belong to.
pub(crate) const PROJECT_ROOTS_FILE: &str = "project-roots.json";
const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const RETAIN_DAYS: u64 = 400;
const RETAINED_SESSIONS_LIMIT: usize = 50_000;
const RETAINED_SAMPLES_LIMIT: usize = 250_000;
const RETAINED_READ_LIMIT: u64 = 256 * 1024 * 1024;
/// The first day of the recent history. It holds the last 30 days and the day before them, which
/// the oldest one is compared with.
pub fn window_start(through: NaiveDate) -> NaiveDate {
    let rolling = through
        .checked_sub_days(Days::new(30))
        .unwrap_or(NaiveDate::MIN);
    rolling.min(through.with_day(1).unwrap_or(through))
}

#[derive(Clone, Copy, Debug)]
pub struct DailyTotal {
    pub day: NaiveDate,
    pub tokens: ByTool<u64>,
    pub(crate) parts: [u64; 4],
}

impl DailyTotal {
    pub(crate) fn new(day: NaiveDate, tokens: ByTool<u64>) -> Self {
        Self {
            day,
            tokens,
            parts: [0; 4],
        }
    }
}

#[derive(Clone, Debug)]
pub struct History {
    pub through: NaiveDate,
    pub days: Arc<[DailyTotal]>,
    /// The tools that are switched off. Their days stay, but ranges of days leave them out.
    pub untracked: BTreeSet<Tool>,
}

pub(crate) struct ActivityArchive {
    pub history: History,
    pub active_dates: Option<Box<[NaiveDate]>>,
    pub rolling_complete: bool,
}

impl History {
    pub(crate) fn daily(&self, date: NaiveDate) -> Option<&DailyTotal> {
        self.days
            .binary_search_by_key(&date, |row| row.day)
            .ok()
            .map(|index| &self.days[index])
    }
}

pub(crate) const MAX_SHARED_SESSIONS: usize = 16_384;

pub(crate) enum SessionDayError {
    Unavailable,
    TooLarge,
}

pub(crate) struct SessionDay {
    pub totals: DailyTotal,
    pub sessions: Vec<SessionCount>,
}

#[derive(Clone)]
pub(crate) struct SessionCount {
    pub tool: Tool,
    pub identity: [u8; 32],
    pub tokens: u64,
    pub title_key: Option<[u8; 32]>,
    pub facts: SessionFacts,
}

/// What another device may show about a session beside its tokens.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SessionFacts {
    pub started_ms: Option<i64>,
    pub last_active_ms: Option<i64>,
    /// The session that started this one.
    pub parent: Option<[u8; 32]>,
    pub usd: f64,
    /// The tokens without a known price.
    pub unpriced: u64,
    pub models: BTreeMap<String, u64>,
    pub project: Option<String>,
    /// Unless the tool only says how many tokens there were.
    pub kinds: Option<Tokens>,
    pub calls: Option<u64>,
    pub timed: Counters,
}

pub(crate) fn session_identity(id: &str) -> [u8; 32] {
    Sha256::digest(id.as_bytes()).into()
}

impl SessionFacts {
    fn read(session: &Session) -> Self {
        let tokens = session.total();
        let cost = &session.local_cost;
        // A scan without folders has no prices either. LM Studio is free.
        let known = cost.usd > 0.0 || cost.unpriced > 0 || session.tool == Tool::LmStudio;
        let beyond = tokens.saturating_sub(session.tokens.total());
        Self {
            started_ms: session.metadata.started_ms,
            last_active_ms: session.last_active_ms,
            parent: session.metadata.parent.as_deref().map(session_identity),
            usd: cost.usd,
            unpriced: if known {
                cost.unpriced.saturating_add(beyond).min(tokens)
            } else {
                tokens
            },
            models: (session.models.iter())
                .map(|(model, tokens)| (model.clone(), tokens.total()))
                .filter(|(_, tokens)| *tokens > 0)
                .collect(),
            project: session.projects.first().cloned(),
            kinds: session.native_total.is_none().then_some(session.tokens),
            calls: session.recorded_calls,
            timed: session.metadata.timed,
        }
    }
}

/// The sessions of the days before today, and what the same scan told about today and all time.
#[derive(Default)]
pub(crate) struct SharedDays {
    pub prior: Vec<SessionDay>,
    pub known: BTreeMap<(Tool, [u8; 32]), (u64, SessionFacts)>,
    /// The projects of all time, when they are shared.
    pub projects: Option<crate::hub::projects::ProjectReport>,
}

impl SharedDays {
    pub(crate) fn new(
        prior: Vec<SessionDay>,
        today: &Snapshot,
        projects: Option<crate::hub::projects::ProjectReport>,
    ) -> Self {
        let known = today.sessions.iter().map(|session| {
            let key = (session.tool, session_identity(&session.id));
            (key, (session.total(), SessionFacts::read(session)))
        });
        Self {
            prior,
            known: known.collect(),
            projects,
        }
    }

    /// Adds the price and the project that the last full scan knew to a session of today.
    fn complete(&self, session: &mut SessionCount) {
        let Some((tokens, known)) = self.known.get(&(session.tool, session.identity)) else {
            return;
        };
        let facts = &mut session.facts;
        facts.project.clone_from(&known.project);
        if let Some(newer) = session.tokens.checked_sub(*tokens) {
            facts.usd = known.usd;
            facts.unpriced = known.unpriced + newer;
        }
    }
}

impl SessionDay {
    pub(crate) fn today(
        snapshot: &Snapshot,
        shared: &SharedDays,
        tracks: impl Fn(Tool) -> bool,
        room: &mut usize,
    ) -> Option<Self> {
        let totals = DailyTotal::new(
            snapshot.day,
            Tool::ALL.map(|tool| snapshot.tools.get(&tool).map_or(0, |tokens| tokens.total())),
        );
        let mut day = Self::from_scan(snapshot, totals, room, tracks)?;
        for session in &mut day.sessions {
            shared.complete(session);
        }
        Some(day)
    }

    /// A day of the ranges that a Hub gets. Those leave out the tools that are switched off.
    fn from_scan(
        snapshot: &Snapshot,
        mut totals: DailyTotal,
        room: &mut usize,
        tracks: impl Fn(Tool) -> bool,
    ) -> Option<Self> {
        for tool in Tool::ALL.into_iter().filter(|&tool| !tracks(tool)) {
            totals.tokens[tool.index()] = 0;
        }
        let mut sessions = Vec::new();
        for session in snapshot.sessions.iter().filter(|row| tracks(row.tool)) {
            let tokens = session.total();
            if tokens > 0 {
                *room = room.checked_sub(1)?;
                sessions.push(SessionCount {
                    tool: session.tool,
                    identity: session_identity(&session.id),
                    tokens,
                    facts: SessionFacts::read(session),
                    title_key: crate::transcripts::title_key(session.tool, &session.id),
                });
            }
        }
        Some(Self { totals, sessions })
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Scope {
    source_key: String,
    timezone: String,
}

#[derive(Serialize, Deserialize)]
struct Scoped<T> {
    scope: Scope,
    value: T,
}

#[derive(Serialize, Deserialize)]
struct Today<T> {
    scanner_key: String,
    snapshot: T,
}

type Parts = [u64; 4];

fn load_session_parts<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, Parts>, D::Error> {
    let raw = <&RawValue>::deserialize(input)?;
    // Ignore malformed optional evidence without buffering its contents as a value tree.
    let fields: BTreeMap<String, &RawValue> = serde_json::from_str(raw.get()).unwrap_or_default();
    Ok(fields
        .into_iter()
        .filter_map(|(session, parts)| Some((session, serde_json::from_str(parts.get()).ok()?)))
        .collect())
}

fn load_unattributed_parts<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Option<Parts>, D::Error> {
    let raw = <&RawValue>::deserialize(input)?;
    Ok(serde_json::from_str(raw.get()).ok())
}

#[derive(Default, Serialize, Deserialize)]
struct ToolDay {
    sessions: BTreeMap<String, u64>,
    unattributed: u64,
    #[serde(
        default,
        deserialize_with = "load_session_parts",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    session_parts: BTreeMap<String, Parts>,
    #[serde(
        default,
        deserialize_with = "load_unattributed_parts",
        skip_serializing_if = "Option::is_none"
    )]
    unattributed_parts: Option<Parts>,
}

impl ToolDay {
    fn total(&self, sources: &Sources) -> io::Result<(u64, Parts)> {
        let mut total = self.unattributed;
        let mut parts = matched_parts(self.unattributed_parts, total).unwrap_or_default();
        for (id, &value) in self.sessions.iter().filter(|(id, _)| sources.counts(id)) {
            total = total.checked_add(value).ok_or_else(invalid)?;
            if let Some(observed) = matched_parts(self.session_parts.get(id).copied(), value) {
                add_parts(&mut parts, observed)?;
            }
        }
        Ok((total, parts))
    }

    fn clear_parts(&mut self) {
        self.session_parts.clear();
        self.unattributed_parts = None;
    }
}

fn matched_parts(parts: Option<Parts>, total: u64) -> Option<Parts> {
    parts.filter(|parts| parts.iter().copied().try_fold(0_u64, u64::checked_add) == Some(total))
}

fn add_parts(parts: &mut Parts, addition: Parts) -> io::Result<()> {
    for (current, amount) in parts.iter_mut().zip(addition) {
        *current = current.checked_add(amount).ok_or_else(invalid)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Day {
    day: NaiveDate,
    tools: BTreeMap<Tool, ToolDay>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    cursor: BTreeMap<String, ToolDay>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    antigravity: BTreeMap<String, ToolDay>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    amp: BTreeMap<String, ToolDay>,
    /// Tokscale up to 4.24.0 could count two copies of an Amp thread. Days without this mark may
    /// hold both.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    amp_counted_once: bool,
}

/// These tools keep the whole usage of a session in one record. The scanner can move that record
/// to another day, as when the session goes on or a new version dates it better.
const ONE_RECORD: [Tool; 5] = [Tool::Zed, Tool::Amp, Tool::Mistral, Tool::Droid, Tool::Fx];

type SessionKey = (Tool, String);
type DaySessions = BTreeMap<SessionKey, u64>;

/// What a scan found on one day in the tools of `ONE_RECORD`.
fn one_record_sessions(snapshot: &Snapshot) -> DaySessions {
    snapshot
        .sessions
        .iter()
        .filter(|row| ONE_RECORD.contains(&row.tool) && row.total() > 0)
        .map(|row| ((row.tool, row.id.clone()), row.total()))
        .collect()
}

#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
struct SavedDay {
    /// A tuple can't name a field in JSON, so these are written as a list.
    #[serde(serialize_with = "write_rows", deserialize_with = "read_rows")]
    sessions: DaySessions,
    amp_counted_once: bool,
}

fn write_rows<S: serde::Serializer>(rows: &DaySessions, output: S) -> Result<S::Ok, S::Error> {
    output.collect_seq(rows)
}

fn read_rows<'de, D: serde::Deserializer<'de>>(input: D) -> Result<DaySessions, D::Error> {
    Ok(Vec::deserialize(input)?.into_iter().collect())
}

/// What was saved of the tools of `ONE_RECORD` when moved sessions were last looked for. A
/// session that a scan has put on another day since then has no tokens on that day here, so that
/// a quit or midnight in between can't make it count twice.
#[derive(Clone, Default, Deserialize, PartialEq, Serialize)]
struct Settled {
    amp: Option<String>,
    days: BTreeMap<NaiveDate, SavedDay>,
}

impl Settled {
    fn knows(&self, session: &SessionKey) -> bool {
        let mut days = self.days.values();
        days.any(|day| day.sessions.contains_key(session))
    }
}

#[derive(Clone, Default)]
pub struct Sources {
    pub cursor: Option<String>,
    pub antigravity: Option<String>,
    pub amp: Option<String>,
    /// Tools whose new usage is not saved. What was saved before still counts.
    pub untracked: BTreeSet<Tool>,
    /// The tasks of ChatGPT that count. The others are hidden, or Codex logs them itself.
    pub codex_work: BTreeSet<String>,
}

impl Sources {
    fn tracks(&self, tool: Tool) -> bool {
        !self.untracked.contains(&tool)
    }

    fn counts(&self, session: &str) -> bool {
        codex_work::thread(session).is_none() || self.codex_work.contains(session)
    }
}

/// A Claude Code session that OpenCode ran. Both tools saved it, and it counts once.
pub(crate) struct Claim {
    pub session: ClaudeSession,
    /// The current scan counts it under OpenCode, not under Claude.
    pub by_opencode: bool,
}

fn source_day<'day>(
    days: &'day mut BTreeMap<String, ToolDay>,
    key: Option<&str>,
    observed: bool,
) -> Option<&'day mut ToolDay> {
    key.filter(|&key| observed || days.contains_key(key))
        .map(|key| days.entry(key.to_owned()).or_default())
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid local usage state")
}

// Another app version or source set can still read this file, so it stays in place.
fn foreign() -> io::Error {
    io::Error::other("Local usage state has another format or scope")
}

fn checked_tokens(tokens: &Tokens) -> io::Result<u64> {
    [
        tokens.input,
        tokens.output,
        tokens.cache_read,
        tokens.cache_write,
        tokens.reasoning,
    ]
    .into_iter()
    .try_fold(0_u64, u64::checked_add)
    .ok_or_else(invalid)
}

impl Day {
    fn matching_tools<'day>(
        &'day self,
        sources: &'day Sources,
    ) -> impl Iterator<Item = (&'day Tool, &'day ToolDay)> {
        let scoped = [
            (&Tool::Cursor, &sources.cursor, &self.cursor),
            (&Tool::Antigravity, &sources.antigravity, &self.antigravity),
            (&Tool::Amp, &sources.amp, &self.amp),
        ]
        .into_iter()
        .filter_map(|(tool, source, days)| Some((tool, days.get(source.as_ref()?)?)));
        self.tools.iter().chain(scoped)
    }

    fn total(&self, sources: &Sources) -> io::Result<DailyTotal> {
        let mut tokens = empty_tool_counts();
        let mut tool_parts: ByTool<Parts> = empty_tool_counts();
        for (&tool, counts) in self.matching_tools(sources) {
            (tokens[tool.index()], tool_parts[tool.index()]) = counts.total(sources)?;
        }
        tokens
            .into_iter()
            .try_fold(0, u64::checked_add)
            .ok_or_else(invalid)?;
        let parts = tool_parts.into_iter().try_fold([0; 4], |mut parts, tool| {
            add_parts(&mut parts, tool)?;
            Ok::<_, io::Error>(parts)
        })?;
        Ok(DailyTotal {
            day: self.day,
            tokens,
            parts,
        })
    }

    fn one_record(&self, sources: &Sources) -> SavedDay {
        let sessions = self
            .matching_tools(sources)
            .filter(|(tool, _)| ONE_RECORD.contains(tool))
            .flat_map(|(&tool, counts)| {
                let rows = counts.sessions.iter().filter(|(_, tokens)| **tokens > 0);
                rows.map(move |(id, &tokens)| ((tool, id.clone()), tokens))
            })
            .collect();
        SavedDay {
            sessions,
            amp_counted_once: self.amp_counted_once || self.amp.is_empty(),
        }
    }

    fn remove(&mut self, tool: Tool, id: &str, sources: &Sources) {
        let counts = match (tool, &sources.amp) {
            (Tool::Amp, Some(source)) => self.amp.get_mut(source),
            (Tool::Amp, None) => None,
            _ => self.tools.get_mut(&tool),
        };
        if let Some(counts) = counts {
            counts.sessions.remove(id);
            counts.session_parts.remove(id);
        }
    }

    fn observe(&mut self, snapshot: &Snapshot, sources: &Sources) -> io::Result<bool> {
        let mut changed = false;
        let mut identified = BTreeMap::<Tool, (u64, Parts)>::new();
        let mut cursor = source_day(
            &mut self.cursor,
            sources.cursor.as_deref(),
            snapshot.tools.contains_key(&Tool::Cursor),
        );
        let mut antigravity = source_day(
            &mut self.antigravity,
            sources.antigravity.as_deref(),
            snapshot.tools.contains_key(&Tool::Antigravity),
        );
        let mut amp = source_day(
            &mut self.amp,
            sources.amp.as_deref(),
            snapshot.tools.contains_key(&Tool::Amp),
        );
        for session in &snapshot.sessions {
            if !sources.tracks(session.tool) {
                continue;
            }
            let counts = match session.tool {
                Tool::Cursor => cursor.as_deref_mut(),
                Tool::Antigravity => antigravity.as_deref_mut(),
                Tool::Amp => amp.as_deref_mut(),
                _ => Some(self.tools.entry(session.tool).or_default()),
            };
            let Some(counts) = counts else { continue };
            let value = checked_tokens(&session.tokens)?;
            let parts = dashboard_token_parts(&session.tokens).map(|part| part as u64);
            let (sum, observed) = identified.entry(session.tool).or_default();
            *sum = sum.checked_add(value).ok_or_else(invalid)?;
            add_parts(observed, parts)?;
            if counts.sessions.get(&session.id) != Some(&value) {
                counts.sessions.insert(session.id.clone(), value);
                changed = true;
            }
            if counts.session_parts.get(&session.id) != Some(&parts) {
                counts.session_parts.insert(session.id.clone(), parts);
                changed = true;
            }
        }
        for tool in Tool::ALL.into_iter().filter(|&tool| sources.tracks(tool)) {
            let tool_tokens = snapshot.tools.get(&tool);
            let total = tool_tokens.map(checked_tokens).transpose()?.unwrap_or(0);
            let (identified_tokens, identified_parts) =
                identified.get(&tool).copied().unwrap_or_default();
            let unattributed = total.checked_sub(identified_tokens).ok_or_else(invalid)?;
            let parts = tool_tokens
                .and_then(|tokens| {
                    let mut residual = [0; 4];
                    for ((part, whole), identified) in residual
                        .iter_mut()
                        .zip(dashboard_token_parts(tokens))
                        .zip(identified_parts)
                    {
                        *part = (whole as u64).checked_sub(identified)?;
                    }
                    matched_parts(Some(residual), unattributed)
                })
                .filter(|_| unattributed > 0);
            let counts = match tool {
                Tool::Cursor => cursor.as_deref_mut(),
                Tool::Antigravity => antigravity.as_deref_mut(),
                Tool::Amp => amp.as_deref_mut(),
                _ if unattributed > 0 || self.tools.contains_key(&tool) => {
                    Some(self.tools.entry(tool).or_default())
                }
                _ => None,
            };
            if let Some(counts) = counts {
                changed |=
                    counts.unattributed != unattributed || counts.unattributed_parts != parts;
                counts.unattributed = unattributed;
                counts.unattributed_parts = parts;
            }
        }
        if !self.amp_counted_once && !self.amp.is_empty() {
            self.amp_counted_once = true;
            changed = true;
        }
        Ok(changed)
    }

    /// Drops one tool's row when the other tool has usage for the same session that day.
    /// Without that, the saved row is the only record, so it stays.
    fn settle(&mut self, snapshot: &Snapshot, claims: &[Claim]) -> bool {
        if claims.is_empty() {
            return false;
        }
        let current: BTreeSet<_> = snapshot
            .sessions
            .iter()
            .map(|row| (row.tool, row.id.as_str()))
            .collect();
        let mut changed = false;
        for claim in claims {
            let claude = (Tool::Claude, claim.session.claude.as_str());
            let opencode = (Tool::OpenCode, claim.session.opencode.as_str());
            let (kept, dropped) = if claim.by_opencode {
                (opencode, claude)
            } else {
                (claude, opencode)
            };
            let replaced = self
                .tools
                .get(&kept.0)
                .and_then(|counts| counts.sessions.get(kept.1))
                .is_some_and(|&tokens| tokens > 0);
            if replaced
                && !current.contains(&dropped)
                && let Some(counts) = self.tools.get_mut(&dropped.0)
            {
                changed |= counts.sessions.remove(dropped.1).is_some();
                counts.session_parts.remove(dropped.1);
            }
        }
        changed
    }

    fn settle_all(&mut self, snapshot: &Snapshot, store: &mut Store) -> bool {
        let changed = self.settle(snapshot, &store.claims);
        if store.opencode.is_empty() {
            return changed;
        }
        let saved = |tool| {
            let counts = self.tools.get(&tool);
            let sessions = counts.into_iter().flat_map(|counts| &counts.sessions);
            sessions
                .filter(|(_, tokens)| **tokens > 0)
                .map(|(id, _)| id.as_str())
        };
        let current: BTreeSet<_> = snapshot
            .sessions
            .iter()
            .filter(|row| row.tool == Tool::Claude)
            .map(|row| row.id.as_str())
            .collect();
        let claude: Vec<_> = saved(Tool::Claude)
            .filter(|id| !current.contains(id))
            .collect();
        let opencode: Vec<_> = saved(Tool::OpenCode).collect();
        let claims = store.opencode.find(&claude, &opencode);
        self.settle(snapshot, &claims) | changed
    }

    fn clear_parts(&mut self) {
        for counts in self
            .tools
            .values_mut()
            .chain(self.cursor.values_mut())
            .chain(self.antigravity.values_mut())
            .chain(self.amp.values_mut())
        {
            counts.clear_parts();
        }
    }

    fn clear_matching_parts(&mut self, sources: &Sources) {
        for (tool, counts) in &mut self.tools {
            if sources.tracks(*tool) {
                counts.clear_parts();
            }
        }
        for (source, days) in [
            (&sources.cursor, &mut self.cursor),
            (&sources.antigravity, &mut self.antigravity),
            (&sources.amp, &mut self.amp),
        ] {
            if let Some(counts) = source.as_ref().and_then(|key| days.get_mut(key)) {
                counts.clear_parts();
            }
        }
    }
}

pub(crate) struct RetainedSession {
    pub tool: Tool,
    pub id: String,
    pub samples: Vec<(NaiveDate, u64)>,
}

#[derive(Default)]
pub(crate) struct RetainedSessions {
    pub rows: Vec<RetainedSession>,
    pub limited: bool,
}

pub(crate) fn lock(dir: &Path) -> io::Result<DirectoryLock> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(DirectoryLock(lock))
}

/// Deletes the saved days of every source set and time zone under `root`, the saved sessions, and
/// every copy of the project links. Copies of damaged days and files this app did not write stay. The caller stops its own writer first.
/// Returns the first error after trying every file.
pub fn clear(root: &Path) -> io::Result<()> {
    if !root.try_exists()? {
        return Ok(());
    }
    // Another running app must not write its sessions back in between.
    let _lock = (root.join(kept::FILE).try_exists()?)
        .then(|| lock(root))
        .transpose()?;
    for_each_entry(root, |folder| {
        let name = folder.file_name();
        if (is_project_roots(&name) || name == kept::FILE) && folder.file_type()?.is_file() {
            return fs::remove_file(folder.path());
        }
        if !is_archive(&folder.file_name()) || !folder.file_type()?.is_dir() {
            return Ok(());
        }
        let _lock = lock(&folder.path())?;
        for_each_entry(&folder.path(), |file| {
            if is_archive_file(&file.file_name()) && file.file_type()?.is_file() {
                fs::remove_file(file.path())?;
            }
            Ok(())
        })
    })
}

/// Visits every entry even after one fails, then returns the first error.
fn for_each_entry(
    dir: &Path,
    mut visit: impl FnMut(fs::DirEntry) -> io::Result<()>,
) -> io::Result<()> {
    let mut result = Ok(());
    for entry in fs::read_dir(dir)? {
        match entry {
            Ok(entry) => result = result.and(visit(entry)),
            // Listing further would return the same error again.
            Err(error) => return result.and(Err(error)),
        }
    }
    result
}

fn is_project_roots(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name == PROJECT_ROOTS_FILE
            || name
                .strip_prefix("project-roots.unreadable-")
                .and_then(|name| name.strip_suffix(".json"))
                .is_some_and(|number| number.parse::<u32>().is_ok())
    })
}

fn is_archive(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(ARCHIVE_PREFIX))
        .is_some_and(|hash| {
            u64::from_str_radix(hash, 16).is_ok_and(|value| format!("{value:016x}") == hash)
        })
}

fn is_archive_file(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        [TODAY_FILE, MODELS_FILE, STAGING_FILE, SETTLED_FILE].contains(&name)
            || name.strip_suffix(".json").is_some_and(|day| {
                day.parse::<NaiveDate>()
                    .is_ok_and(|date| date.to_string() == day)
            })
    })
}

pub struct Store {
    dir: PathBuf,
    scope: Scope,
    sources: Sources,
    claims: Vec<Claim>,
    /// The same for this computer's own OpenCode, looked up when a saved row needs it.
    pub(crate) opencode: OpenCodeClaims,
    // Compare file stamps so another instance's archive updates become visible.
    totals: BTreeMap<NaiveDate, (SystemTime, u64, DailyTotal)>,
    pruned: Option<NaiveDate>,
    live: Option<BTreeMap<NaiveDate, DailyTotal>>,
    /// Today is saved more often than the days before it, so its last scan is kept for them.
    latest: Option<(NaiveDate, DaySessions)>,
    /// What this run has already looked up in the settled days.
    noted: BTreeSet<(NaiveDate, SessionKey)>,
}

impl Store {
    pub fn new(root: &Path, source_key: &str, timezone: &str) -> Self {
        // FNV-1a is stable across launches and Rust versions. The descriptor in
        // every file is the authority when reading, including on a hash collision.
        let hash = source_key
            .bytes()
            .chain([0])
            .chain(timezone.bytes())
            .fold(0xcbf29ce484222325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
            });
        Self {
            dir: root.join(format!("{ARCHIVE_PREFIX}{hash:016x}")),
            scope: Scope {
                source_key: source_key.into(),
                timezone: timezone.into(),
            },
            sources: Sources::default(),
            claims: Vec::new(),
            opencode: OpenCodeClaims::default(),
            totals: BTreeMap::new(),
            pruned: None,
            live: None,
            latest: None,
            noted: BTreeSet::new(),
        }
    }

    pub fn without_archive(mut self) -> Self {
        self.live = Some(BTreeMap::new());
        self
    }

    pub fn with_sources(mut self, sources: Sources) -> Self {
        self.sources = sources;
        self
    }

    /// Sets which recorded tasks of ChatGPT count, also on the days that are already saved.
    pub(crate) fn count_codex_work(&mut self, sessions: BTreeSet<String>) {
        if self.sources.codex_work != sessions {
            self.sources.codex_work = sessions;
            self.totals.clear();
        }
    }

    /// Sets the claims for the days recorded next.
    pub(crate) fn claim(&mut self, claims: Vec<Claim>) {
        self.claims = claims;
    }

    /// Applies the claims to a saved day whose logs are gone, and changes nothing else.
    pub(crate) fn settle(&mut self, snapshot: &Snapshot) -> io::Result<()> {
        if (self.claims.is_empty() && self.opencode.is_empty())
            || self.live.is_some()
            || !self.day_path(snapshot.day).is_file()
        {
            return Ok(());
        }
        let _lock = self.lock()?;
        if let Some(mut data) = self.recover_day(snapshot.day)?
            && data.settle_all(snapshot, self)
        {
            let (bytes, _) = self.encode_day(&mut data, FILE_LIMIT)?;
            self.write(&self.day_path(snapshot.day), &bytes)?;
        }
        Ok(())
    }

    /// Drops the saved usage of a session on a day the scanner has moved it away from. `days` is
    /// about to be recorded. Usage that is in no log any more stays.
    pub(crate) fn drop_moved(&mut self, days: &[Snapshot]) -> io::Result<()> {
        let mut scanned: BTreeMap<_, _> = days
            .iter()
            .map(|snapshot| (snapshot.day, one_record_sessions(snapshot)))
            .collect();
        if let Some((day, sessions)) = &self.latest {
            let known = scanned.entry(*day);
            known.or_insert_with(|| sessions.clone());
        }
        let mut totals = DaySessions::new();
        for (session, tokens) in scanned.values().flatten() {
            let total = totals.entry(session.clone()).or_default();
            *total = total.saturating_add(*tokens);
        }
        if totals.is_empty() || self.live.is_some() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let before = self.read(&self.dir.join(SETTLED_FILE)).ok();
        let mut settled = self.settled(before.clone());
        let mut saved = BTreeMap::new();
        for (&day, scanned) in &scanned {
            let Some(data) = self.recover_day(day)? else {
                continue;
            };
            let mut file = data.one_record(&self.sources);
            if let Some(known) = settled.days.get(&day) {
                // A scan has already replaced what was saved for its sessions.
                file.sessions.retain(|row, _| !scanned.contains_key(row));
                for (row, &tokens) in &known.sessions {
                    if scanned.contains_key(row) {
                        file.sessions.insert(row.clone(), tokens);
                    } else if let Some(saved) = file.sessions.get_mut(row) {
                        *saved = tokens.max(*saved);
                    }
                }
                file.amp_counted_once = known.amp_counted_once;
            }
            saved.insert(day, file);
        }

        let mut moved = BTreeMap::<NaiveDate, Vec<SessionKey>>::new();
        for (session, scanned_total) in totals {
            let mut saved_total = 0_u64;
            let mut two_copies = false;
            let mut left = Vec::new();
            for (&day, rows) in &saved {
                let Some(&tokens) = rows.sessions.get(&session) else {
                    continue;
                };
                saved_total = saved_total.saturating_add(tokens);
                match scanned[&day].get(&session) {
                    None => left.push((day, tokens)),
                    Some(&now) => {
                        two_copies |=
                            session.0 == Tool::Amp && !rows.amp_counted_once && now < tokens;
                    }
                }
            }
            let known = if two_copies {
                // The other copy can be longer than the one that still counts.
                scanned_total.max(saved_total.saturating_sub(scanned_total))
            } else {
                scanned_total.max(saved_total)
            };
            let kept: u64 = left.iter().map(|(_, tokens)| tokens).sum();
            let mut excess = scanned_total.saturating_add(kept).saturating_sub(known);
            for (day, tokens) in left {
                if let Some(rest) = excess.checked_sub(tokens) {
                    excess = rest;
                    moved.entry(day).or_default().push(session.clone());
                }
            }
        }
        for (day, sessions) in moved {
            let Some(mut data) = self.recover_day(day)? else {
                continue;
            };
            for (tool, id) in sessions {
                data.remove(tool, &id, &self.sources);
            }
            let (bytes, _) = self.encode_day(&mut data, FILE_LIMIT)?;
            self.write(&self.day_path(day), &bytes)?;
        }
        let mut elsewhere = settled.clone();
        elsewhere.days.retain(|day, _| !scanned.contains_key(day));
        for (day, mut scanned) in scanned {
            // It can have come from a day that this scan didn't cover.
            let before = settled.days.get(&day).map(|known| &known.sessions);
            for (session, tokens) in &mut scanned {
                let sure = before.and_then(|known| known.get(session)) > Some(&0);
                if !sure && elsewhere.knows(session) {
                    *tokens = 0;
                }
            }
            let mut known = match self.recover_day(day)? {
                Some(data) => data.one_record(&self.sources).sessions,
                None => DaySessions::new(),
            };
            known.extend(scanned);
            if known.is_empty() && !settled.days.contains_key(&day) {
                continue;
            }
            let rows = known.keys().map(|session| (day, session.clone()));
            self.noted.extend(rows);
            let known = SavedDay {
                sessions: known,
                amp_counted_once: true,
            };
            settled.days.insert(day, known);
        }
        if before.as_ref() == Some(&settled) {
            return Ok(());
        }
        self.write_settled(&mut settled)
    }

    /// The settled days from their file, or from every saved day when there is none for these
    /// sources. The caller owns the scope lock.
    fn settled(&self, saved: Option<Settled>) -> Settled {
        if let Some(saved) = saved.filter(|saved| saved.amp == self.sources.amp) {
            return saved;
        }
        let names = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let days = names.filter_map(|entry| {
            let day = entry.path().file_stem()?.to_str()?.parse().ok()?;
            Some((day, self.read_day(day).ok()?.one_record(&self.sources)))
        });
        Settled {
            amp: self.sources.amp.clone(),
            days: days.filter(|(_, day)| !day.sessions.is_empty()).collect(),
        }
    }

    fn write_settled(&self, settled: &mut Settled) -> io::Result<()> {
        // By their number, because a wrong clock can add a day that is far ahead of the others.
        while settled.days.len() > RETAIN_DAYS as usize {
            settled.days.pop_first();
        }
        self.write(&self.dir.join(SETTLED_FILE), &self.encode(&*settled)?)
    }

    /// Notes what was saved of a day before a scan replaces it. A session that is on no other day
    /// can't have been moved, so its usage is known at once. The caller owns the scope lock.
    fn note(&mut self, day: NaiveDate, scanned: &DaySessions, saved: &Day) -> io::Result<()> {
        let new = scanned
            .keys()
            .filter(|session| !self.noted.contains(&(day, (*session).clone())));
        let new: Vec<_> = new.cloned().collect();
        if new.is_empty() {
            return Ok(());
        }
        let before = self.read(&self.dir.join(SETTLED_FILE)).ok();
        let mut settled = self.settled(before.clone());
        settled
            .days
            .entry(day)
            .or_insert_with(|| saved.one_record(&self.sources));
        for session in new {
            let tokens = if settled.knows(&session) {
                0
            } else {
                scanned[&session]
            };
            if let Some(known) = settled.days.get_mut(&day) {
                known.sessions.entry(session.clone()).or_insert(tokens);
            }
            self.noted.insert((day, session));
        }
        if before.as_ref() == Some(&settled) {
            return Ok(());
        }
        self.write_settled(&mut settled)
    }

    /// The days before `first` that hold a session which is also on a later day. Only a scan of
    /// them can tell whether it is still there.
    pub(crate) fn earlier_days(&self, first: NaiveDate) -> Vec<NaiveDate> {
        let settled = match self.live {
            None => self.read::<Settled>(&self.dir.join(SETTLED_FILE)),
            Some(_) => return Vec::new(),
        };
        let Ok(settled) = settled else {
            return Vec::new();
        };
        let later: BTreeSet<_> = settled
            .days
            .range(first..)
            .flat_map(|(_, day)| day.sessions.keys())
            .collect();
        let earlier = settled.days.range(..first);
        earlier
            .filter(|(_, day)| day.sessions.keys().any(|session| later.contains(session)))
            .map(|(day, _)| *day)
            .collect()
    }

    fn day_path(&self, day: NaiveDate) -> PathBuf {
        self.dir.join(format!("{day}.json"))
    }

    fn read<T: DeserializeOwned>(&self, path: &Path) -> io::Result<T> {
        let mut bytes = Vec::new();
        File::open(path)?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(invalid());
        }
        let file: Scoped<T> = serde_json::from_slice(&bytes).map_err(|error| {
            if error.is_data() {
                foreign()
            } else {
                invalid()
            }
        })?;
        if file.scope != self.scope {
            return Err(foreign());
        }
        Ok(file.value)
    }

    fn read_day(&self, day: NaiveDate) -> io::Result<Day> {
        let data: Day = self.read(&self.day_path(day))?;
        if data.day != day {
            return Err(invalid());
        }
        data.total(&self.sources)?;
        Ok(data)
    }

    /// Reads a saved day, keeping corrupt content under another name so the day
    /// can be rebuilt. Any other read error leaves the file alone. The caller
    /// owns the scope lock.
    fn recover_day(&self, day: NaiveDate) -> io::Result<Option<Day>> {
        match self.read_day(day) {
            Ok(data) => Ok(Some(data)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                profile_json::set_aside(&self.day_path(day))?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Days with a file kept by `recover_day`. Their counts may be incomplete.
    fn set_aside_days(&self) -> Vec<NaiveDate> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                name.to_str()?.split_once(".unreadable-")?.0.parse().ok()
            })
            .collect()
    }

    fn lock(&self) -> io::Result<DirectoryLock> {
        fs::create_dir_all(&self.dir)?;
        lock(&self.dir)
    }

    // Caller owns the scope lock. A crash can leave a staging file, which the
    // next writer reuses. rename replaces the target atomically on Windows.
    fn encode<T: Serialize>(&self, value: T) -> io::Result<Vec<u8>> {
        Ok(serde_json::to_vec(&Scoped {
            scope: self.scope.clone(),
            value,
        })?)
    }

    fn encode_day(&self, day: &mut Day, limit: u64) -> io::Result<(Vec<u8>, bool)> {
        let bytes = self.encode(&*day)?;
        if bytes.len() as u64 <= limit {
            return Ok((bytes, true));
        }
        // First protect the saved breakdowns that belong to inactive source profiles.
        day.clear_matching_parts(&self.sources);
        let bytes = self.encode(&*day)?;
        if bytes.len() as u64 <= limit {
            return Ok((bytes, false));
        }
        day.clear_parts();
        let bytes = self.encode(&*day)?;
        if bytes.len() as u64 > limit {
            return Err(invalid());
        }
        Ok((bytes, false))
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(invalid());
        }
        let staging = self.dir.join(STAGING_FILE);
        let mut file = File::create(&staging)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        crate::replace_file::replace(&staging, path)
    }

    pub fn load_today(&self, day: NaiveDate, scanner_key: &str) -> Option<Snapshot> {
        if self.live.is_some() {
            return None;
        }
        let saved: Today<Snapshot> = self.read(&self.dir.join(TODAY_FILE)).ok()?;
        let snapshot = saved.snapshot;
        if saved.scanner_key != scanner_key || snapshot.day != day {
            return None;
        }
        let sum = snapshot.tools.values().try_fold(0_u64, |n, tokens| {
            n.checked_add(checked_tokens(tokens).ok()?)
        })?;
        if sum != snapshot.total {
            return None;
        }
        for session in &snapshot.sessions {
            checked_tokens(&session.tokens).ok()?;
            for tokens in session.models.values() {
                checked_tokens(tokens).ok()?;
            }
        }
        Some(snapshot)
    }

    pub fn save_today(&self, snapshot: &Snapshot, scanner_key: &str) -> io::Result<()> {
        if self.live.is_some() {
            return Ok(());
        }
        let _lock = self.lock()?;
        self.write(
            &self.dir.join(TODAY_FILE),
            &self.encode(Today {
                snapshot,
                scanner_key: scanner_key.into(),
            })?,
        )
    }

    /// The models of All Time as they last were, for the time until they are read again.
    pub(crate) fn load_models(&self, scanner_key: &str) -> Option<ModelReport> {
        if self.live.is_some() {
            return None;
        }
        let saved: Today<ModelReport> = self.read(&self.dir.join(MODELS_FILE)).ok()?;
        (saved.scanner_key == scanner_key).then_some(saved.snapshot)
    }

    pub(crate) fn save_models(&self, report: &ModelReport, scanner_key: &str) -> io::Result<()> {
        if self.live.is_some() {
            return Ok(());
        }
        let _lock = self.lock()?;
        let saved = Today {
            snapshot: report,
            scanner_key: scanner_key.into(),
        };
        self.write(&self.dir.join(MODELS_FILE), &self.encode(saved)?)
    }

    pub fn record(&mut self, snapshot: &Snapshot) -> io::Result<DailyTotal> {
        if let Some(live) = &mut self.live {
            let mut tokens = empty_tool_counts();
            let mut parts = [0; 4];
            for (&tool, counts) in snapshot
                .tools
                .iter()
                .filter(|&(&tool, _)| self.sources.tracks(tool))
            {
                tokens[tool.index()] = checked_tokens(counts)?;
                add_parts(
                    &mut parts,
                    dashboard_token_parts(counts).map(|part| part as u64),
                )?;
            }
            tokens
                .into_iter()
                .try_fold(0, u64::checked_add)
                .ok_or_else(invalid)?;
            let total = DailyTotal {
                day: snapshot.day,
                tokens,
                parts,
            };
            live.insert(total.day, total);
            return Ok(total);
        }
        let _lock = self.lock()?;
        let day = snapshot.day;
        let saved = self.recover_day(day)?;
        let new_day = saved.is_none();
        let mut data = saved.unwrap_or_else(|| Day {
            day,
            tools: BTreeMap::new(),
            cursor: BTreeMap::new(),
            antigravity: BTreeMap::new(),
            amp: BTreeMap::new(),
            amp_counted_once: false,
        });
        let scanned = one_record_sessions(snapshot);
        // Without this note a moved session may count on both days, but the day itself is right.
        let _ = self.note(day, &scanned, &data);
        if self
            .latest
            .as_ref()
            .is_none_or(|(latest, _)| *latest <= day)
        {
            self.latest = Some((day, scanned));
        }
        let changed = data.observe(snapshot, &self.sources)? | data.settle_all(snapshot, self);
        let mut total = data.total(&self.sources)?;
        let path = self.day_path(day);
        // Without current logs, a day set aside is unavailable rather than zero.
        if changed || (new_day && !self.set_aside_days().contains(&day)) {
            let (bytes, kept_parts) = self.encode_day(&mut data, FILE_LIMIT)?;
            if !kept_parts {
                total.parts = [0; 4];
            }
            self.write(&path, &bytes)?;
        }
        if let Ok(metadata) = path.metadata()
            && let Ok(stamp) = metadata.modified()
        {
            self.totals.insert(day, (stamp, metadata.len(), total));
        }
        Ok(total)
    }

    pub fn history(&mut self, through: NaiveDate) -> History {
        self.history_since(window_start(through), through).0
    }

    pub(crate) fn session_day(
        &self,
        snapshot: &Snapshot,
        totals: DailyTotal,
        room: &mut usize,
    ) -> Option<SessionDay> {
        SessionDay::from_scan(snapshot, totals, room, |tool| self.sources.tracks(tool))
    }

    pub(crate) fn activity(&mut self, through: NaiveDate) -> ActivityArchive {
        let first = through
            .checked_sub_days(Days::new(RETAIN_DAYS - 1))
            .unwrap_or(NaiveDate::MIN);
        let activity_start = crate::calendar::activity_scan_start(through);
        let first = first.min(activity_start);
        let (mut history, unreadable) = self.history_since(first, through);
        let set_aside = self.live.is_none()
            && self
                .set_aside_days()
                .iter()
                .any(|day| (first..=through).contains(day));
        let active_dates = (unreadable.is_none() && !set_aside).then(|| {
            history
                .days
                .iter()
                .filter(|row| row.tokens.iter().any(|&tokens| tokens > 0))
                .map(|row| row.day)
                .collect()
        });
        let split = history.days.partition_point(|day| day.day < activity_start);
        if split > 0 {
            history.days = Arc::from(&history.days[split..]);
        }
        ActivityArchive {
            history,
            active_dates,
            rolling_complete: unreadable.is_none_or(|day| day < activity_start),
        }
    }

    pub(crate) fn retained_sessions(
        &self,
        through: NaiveDate,
        available: &[Session],
        cancelled: impl Fn() -> bool,
    ) -> RetainedSessions {
        if self.live.is_some() || cancelled() {
            return RetainedSessions::default();
        }
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) => {
                return RetainedSessions {
                    limited: error.kind() != std::io::ErrorKind::NotFound,
                    ..RetainedSessions::default()
                };
            }
        };
        let known: BTreeSet<_> = available
            .iter()
            .map(|row| (row.tool, row.id.as_str()))
            .collect();
        let keep_from = through
            .checked_sub_days(Days::new(RETAIN_DAYS - 1))
            .unwrap_or(NaiveDate::MIN);
        let mut limited = self
            .set_aside_days()
            .iter()
            .any(|day| (keep_from..=through).contains(day));
        let mut days: Vec<_> = entries
            .take_while(|_| !cancelled())
            .filter_map(|entry| match entry {
                Ok(entry) => Some(entry),
                Err(_) => {
                    limited = true;
                    None
                }
            })
            .filter_map(|entry| {
                let path = entry.path();
                let day = path.file_stem()?.to_str()?.parse::<NaiveDate>().ok()?;
                (keep_from <= day && day <= through && path == self.day_path(day)).then_some(day)
            })
            .collect();
        days.sort_unstable_by(|left, right| right.cmp(left));
        let mut samples = BTreeMap::<(Tool, String), Vec<(NaiveDate, u64)>>::new();
        let mut remaining = RETAINED_READ_LIMIT;
        let mut remaining_samples = RETAINED_SAMPLES_LIMIT;
        'history: for day in days {
            if cancelled() {
                return RetainedSessions::default();
            }
            let Ok(metadata) = self.day_path(day).metadata() else {
                limited = true;
                continue;
            };
            let Some(room) = remaining.checked_sub(metadata.len()) else {
                limited = true;
                break;
            };
            remaining = room;
            let Ok(data) = self.read_day(day) else {
                limited = true;
                continue;
            };
            for (&tool, counts) in data.matching_tools(&self.sources) {
                for (id, &tokens) in &counts.sessions {
                    if cancelled() {
                        return RetainedSessions::default();
                    }
                    if tokens == 0
                        || known.contains(&(tool, id.as_str()))
                        || !self.sources.counts(id)
                    {
                        continue;
                    }
                    let key = (tool, id.clone());
                    if samples.len() < RETAINED_SESSIONS_LIMIT || samples.contains_key(&key) {
                        if remaining_samples == 0 {
                            limited = true;
                            break 'history;
                        }
                        remaining_samples -= 1;
                        samples.entry(key).or_default().push((day, tokens));
                    } else {
                        limited = true;
                    }
                }
            }
        }
        if cancelled() {
            return RetainedSessions::default();
        }
        RetainedSessions {
            rows: samples
                .into_iter()
                .map(|((tool, id), mut samples)| {
                    samples.reverse();
                    RetainedSession { tool, id, samples }
                })
                .collect(),
            limited,
        }
    }

    fn history_since(
        &mut self,
        start: NaiveDate,
        through: NaiveDate,
    ) -> (History, Option<NaiveDate>) {
        if let Some(live) = &self.live {
            return (
                History {
                    through,
                    days: live
                        .range(start..=through)
                        .map(|(_, total)| *total)
                        .collect(),
                    untracked: self.sources.untracked.clone(),
                },
                None,
            );
        }
        if let Err(error) = self.dir.metadata() {
            return (
                History {
                    through,
                    days: Arc::from([]),
                    untracked: self.sources.untracked.clone(),
                },
                (error.kind() != io::ErrorKind::NotFound).then_some(through),
            );
        }
        if self.pruned != Some(through) && self.prune(through).is_ok() {
            self.pruned = Some(through);
            let first = through
                .checked_sub_days(Days::new(RETAIN_DAYS - 1))
                .unwrap_or(NaiveDate::MIN);
            self.totals
                .retain(|day, _| *day >= first && *day <= through);
        }
        let mut days = Vec::new();
        let mut unreadable = None;
        for day in start.iter_days().take_while(|day| *day <= through) {
            let metadata = match self.day_path(day).metadata() {
                Ok(metadata) => metadata,
                Err(error) => {
                    if error.kind() != io::ErrorKind::NotFound {
                        unreadable = Some(day);
                    }
                    continue;
                }
            };
            let stamp = metadata.modified().ok();
            if let Some((mtime, len, total)) = self.totals.get(&day)
                && Some(*mtime) == stamp
                && *len == metadata.len()
            {
                days.push(*total);
            } else if let Ok(total) = self
                .read_day(day)
                .and_then(|data| data.total(&self.sources))
            {
                if let Some(stamp) = stamp {
                    self.totals.insert(day, (stamp, metadata.len(), total));
                }
                days.push(total);
            } else if !matches!(
                self.lock().and_then(|_lock| self.recover_day(day)),
                Ok(None)
            ) {
                unreadable = Some(day);
            }
        }
        (
            History {
                through,
                days: days.into(),
                untracked: self.sources.untracked.clone(),
            },
            unreadable,
        )
    }

    fn prune(&self, through: NaiveDate) -> io::Result<()> {
        let Some(first) = through.checked_sub_days(Days::new(RETAIN_DAYS - 1)) else {
            return Ok(());
        };
        if !self.dir.is_dir() {
            return Ok(());
        }
        let _lock = self.lock()?;
        for entry in fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "json")
                && let Some(day) = path
                    .file_stem()
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.parse::<NaiveDate>().ok())
                && day < first
                && path == self.day_path(day)
            {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::testing::{link_folder, shut};

    #[test]
    fn a_shared_session_knows_its_price_and_project_from_the_last_full_scan() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 23).unwrap();
        let snapshot = |tokens: u64, scanned: bool| {
            let mut session = Session {
                tool: Tool::Codex,
                id: "private-session".into(),
                last_active_ms: Some(2_000),
                tokens: Tokens {
                    input: tokens,
                    ..Tokens::default()
                },
                models: Default::default(),
                projects: Default::default(),
                local_cost: Default::default(),
                native_total: None,
                recorded_calls: None,
                metadata: Default::default(),
            };
            if scanned {
                session.projects.insert("Shop".into());
                session.local_cost.usd = 0.5;
                session.local_cost.unpriced = 10;
            }
            Snapshot {
                day,
                total: tokens,
                tools: [(Tool::Codex, session.tokens)].into(),
                sessions: vec![session],
            }
        };
        let shared = SharedDays::new(Vec::new(), &snapshot(100, true), None);
        let read = |shared: &SharedDays, tokens| {
            let day =
                SessionDay::today(&snapshot(tokens, false), shared, |_| true, &mut 5).unwrap();
            let facts = day.sessions[0].facts.clone();
            (facts.project, facts.usd, facts.unpriced)
        };
        // What came after the scan has no price yet.
        assert_eq!(read(&shared, 130), (Some("Shop".into()), 0.5, 40));
        assert_eq!(read(&shared, 100), (Some("Shop".into()), 0.5, 10));
        // Fewer tokens are other usage, as after midnight.
        assert_eq!(read(&shared, 60), (Some("Shop".into()), 0.0, 60));
        assert_eq!(read(&SharedDays::default(), 130), (None, 0.0, 130));
        // The ranges of a Hub leave out a tool that is switched off, as this computer does.
        let today = SessionDay::today(&snapshot(100, false), &shared, |_| false, &mut 5).unwrap();
        assert_eq!(today.totals.tokens, [0; Tool::ALL.len()]);
        assert!(today.sessions.is_empty());
    }
    use crate::usage::Session;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static SERIAL: AtomicU64 = AtomicU64::new(0);
            let id = SERIAL.fetch_add(1, Ordering::Relaxed);
            let clock = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "token-monitor-history-{}-{clock}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn store(&self) -> Store {
            Store::new(&self.0, "fixture roots", "America/Chicago")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn retained_sessions_filter_by_tool_identity_and_sum_only_the_selected_dates() {
        use crate::session_history::{SessionIndex, SessionRange};

        let fixture = Fixture::new();
        let mut store = fixture.store();
        let yesterday = snapshot(
            "2026-12-13",
            &[
                (Tool::Codex, Some("duplicate-id"), 140),
                (Tool::Claude, Some("duplicate-id"), 210),
            ],
        );
        let today = snapshot(
            "2026-12-14",
            &[
                (Tool::Codex, Some("duplicate-id"), 200),
                (Tool::Claude, Some("duplicate-id"), 300),
            ],
        );
        store.record(&yesterday).unwrap();
        store.record(&today).unwrap();
        let available = snapshot("2026-12-14", &[(Tool::Codex, Some("duplicate-id"), 200)]);
        let records = fixture
            .store()
            .retained_sessions(today.day, &available.sessions, || false);
        assert_eq!(records.rows.len(), 1);
        assert_eq!(records.rows[0].tool, Tool::Claude);
        assert!(!records.limited);
        let bad_day = yesterday.day.pred_opt().unwrap();
        fs::write(store.day_path(bad_day), "invalid archive data").unwrap();
        let incomplete = fixture
            .store()
            .retained_sessions(today.day, &available.sessions, || false);
        assert!(incomplete.limited);
        assert_eq!(incomplete.rows.len(), 1);
        let cancelled = fixture
            .store()
            .retained_sessions(today.day, &available.sessions, || true);
        assert!(cancelled.rows.is_empty());
        assert!(!cancelled.limited);
        let disabled = fixture.store().without_archive();
        assert!(
            disabled
                .retained_sessions(today.day, &available.sessions, || false)
                .rows
                .is_empty()
        );
        let mut index = SessionIndex::new(available.sessions, Default::default());
        index.add_retained(records, Default::default());
        let row = &index.rows[1];
        assert!(row.is_retained());
        assert!(row.transcript.is_none());
        assert_eq!(
            row.coverage(SessionRange::Today, today.day),
            Some((Some(today.day), 300))
        );
        assert_eq!(
            row.coverage(SessionRange::Yesterday, today.day),
            Some((Some(yesterday.day), 210))
        );
        assert_eq!(
            row.coverage(SessionRange::AllDates, today.day),
            Some((Some(today.day), 510))
        );
        for (query_day, expected) in [(yesterday.day, vec![1]), (today.day, vec![])] {
            assert_eq!(
                index.search(
                    &query_day.to_string(),
                    Some(Tool::Claude),
                    SessionRange::Yesterday,
                    today.day,
                    &BTreeMap::new(),
                ),
                expected
            );
        }
        assert_eq!(
            index.period(SessionRange::AllDates, today.day).total.tokens,
            710
        );
        assert_eq!(
            index
                .period(SessionRange::AllDates, today.day)
                .total
                .unpriced,
            510
        );
    }

    #[test]
    fn a_tool_is_still_found_by_the_name_it_had_before() {
        assert_eq!(Tool::Claude.name(), "Claude");
        assert_eq!(Tool::Claude.search_name(), "Claude Code");
        for tool in Tool::ALL {
            assert!(tool.search_name().contains(tool.name()));
        }
    }

    #[test]
    fn a_saved_retained_title_still_matches_its_tool_name() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let key = (Tool::Codex, "fixture".to_owned());
        let mut index = crate::session_history::SessionIndex::new(Vec::new(), Default::default());
        let row = |id: &str| RetainedSession {
            tool: key.0,
            id: id.to_owned(),
            samples: vec![(day, 140)],
        };
        index.add_retained(
            RetainedSessions {
                rows: vec![row(&key.1), row("untitled")],
                limited: false,
            },
            BTreeMap::from([(
                key.clone(),
                crate::transcripts::SessionSource {
                    title: Some("Warehouse count audit".to_owned()),
                    ..Default::default()
                },
            )]),
        );
        let find = |words: &str| {
            let range = crate::session_history::SessionRange::AllDates;
            index.search(words, None, range, day, &BTreeMap::new())
        };
        assert_eq!(find("codex warehouse archived"), [0]);
        // The words for both are found in every language, and the name that stands in for a title.
        for archived in [
            "archived",
            "archivada",
            "已归档",
            "보관됨",
            "アーカイブ済み",
        ] {
            assert_eq!(find(archived), [0, 1], "{archived}");
        }
        assert_eq!(find("retained codex session"), [1]);
        assert_eq!(find("Sesión conservada de Codex"), [1]);
    }

    fn snapshot(day: &str, rows: &[(Tool, Option<&str>, u64)]) -> Snapshot {
        let mut tools = BTreeMap::<Tool, Tokens>::new();
        let mut sessions = Vec::new();
        let mut total = 0;
        for &(tool, id, input) in rows {
            tools.entry(tool).or_default().input += input;
            total += input;
            if let Some(id) = id {
                let tokens = Tokens {
                    input,
                    ..Tokens::default()
                };
                sessions.push(Session {
                    tool,
                    id: id.into(),
                    tokens,
                    last_active_ms: None,
                    models: BTreeMap::from([("test-model".into(), tokens)]),
                    projects: Default::default(),
                    local_cost: Default::default(),
                    native_total: None,
                    recorded_calls: None,
                    metadata: Default::default(),
                });
            }
        }
        Snapshot {
            day: day.parse().unwrap(),
            total,
            tools,
            sessions,
        }
    }

    #[test]
    fn missing_sessions_survive_but_observed_counts_and_anonymous_usage_are_replaced() {
        use Tool::*;
        let temp = Fixture::new();
        let date = "2026-12-01";
        let first = snapshot(
            date,
            &[
                (Codex, Some("same"), 10),
                (Claude, Some("same"), 20),
                (Codex, Some("deleted"), 30),
                (Codex, None, 40),
                (Claude, None, 50),
            ],
        );
        temp.store().record(&first).unwrap();
        let next = snapshot(
            date,
            &[
                (Codex, Some("same"), 4),
                (Claude, Some("same"), 0),
                (Codex, None, 2),
            ],
        );
        let retained = temp.store().record(&next).unwrap();
        assert_eq!(retained.tokens, crate::usage::core_counts(36, 0));
        let last = temp.store().record(&snapshot(date, &[])).unwrap();
        assert_eq!(last.tokens, crate::usage::core_counts(34, 0));
    }

    /// Saves `before`, reads it again as after an update, and saves `after`. Each row holds the
    /// day, the session and its tokens. Returns the totals of the three days.
    fn rescanned(tool: Tool, before: &[(u32, u64)], after: &[(u32, u64)], new: bool) -> [u64; 3] {
        let temp = Fixture::new();
        let scan = |rows: &[(u32, u64)]| {
            [1, 2, 3].map(|day| {
                let rows: Vec<_> = rows
                    .iter()
                    .filter(|row| row.0 == day)
                    .map(|row| (tool, Some("one"), row.1))
                    .collect();
                snapshot(&format!("2026-12-0{day}"), &rows)
            })
        };
        let store = || {
            temp.store().with_sources(Sources {
                amp: Some("exports".into()),
                ..Sources::default()
            })
        };
        let mut first = store();
        for day in scan(before) {
            first.record(&day).unwrap();
        }
        if !new {
            // As the version with the older scanner wrote it.
            for day in ["2026-12-01", "2026-12-02", "2026-12-03"] {
                let day = day.parse().unwrap();
                let mut data = first.read_day(day).unwrap();
                data.amp_counted_once = false;
                let (bytes, _) = first.encode_day(&mut data, FILE_LIMIT).unwrap();
                first.write(&first.day_path(day), &bytes).unwrap();
            }
            let _ = fs::remove_file(first.dir.join(SETTLED_FILE));
        }
        let mut store = store();
        let scanned = scan(after);
        let (days, today) = (&scanned[..2], &scanned[2]);
        for _ in 0..2 {
            // Today is scanned several times before the days before it.
            store.record(today).unwrap();
            store.record(today).unwrap();
            store.drop_moved(days).unwrap();
            for day in days {
                store.record(day).unwrap();
            }
        }
        let history = store.history(today.day);
        [0, 1, 2].map(|day| history.days[day].tokens[tool.index()])
    }

    #[test]
    fn a_recorded_task_leaves_the_saved_days_once_it_stops_counting() {
        let temp = Fixture::new();
        let task = "work-01a2b3c4-0000-7000-8000-000000000001";
        let day = "2026-12-01".parse().unwrap();
        let mut store = temp.store();
        store.count_codex_work([task.to_owned()].into());
        let rows = [
            (Tool::Codex, Some("own"), 100),
            (Tool::Codex, Some(task), 50),
        ];
        let codex = |total: &DailyTotal| total.tokens[Tool::Codex.index()];
        assert_eq!(
            codex(&store.record(&snapshot("2026-12-01", &rows)).unwrap()),
            150
        );
        let total = |store: &mut Store| codex(store.history(day).daily(day).unwrap());
        let retained = |store: &Store| -> Vec<_> {
            let rows = store.retained_sessions(day, &[], || false).rows;
            rows.into_iter().map(|row| row.id).collect()
        };
        assert_eq!(total(&mut store), 150);
        assert_eq!(retained(&store), ["own", task]);
        store.count_codex_work(BTreeSet::new());
        assert_eq!(total(&mut store), 100);
        assert_eq!(retained(&store), ["own"]);
        store.count_codex_work([task.to_owned()].into());
        assert_eq!(total(&mut store), 150);
    }

    #[test]
    fn a_moved_session_does_not_stay_on_its_old_day() {
        // A Zed thread that went on, and whose dates the scanner then forgot.
        let zed = |before, after| rescanned(Tool::Zed, before, after, true);
        assert_eq!(zed(&[(1, 100), (2, 50)], &[(1, 150)]), [150, 0, 0]);
        assert_eq!(zed(&[(1, 100), (3, 50)], &[(1, 150)]), [150, 0, 0]);
        // One without a creation date moves to its last use.
        assert_eq!(zed(&[(1, 100)], &[(3, 150)]), [0, 0, 150]);
        // Mistral Vibe was dated by its end, and a large Droid log by its last change.
        let old = |tool, before, after| rescanned(tool, before, after, false);
        assert_eq!(old(Tool::Mistral, &[(3, 280)], &[(1, 280)]), [280, 0, 0]);
        assert_eq!(
            old(Tool::Droid, &[(3, 555)], &[(1, 270), (3, 285)]),
            [270, 0, 285]
        );
        // The rest of a record that got shorter is in no log any more.
        assert_eq!(zed(&[(1, 100), (2, 50)], &[(1, 100)]), [100, 50, 0]);
        assert_eq!(zed(&[(1, 100), (2, 50)], &[]), [100, 50, 0]);
        // Other tools can lose an old log and go on with the session.
        assert_eq!(
            rescanned(Tool::Claude, &[(1, 100)], &[(3, 150)], true),
            [100, 0, 150]
        );
    }

    #[test]
    fn a_session_that_goes_on_while_the_app_runs_moves_with_it() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let day = |day: u32, tokens: u64| {
            let rows = [(Tool::Zed, Some("one"), tokens)];
            snapshot(&format!("2026-12-0{day}"), &rows[..usize::from(tokens > 0)])
        };
        let pass = |store: &mut Store, today: (u32, u64)| {
            store.record(&day(today.0, today.1)).unwrap();
            let before = day(today.0 - 1, 0);
            store.drop_moved(std::slice::from_ref(&before)).unwrap();
            store.record(&before).unwrap();
        };
        pass(&mut store, (2, 100));
        pass(&mut store, (3, 0));
        // The next day, long after the first scans of that day.
        pass(&mut store, (3, 150));
        pass(&mut store, (3, 170));
        let history = store.history("2026-12-03".parse().unwrap());
        let tokens = |index: usize| history.days[index].tokens[Tool::Zed.index()];
        assert_eq!((tokens(1), tokens(2)), (0, 170));
    }

    #[test]
    fn a_day_far_ahead_does_not_remove_the_others() {
        let temp = Fixture::new();
        let store = temp.store();
        let _lock = store.lock().unwrap();
        let first: NaiveDate = "2026-12-01".parse().unwrap();
        let far = "2099-01-01".parse().unwrap();
        for (days, kept) in [(3, 4), (RETAIN_DAYS as usize, RETAIN_DAYS as usize)] {
            let day = SavedDay {
                sessions: DaySessions::new(),
                amp_counted_once: true,
            };
            let days = first.iter_days().take(days).chain([far]);
            let mut settled = Settled {
                amp: store.sources.amp.clone(),
                days: days.map(|date| (date, day.clone())).collect(),
            };
            store.write_settled(&mut settled).unwrap();
            assert_eq!(settled.days.len(), kept);
            assert!(settled.days.contains_key(&far));
            assert_eq!(settled.days.contains_key(&first), kept == 4);
        }
    }

    fn one_zed(day: &str, tokens: u64) -> Snapshot {
        let rows = [(Tool::Zed, Some("one"), tokens)];
        snapshot(day, &rows[..usize::from(tokens > 0)])
    }

    /// Scans today and then the days before it, as the app does after its start.
    fn scan_all(store: &mut Store, today: &Snapshot, before: &[Snapshot]) {
        store.record(today).unwrap();
        store.drop_moved(before).unwrap();
        for day in before {
            store.record(day).unwrap();
        }
    }

    fn zed_on(store: &mut Store, day: &str) -> u64 {
        let day = day.parse().unwrap();
        let (history, _) = store.history_since(day, day);
        history
            .daily(day)
            .map_or(0, |row| row.tokens[Tool::Zed.index()])
    }

    #[test]
    fn a_moved_session_leaves_its_old_day_after_a_quit_or_midnight() {
        let days = ["2026-12-01", "2026-12-02", "2026-12-03"];
        let read = |store: &mut Store| days.map(|day| zed_on(store, day));
        // The app stopped after it had saved today and before it looked at the other days.
        let temp = Fixture::new();
        temp.store().record(&one_zed(days[0], 100)).unwrap();
        temp.store().record(&one_zed(days[2], 150)).unwrap();
        let mut store = temp.store();
        let before = [one_zed(days[0], 0), one_zed(days[1], 0)];
        scan_all(&mut store, &one_zed(days[2], 150), &before);
        assert_eq!(read(&mut store), [0, 0, 150]);
        // The day ended in between.
        let temp = Fixture::new();
        temp.store().record(&one_zed(days[0], 100)).unwrap();
        let mut store = temp.store();
        store.record(&one_zed(days[1], 150)).unwrap();
        let before = [one_zed(days[0], 0), one_zed(days[1], 150)];
        scan_all(&mut store, &one_zed(days[2], 0), &before);
        assert_eq!(read(&mut store), [0, 150, 0]);
        // A log that lost its start says less than what was saved, so that stays.
        let temp = Fixture::new();
        temp.store().record(&one_zed(days[0], 100)).unwrap();
        for tokens in [40, 40, 90] {
            let before = [one_zed(days[0], 0), one_zed(days[1], 0)];
            temp.store().record(&one_zed(days[2], tokens)).unwrap();
            let mut store = temp.store();
            scan_all(&mut store, &one_zed(days[2], tokens), &before);
            assert_eq!(read(&mut store), [100, 0, tokens]);
        }
    }

    #[test]
    fn a_moved_session_leaves_a_day_that_the_history_scan_no_longer_covers() {
        let temp = Fixture::new();
        temp.store().record(&one_zed("2026-09-01", 100)).unwrap();
        for _ in 0..2 {
            let mut store = temp.store();
            // The window of the scan starts here, and the days it asks for come with it.
            let yesterday = one_zed("2026-12-02", 0);
            let asked = store.earlier_days(yesterday.day);
            let earlier = asked.iter().map(|day| one_zed(&day.to_string(), 0));
            store.record(&one_zed("2026-12-03", 150)).unwrap();
            let days: Vec<_> = earlier.chain([one_zed("2026-12-02", 0)]).collect();
            store.drop_moved(&days).unwrap();
            store.record(&yesterday).unwrap();
        }
        let mut store = temp.store();
        let read = ["2026-09-01", "2026-12-03"].map(|day| zed_on(&mut store, day));
        assert_eq!(read, [0, 150]);
    }

    #[test]
    fn a_tool_that_is_no_longer_tracked_keeps_its_earlier_usage() {
        let temp = Fixture::new();
        let rows = [
            (Tool::Codex, Some("one"), 100),
            (Tool::Claude, Some("two"), 50),
            (Tool::Claude, None, 5),
        ];
        let day = "2026-12-01";
        temp.store().record(&snapshot(day, &rows)).unwrap();
        let mut store = temp.store().with_sources(Sources {
            untracked: [Tool::Claude].into(),
            ..Sources::default()
        });
        let tokens =
            |total: &DailyTotal| [Tool::Codex, Tool::Claude].map(|t| total.tokens[t.index()]);
        let date = day.parse().unwrap();
        assert_eq!(tokens(store.history(date).daily(date).unwrap()), [100, 55]);
        let total = store.record(&snapshot(day, &rows[..1])).unwrap();
        assert_eq!(tokens(&total), [100, 55]);
        let kept = store.retained_sessions(date, &[], || false).rows;
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn copies_of_an_amp_thread_saved_by_an_older_version_count_once() {
        let old = |before, after| rescanned(Tool::Amp, before, after, false);
        // Tokscale 4.24.0 and 4.27.1 returned these numbers for the same two files.
        assert_eq!(old(&[(1, 255), (3, 45)], &[(1, 150)]), [150, 0, 0]);
        assert_eq!(
            old(&[(1, 210), (3, 90)], &[(1, 105), (3, 45)]),
            [105, 0, 45]
        );
        assert_eq!(old(&[(1, 285), (2, 45)], &[(1, 180)]), [180, 0, 0]);
        // Now the shorter copy counts, so the saved reply is the only record of its usage.
        assert_eq!(old(&[(1, 210), (3, 45)], &[(1, 105)]), [105, 0, 45]);
        // No copy, but a reply was removed from the thread.
        assert_eq!(old(&[(1, 105), (3, 45)], &[(1, 105)]), [105, 0, 45]);
        let new = |before, after| rescanned(Tool::Amp, before, after, true);
        assert_eq!(new(&[(1, 130), (3, 45)], &[(1, 100)]), [100, 0, 45]);
        assert_eq!(new(&[(1, 105), (3, 45)], &[(1, 150)]), [150, 0, 0]);
    }

    #[test]
    fn retained_parts_follow_the_observed_session_revision_across_restart() {
        use Tool::*;
        let temp = Fixture::new();
        let date = "2026-12-01";
        let usage = |[input, read, write, output]: Parts| Tokens {
            input,
            cache_read: read,
            cache_write: write,
            output,
            ..Tokens::default()
        };

        let mut first = snapshot(
            date,
            &[
                (Codex, Some("same"), 35),
                (Claude, Some("same"), 50),
                (Codex, None, 30),
            ],
        );
        first.sessions[0].tokens = usage([10, 20, 0, 5]);
        first.sessions[1].tokens = usage([20, 10, 5, 15]);
        first.tools = BTreeMap::from([
            (Codex, usage([40, 20, 0, 5])),
            (Claude, first.sessions[1].tokens),
        ]);
        let first = temp.store().record(&first).unwrap();
        assert_eq!(first.parts, [60, 30, 5, 20]);

        let mut next = snapshot(date, &[(Codex, Some("same"), 35)]);
        let replacement = usage([7, 23, 0, 5]);
        next.sessions[0].tokens = replacement;
        next.tools.insert(Codex, replacement);
        let current = temp.store().record(&next).unwrap();
        assert_eq!(current.parts, [27, 33, 5, 20]);
        assert_eq!(current.tokens, crate::usage::core_counts(35, 50));
        assert_eq!(
            temp.store()
                .history(current.day)
                .daily(current.day)
                .unwrap()
                .parts,
            current.parts
        );
    }

    #[test]
    fn malformed_and_legacy_categories_do_not_discard_saved_totals() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let date = "2026-12-01";
        let day = date.parse().unwrap();
        fs::create_dir_all(&store.dir).unwrap();
        let malformed = (0..192).fold(serde_json::Value::Null, |value, _| {
            serde_json::Value::Array(vec![value])
        });
        let archive = serde_json::json!({
            "day": date,
            "tools": {
                "codex": {
                    "sessions": { "legacy": 25, "bad": 15, "wrong": 8, "overflow": 6, "known": 12 },
                    "unattributed": 9,
                    "session_parts": {
                        "bad": malformed,
                        "wrong": [0, 0, 0, 7],
                        "overflow": [u64::MAX, 1, 0, 0],
                        "known": [2, 3, 4, 3],
                        "orphan": [800, 0, 0, 0]
                    },
                    "unattributed_parts": [1, 2]
                },
                "claude": { "sessions": { "older": 5 }, "unattributed": 0, "session_parts": true }
            }
        });
        fs::write(store.day_path(day), store.encode(archive).unwrap()).unwrap();
        let restored = store.history(day);
        let prior = restored.daily(day).unwrap();
        assert_eq!(prior.tokens, crate::usage::core_counts(75, 5));
        assert_eq!(prior.parts, [2, 3, 4, 3]);

        let reappeared = snapshot(date, &[(Tool::Codex, Some("legacy"), 25)]);
        let refreshed = store.record(&reappeared).unwrap();
        assert_eq!(refreshed.tokens, crate::usage::core_counts(66, 5));
        assert_eq!(refreshed.parts, [27, 3, 4, 3]);
        assert_eq!(
            temp.store().history(day).daily(day).unwrap().parts,
            refreshed.parts
        );
    }

    #[test]
    fn cached_usage_sources_keep_separate_history_in_the_same_desktop_profile() {
        use Tool::*;
        let temp = Fixture::new();
        let day = "2026-12-01";
        let date = day.parse().unwrap();
        let source_config = |name: &str| Sources {
            cursor: Some(name.into()),
            antigravity: Some(name.into()),
            amp: Some(name.into()),
            ..Sources::default()
        };
        temp.store()
            .with_sources(source_config("first"))
            .record(&snapshot(
                day,
                &[
                    (Codex, Some("same-local-session"), 10),
                    (Cursor, Some("first-account"), 20),
                    (Antigravity, Some("first-cache"), 40),
                    (Amp, Some("first-thread"), 60),
                ],
            ))
            .unwrap();

        let mut second = temp.store().with_sources(source_config("second"));
        assert_eq!(
            second.activity(date).history.days[0].tokens,
            crate::usage::core_counts(10, 0)
        );
        assert_eq!(second.activity(date).history.days[0].parts, [10, 0, 0, 0]);
        second
            .record(&snapshot(
                day,
                &[
                    (Cursor, Some("second-account"), 30),
                    (Antigravity, Some("second-cache"), 50),
                    (Amp, Some("second-thread"), 70),
                ],
            ))
            .unwrap();
        let retained = |source| {
            temp.store()
                .with_sources(source_config(source))
                .activity(date)
                .history
                .days[0]
                .tokens
        };
        assert_eq!(retained("first")[Cursor.index()], 20);
        assert_eq!(retained("second")[Cursor.index()], 30);
        assert_eq!(retained("second")[Codex.index()], 10);
        assert_eq!(retained("first")[Antigravity.index()], 40);
        assert_eq!(retained("second")[Antigravity.index()], 50);
        assert_eq!(retained("first")[Amp.index()], 60);
        assert_eq!(retained("second")[Amp.index()], 70);
    }

    #[test]
    fn archive_size_fallback_drops_active_categories_before_inactive_sources() {
        let temp = Fixture::new();
        let date = "2026-12-01";
        let day = date.parse().unwrap();
        let source = |name: &str| Sources {
            cursor: Some(name.into()),
            ..Sources::default()
        };
        temp.store()
            .with_sources(source("inactive"))
            .record(&snapshot(date, &[(Tool::Cursor, Some("saved"), 40)]))
            .unwrap();
        let mut active = temp.store().with_sources(source("active"));
        active
            .record(&snapshot(date, &[(Tool::Cursor, Some("current"), 80)]))
            .unwrap();
        let mut trimmed = active.read_day(day).unwrap();
        trimmed.clear_matching_parts(&active.sources);
        let limit = active.encode(&trimmed).unwrap().len() as u64;

        let mut data = active.read_day(day).unwrap();
        let (bytes, kept) = active.encode_day(&mut data, limit).unwrap();
        assert!(!kept);
        assert!(bytes.len() as u64 <= limit);
        let archived: Scoped<Day> = serde_json::from_slice(&bytes).unwrap();
        let inactive = archived.value.total(&source("inactive")).unwrap();
        assert_eq!(inactive.tokens[Tool::Cursor.index()], 40);
        assert_eq!(inactive.parts, [40, 0, 0, 0]);
        let current = archived.value.total(&active.sources).unwrap();
        assert_eq!(current.tokens[Tool::Cursor.index()], 80);
        assert_eq!(current.parts, [0; 4]);
    }

    #[test]
    fn live_history_replaces_missing_sessions_without_reading_or_writing_the_archive() {
        let temp = Fixture::new();
        let date = "2026-11-01";
        let through = "2026-12-12".parse().unwrap();
        let first = snapshot(date, &[(Tool::Codex, Some("deleted"), 27)]);
        let mut archive = temp.store();
        archive.record(&first).unwrap();
        archive.save_today(&first, "scanner").unwrap();
        let mut live = temp.store().without_archive();
        assert!(live.load_today(first.day, "scanner").is_none());
        assert!(live.activity(through).history.days.is_empty());
        live.record(&first).unwrap();
        assert_eq!(
            live.activity(through).history.days[0].tokens[Tool::Codex.index()],
            27
        );
        let empty = snapshot(date, &[]);
        live.record(&empty).unwrap();
        live.save_today(&empty, "scanner").unwrap();
        assert_eq!(
            live.activity(through).history.days[0].tokens[Tool::Codex.index()],
            0
        );
        let mut reopened = temp.store();
        assert_eq!(
            reopened.activity(through).history.days[0].tokens[Tool::Codex.index()],
            27
        );
        assert_eq!(reopened.load_today(first.day, "scanner").unwrap().total, 27);
    }

    #[test]
    fn today_reopens_only_for_the_saved_day_scanner_roots_and_zone() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let saved = snapshot("2026-11-30", &[(Tool::Codex, Some("active"), 42)]);
        store.save_today(&saved, "first scanner").unwrap();
        store.record(&saved).unwrap();
        let loaded = temp.store().load_today(saved.day, "first scanner").unwrap();
        assert_eq!(loaded.sessions[0].models["test-model"].input, 42);
        assert!(store.load_today(saved.day, "other scanner").is_none());
        assert!(
            store
                .load_today(saved.day.succ_opt().unwrap(), "first scanner")
                .is_none()
        );
        for mut other in [
            Store::new(&temp.0, "other roots", "America/Chicago"),
            Store::new(&temp.0, "fixture roots", "UTC"),
        ] {
            assert!(other.load_today(saved.day, "first scanner").is_none());
            assert!(other.history(saved.day).days.is_empty());
            fs::create_dir_all(&other.dir).unwrap();
            fs::copy(store.dir.join("today.json"), other.dir.join("today.json")).unwrap();
            fs::copy(store.day_path(saved.day), other.day_path(saved.day)).unwrap();
            assert!(other.load_today(saved.day, "first scanner").is_none());
            assert!(other.history(saved.day).days.is_empty());
            assert!(other.record(&saved).is_err());
        }
    }

    #[test]
    fn retains_the_day_before_the_last_thirty_and_distinguishes_known_empty_days() {
        let temp = Fixture::new();
        let mut store = temp.store();
        for day in [
            "2026-10-31",
            "2026-11-01",
            "2026-11-02",
            "2026-11-30",
            "2026-12-01",
            "2026-12-31",
        ] {
            store.record(&snapshot(day, &[])).unwrap();
        }
        let days = |history: History| {
            history
                .days
                .iter()
                .map(|v| v.day.to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            days(store.history("2026-12-01".parse().unwrap())),
            ["2026-11-01", "2026-11-02", "2026-11-30", "2026-12-01"]
        );
        let month = store.history("2026-12-31".parse().unwrap());
        assert_eq!(month.through, "2026-12-31".parse::<NaiveDate>().unwrap());
        assert_eq!(month.days[0].tokens, empty_tool_counts::<u64>());
        assert_eq!(days(month), ["2026-12-01", "2026-12-31"]);
    }

    #[test]
    fn activity_reopens_the_rolling_window_without_expanding_regular_history() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let today = "2026-12-31".parse().unwrap();
        let first = activity_start(today);
        for day in [first.pred_opt().unwrap(), first, today] {
            store
                .record(&snapshot(
                    &day.to_string(),
                    &[(Tool::Codex, Some("seen"), 42)],
                ))
                .unwrap();
        }
        let mut reopened = temp.store();
        assert_eq!(reopened.history(today).days.len(), 1);
        let archive = reopened.activity(today);
        assert_eq!(
            archive
                .history
                .days
                .iter()
                .map(|d| (d.day, d.tokens[Tool::Codex.index()]))
                .collect::<Vec<_>>(),
            [(first, 42), (today, 42)]
        );
        assert_eq!(
            archive.active_dates.as_deref(),
            Some(&[first.pred_opt().unwrap(), first, today][..])
        );
        let older = first.pred_opt().unwrap();
        fs::write(reopened.day_path(older), b"unreadable retained day").unwrap();
        let archive = reopened.activity(today);
        assert!(archive.rolling_complete);
        assert!(archive.active_dates.is_none());
        assert_eq!(archive.history.days.len(), 2);
        assert_eq!(reopened.history(today).days.len(), 1);
    }

    #[test]
    fn corrupt_days_are_kept_aside_and_rebuilt_from_current_logs() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let today = snapshot("2026-12-11", &[(Tool::Codex, Some("current"), 42)]);
        let yesterday = snapshot("2026-12-10", &[]);
        let kept = |name: &str| fs::read(temp.store().dir.join(name)).unwrap();
        for corrupt in ["first", "second"] {
            fs::create_dir_all(&store.dir).unwrap();
            fs::write(store.day_path(today.day), corrupt).unwrap();
            let total = store.record(&today).unwrap();
            assert_eq!(total.tokens, crate::usage::core_counts(42, 0));
        }
        assert_eq!(kept("2026-12-11.unreadable-1.json"), b"first");
        assert_eq!(kept("2026-12-11.unreadable-2.json"), b"second");

        // A past day whose logs are gone stays unavailable instead of becoming zero.
        fs::write(store.day_path(yesterday.day), "").unwrap();
        for _ in 0..2 {
            let archive = store.activity(today.day);
            assert!(archive.rolling_complete);
            assert!(archive.active_dates.is_none());
            assert_eq!(archive.history.days.len(), 1);
            store.record(&yesterday).unwrap();
        }
        assert_eq!(kept("2026-12-10.unreadable-1.json"), b"");
        assert!(!store.day_path(yesterday.day).exists());
        assert!(store.retained_sessions(today.day, &[], || false).limited);
    }

    #[test]
    fn clearing_removes_every_archive_and_leaves_other_files() {
        let temp = Fixture::new();
        clear(&temp.0.join("missing")).unwrap();
        let day = "2026-07-04".parse().unwrap();
        let usage = snapshot("2026-07-04", &[(Tool::Codex, Some("gone"), 7)]);
        let mut stores = [
            temp.store(),
            Store::new(&temp.0, "other roots", "America/Chicago"),
        ];
        for store in &mut stores {
            store.record(&usage).unwrap();
            store.save_today(&usage, "key").unwrap();
        }
        let folder = stores[0].dir.clone();
        let copy = temp.0.join(format!(
            "{} - Copy",
            folder.file_name().unwrap().to_str().unwrap()
        ));
        let linked = temp.0.join("elsewhere");
        for other in [&copy, &linked] {
            fs::create_dir(other).unwrap();
        }
        let link = temp.0.join(format!("{ARCHIVE_PREFIX}{:016x}", 1));
        link_folder(&linked, &link);
        assert!(link.is_dir());
        fs::write(folder.join(STAGING_FILE), "{").unwrap();
        let links = ["project-roots.json", "project-roots.unreadable-2.json"];
        let links = links.map(|name| temp.0.join(name));
        for path in &links {
            fs::write(path, "[]").unwrap();
        }
        let kept = [
            temp.0.join("collection.json"),
            temp.0.join("project-roots.notes.json"),
            folder.join("2026-07-03.unreadable-1.json"),
            folder.join("2026-7-4.json"),
            folder.join("notes.txt"),
            copy.join("2026-07-04.json"),
            linked.join("2026-07-04.json"),
        ];
        for path in &kept {
            fs::write(path, "{}").unwrap();
        }
        clear(&temp.0).unwrap();
        for path in &kept {
            assert!(path.is_file(), "{}", path.display());
        }
        assert!(!links.iter().any(|path| path.exists()));
        assert!(!folder.join(STAGING_FILE).exists() && !folder.join(TODAY_FILE).exists());
        for store in &mut stores {
            assert!(store.history(day).days.is_empty());
            assert!(store.load_today(day, "key").is_none());
        }
        // The next scan starts a new archive in the same place.
        stores[0].record(&usage).unwrap();
        assert_eq!(temp.store().history(day).days.len(), 1);
    }

    // Elsewhere an open file can be removed.
    #[cfg(windows)]
    #[test]
    fn clearing_continues_past_a_locked_file_and_reports_it() {
        use std::os::windows::fs::OpenOptionsExt;

        let temp = Fixture::new();
        let mut stores = [
            temp.store(),
            Store::new(&temp.0, "other roots", "America/Chicago"),
        ];
        let days = ["2026-07-03", "2026-07-04", "2026-07-05"];
        for store in &mut stores {
            for day in days {
                let usage = snapshot(day, &[(Tool::Codex, Some("gone"), 7)]);
                store.record(&usage).unwrap();
            }
        }
        let paths = days.map(|day| stores.each_ref().map(|s| s.day_path(day.parse().unwrap())));
        let locks = paths[0]
            .each_ref()
            .map(|path| File::options().read(true).share_mode(0).open(path).unwrap());
        assert!(clear(&temp.0).is_err());
        assert!(paths[0].iter().all(|path| path.exists()));
        assert!(paths[1..].iter().flatten().all(|path| !path.exists()));
        drop(locks);
        clear(&temp.0).unwrap();
        assert!(!paths[0].iter().any(|path| path.exists()));
    }

    #[test]
    fn failed_reads_and_other_formats_leave_the_saved_day_in_place() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let observation = snapshot("2026-12-11", &[(Tool::Codex, Some("saved"), 42)]);
        store.record(&observation).unwrap();
        let path = store.day_path(observation.day);
        let saved = fs::read(&path).unwrap();
        let locked = shut(&path);
        let mut reopened = temp.store();
        assert!(reopened.record(&observation).is_err());
        assert!(!reopened.activity(observation.day).rolling_complete);
        drop(locked);
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert!(reopened.activity(observation.day).active_dates.is_some());

        let newer = store
            .encode(serde_json::json!({ "day": "2026-12-11", "tools": { "future-tool": {} } }))
            .unwrap();
        fs::write(&path, &newer).unwrap();
        assert!(store.record(&observation).is_err());
        assert!(!store.activity(observation.day).rolling_complete);
        assert_eq!(fs::read(&path).unwrap(), newer);
        assert!(store.set_aside_days().is_empty());
    }
}
