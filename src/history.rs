pub(crate) use crate::calendar::activity_start;
use crate::usage::{ByTool, Session, Snapshot, Tokens, Tool, empty_tool_counts};
use chrono::{Datelike, Days, NaiveDate};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const RETAIN_DAYS: u64 = 400;
const RETAINED_SESSIONS_LIMIT: usize = 50_000;
const RETAINED_SAMPLES_LIMIT: usize = 250_000;
const RETAINED_READ_LIMIT: u64 = 256 * 1024 * 1024;
pub fn window_start(through: NaiveDate) -> NaiveDate {
    let rolling = through
        .checked_sub_days(Days::new(29))
        .unwrap_or(NaiveDate::MIN);
    rolling.min(through.with_day(1).unwrap_or(through))
}

#[derive(Clone, Copy, Debug)]
pub struct DailyTotal {
    pub day: NaiveDate,
    pub tokens: ByTool<u64>,
}

#[derive(Clone, Debug)]
pub struct History {
    pub through: NaiveDate,
    pub days: Arc<[DailyTotal]>,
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

pub(crate) struct SessionCount {
    pub tool: Tool,
    pub identity: [u8; 32],
    pub tokens: u64,
    pub codex_title_key: Option<[u8; 32]>,
}

impl SessionDay {
    pub(crate) fn today(snapshot: &Snapshot, room: &mut usize) -> Option<Self> {
        let totals = DailyTotal {
            day: snapshot.day,
            tokens: Tool::ALL
                .map(|tool| snapshot.tools.get(&tool).map_or(0, |tokens| tokens.total())),
        };
        Self::from_scan(snapshot, totals, room, |_| true)
    }

    fn from_scan(
        snapshot: &Snapshot,
        totals: DailyTotal,
        room: &mut usize,
        tracks: impl Fn(Tool) -> bool,
    ) -> Option<Self> {
        let mut sessions = Vec::new();
        for session in snapshot.sessions.iter().filter(|row| tracks(row.tool)) {
            let tokens = session.total();
            if tokens > 0 {
                *room = room.checked_sub(1)?;
                sessions.push(SessionCount {
                    tool: session.tool,
                    identity: Sha256::digest(session.id.as_bytes()).into(),
                    tokens,
                    codex_title_key: (session.tool == Tool::Codex)
                        .then(|| crate::transcripts::codex_title_key(&session.id))
                        .flatten(),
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

#[derive(Default, Serialize, Deserialize)]
struct ToolDay {
    sessions: BTreeMap<String, u64>,
    unattributed: u64,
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
}

#[derive(Clone, Default)]
pub struct Sources {
    pub cursor: Option<String>,
    pub antigravity: Option<String>,
    pub amp: Option<String>,
    pub catpaw: bool,
}

impl Sources {
    fn tracks(&self, tool: Tool) -> bool {
        tool != Tool::CatPaw || self.catpaw
    }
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
        self.tools
            .iter()
            .chain(scoped)
            .filter(|(tool, _)| sources.tracks(**tool))
    }

    fn total(&self, sources: &Sources) -> io::Result<DailyTotal> {
        let mut tokens = empty_tool_counts();
        for (&tool, counts) in self.matching_tools(sources) {
            tokens[tool.index()] = counts
                .sessions
                .values()
                .copied()
                .try_fold(counts.unattributed, u64::checked_add)
                .ok_or_else(invalid)?;
        }
        tokens
            .into_iter()
            .try_fold(0, u64::checked_add)
            .ok_or_else(invalid)?;
        Ok(DailyTotal {
            day: self.day,
            tokens,
        })
    }

    fn observe(&mut self, snapshot: &Snapshot, sources: &Sources) -> io::Result<bool> {
        let mut changed = false;
        let mut identified = BTreeMap::<Tool, u64>::new();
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
            let sum = identified.entry(session.tool).or_default();
            *sum = sum.checked_add(value).ok_or_else(invalid)?;
            if counts.sessions.get(&session.id) != Some(&value) {
                counts.sessions.insert(session.id.clone(), value);
                changed = true;
            }
        }
        for tool in Tool::ALL.into_iter().filter(|&tool| sources.tracks(tool)) {
            let total = snapshot
                .tools
                .get(&tool)
                .map(checked_tokens)
                .transpose()?
                .unwrap_or(0);
            let unattributed = total
                .checked_sub(identified.get(&tool).copied().unwrap_or(0))
                .ok_or_else(invalid)?;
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
                changed |= counts.unattributed != unattributed;
                counts.unattributed = unattributed;
            }
        }
        Ok(changed)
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

pub struct Store {
    dir: PathBuf,
    scope: Scope,
    sources: Sources,
    // Compare file stamps so another instance's archive updates become visible.
    totals: BTreeMap<NaiveDate, (SystemTime, u64, DailyTotal)>,
    pruned: Option<NaiveDate>,
    live: Option<BTreeMap<NaiveDate, DailyTotal>>,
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
            dir: root.join(format!("history-v1-{hash:016x}")),
            scope: Scope {
                source_key: source_key.into(),
                timezone: timezone.into(),
            },
            sources: Sources::default(),
            totals: BTreeMap::new(),
            pruned: None,
            live: None,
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
        let file: Scoped<T> = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if file.scope != self.scope {
            return Err(invalid());
        }
        Ok(file.value)
    }

    fn read_day(&self, day: NaiveDate) -> io::Result<Day> {
        let data: Day = self.read(&self.day_path(day))?;
        if data.day != day {
            return Err(invalid());
        }
        Ok(data)
    }

    fn lock(&self) -> io::Result<File> {
        fs::create_dir_all(&self.dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("write.lock"))?;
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
        Ok(lock)
    }

    // Caller owns the scope lock. A crash can leave a staging file, which the
    // next writer reuses. rename replaces the target atomically on Windows.
    fn write<T: Serialize>(&self, path: &Path, value: T) -> io::Result<()> {
        let bytes = serde_json::to_vec(&Scoped {
            scope: self.scope.clone(),
            value,
        })?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(invalid());
        }
        let staging = self.dir.join("pending.tmp");
        let mut file = File::create(&staging)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(staging, path)
    }

    pub fn load_today(&self, day: NaiveDate, scanner_key: &str) -> Option<Snapshot> {
        if self.live.is_some() {
            return None;
        }
        let saved: Today<Snapshot> = self.read(&self.dir.join("today.json")).ok()?;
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
            &self.dir.join("today.json"),
            Today {
                snapshot,
                scanner_key: scanner_key.into(),
            },
        )
    }

    pub fn record(&mut self, snapshot: &Snapshot) -> io::Result<DailyTotal> {
        if let Some(live) = &mut self.live {
            let mut tokens = empty_tool_counts();
            for (&tool, counts) in snapshot
                .tools
                .iter()
                .filter(|&(&tool, _)| self.sources.tracks(tool))
            {
                tokens[tool.index()] = checked_tokens(counts)?;
            }
            tokens
                .into_iter()
                .try_fold(0, u64::checked_add)
                .ok_or_else(invalid)?;
            let total = DailyTotal {
                day: snapshot.day,
                tokens,
            };
            live.insert(total.day, total);
            return Ok(total);
        }
        let _lock = self.lock()?;
        let day = snapshot.day;
        let (mut data, new_day) = match self.read_day(day) {
            Ok(data) => (data, false),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (
                Day {
                    day,
                    tools: BTreeMap::new(),
                    cursor: BTreeMap::new(),
                    antigravity: BTreeMap::new(),
                    amp: BTreeMap::new(),
                },
                true,
            ),
            Err(error) => return Err(error),
        };
        let changed = data.observe(snapshot, &self.sources)?;
        let total = data.total(&self.sources)?;
        let path = self.day_path(day);
        if changed || new_day {
            self.write(&path, data)?;
        }
        if let Ok(metadata) = path.metadata()
            && let Ok(stamp) = metadata.modified()
        {
            self.totals.insert(day, (stamp, metadata.len(), total));
        }
        Ok(total)
    }

    pub fn history(&mut self, through: NaiveDate) -> History {
        self.history_since(window_start(through), through)
    }

    pub(crate) fn session_day(
        &self,
        snapshot: &Snapshot,
        totals: DailyTotal,
        room: &mut usize,
    ) -> Option<SessionDay> {
        SessionDay::from_scan(snapshot, totals, room, |tool| self.sources.tracks(tool))
    }

    pub(crate) fn extra_session_day(
        &self,
        snapshot: &Snapshot,
        room: &mut usize,
    ) -> Option<SessionDay> {
        let totals = DailyTotal {
            day: snapshot.day,
            tokens: Tool::ALL.map(|tool| {
                snapshot
                    .tools
                    .get(&tool)
                    .filter(|_| self.sources.tracks(tool))
                    .map_or(0, |tokens| tokens.total())
            }),
        };
        self.session_day(snapshot, totals, room)
    }

    pub fn activity(&mut self, through: NaiveDate) -> History {
        self.history_since(crate::calendar::activity_scan_start(through), through)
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
        let mut limited = false;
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
                    if tokens == 0 || known.contains(&(tool, id.as_str())) {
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

    fn history_since(&mut self, start: NaiveDate, through: NaiveDate) -> History {
        if let Some(live) = &self.live {
            return History {
                through,
                days: live
                    .range(start..=through)
                    .map(|(_, total)| *total)
                    .collect(),
            };
        }
        if !self.dir.is_dir() {
            return History {
                through,
                days: Arc::from([]),
            };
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
        for day in start.iter_days().take_while(|day| *day <= through) {
            let Ok(metadata) = self.day_path(day).metadata() else {
                continue;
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
            }
        }
        History {
            through,
            days: days.into(),
        }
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
    fn a_saved_retained_title_still_matches_its_tool_name() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let key = (Tool::Codex, "fixture".to_owned());
        let mut index = crate::session_history::SessionIndex::new(Vec::new(), Default::default());
        index.add_retained(
            RetainedSessions {
                rows: vec![RetainedSession {
                    tool: key.0,
                    id: key.1.clone(),
                    samples: vec![(day, 140)],
                }],
                limited: false,
            },
            BTreeMap::from([(
                key,
                crate::transcripts::SessionSource {
                    title: Some("Warehouse count audit".to_owned()),
                    ..Default::default()
                },
            )]),
        );
        assert_eq!(
            index.search(
                "codex warehouse",
                None,
                crate::session_history::SessionRange::AllDates,
                day,
                &BTreeMap::new(),
            ),
            [0]
        );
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
            second.activity(date).days[0].tokens,
            crate::usage::core_counts(10, 0)
        );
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
        assert!(live.activity(through).days.is_empty());
        live.record(&first).unwrap();
        assert_eq!(
            live.activity(through).days[0].tokens[Tool::Codex.index()],
            27
        );
        let empty = snapshot(date, &[]);
        live.record(&empty).unwrap();
        live.save_today(&empty, "scanner").unwrap();
        assert_eq!(
            live.activity(through).days[0].tokens[Tool::Codex.index()],
            0
        );
        let mut reopened = temp.store();
        assert_eq!(
            reopened.activity(through).days[0].tokens[Tool::Codex.index()],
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
    fn retains_month_start_or_last_thirty_and_distinguishes_known_empty_days() {
        let temp = Fixture::new();
        let mut store = temp.store();
        for day in [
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
            ["2026-11-02", "2026-11-30", "2026-12-01"]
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
        assert_eq!(
            reopened
                .activity(today)
                .days
                .iter()
                .map(|d| (d.day, d.tokens[Tool::Codex.index()]))
                .collect::<Vec<_>>(),
            [(first, 42), (today, 42)]
        );
        assert_eq!(reopened.history(today).days.len(), 1);
    }

    #[test]
    fn unreadable_day_is_omitted_and_preserved_on_disk() {
        let temp = Fixture::new();
        let mut store = temp.store();
        let observation = snapshot("2026-12-11", &[]);
        store.record(&observation).unwrap();
        let path = store.day_path(observation.day);
        fs::write(&path, b"incomplete archive").unwrap();
        assert!(store.history(observation.day).days.is_empty());
        assert!(store.record(&observation).is_err());
        assert_eq!(fs::read(path).unwrap(), b"incomplete archive");
    }
}
