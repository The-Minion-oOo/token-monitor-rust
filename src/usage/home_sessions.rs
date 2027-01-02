use super::dashboard_work::Row;
use super::device_work::Activity;
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::project_roots::Project;
use super::wsl::RunningDistributions;
use super::{Config, Session, Snapshot, Tool, claude_activity, month_start};
use crate::hub::fixed_ranges::outbound::TurnState;
use crate::platform::local_directory;
use crate::session_activity::{Context, Live, PromptCache, Reading, Setup, State, recent_rollouts};
use crate::session_history::GroupKind;
use crate::transcripts::{
    ClaudeActivityCatalog, SessionSource, Sources, TitleCache, process_tool, t3, transcript_id,
};
use chrono::{DateTime, NaiveDate, Utc};

pub(crate) const HOME_DEFAULT_ROWS: u8 = 5;
pub(crate) const HOME_MAX_ROWS: u8 = 50;
const ACTIVITY_MS: i64 = 10 * 60 * 1000;
const MINUTE_MS: i64 = 60_000;
/// Claude's prompt cache can outlast the activity by up to an hour.
const READING_MS: i64 = 60 * MINUTE_MS;
/// How soon a state is read again that ends after 30 seconds, while nothing else asks for it.
const CALM_POLL: Duration = Duration::from_secs(20);
const LOOKUP_RETRY: Duration = Duration::from_secs(15);
const LOOKUP_BUDGET: Duration = budget(120);
const ACTIVITY_BUDGET: Duration = budget(100);
const LEASE_BUDGET: Duration = budget(50);
/// The wait for another look, which doubles each time.
const RETRY_DELAY: Duration = Duration::from_millis(750);
const MAX_LOOKUP_RETRIES: u8 = 3;

/// The most time one update spends on a step. A test gets more, since a busy PC can take it all.
const fn budget(millis: u64) -> Duration {
    Duration::from_millis(if cfg!(test) { millis * 100 } else { millis })
}

type Key = (Tool, String);

fn active_within(window_ms: i64, last_active_ms: Option<i64>, now_ms: i64) -> bool {
    last_active_ms.is_some_and(|stamp| (0..=window_ms).contains(&now_ms.saturating_sub(stamp)))
}

fn recently_active(last_active_ms: Option<i64>, now_ms: i64) -> bool {
    active_within(ACTIVITY_MS, last_active_ms, now_ms)
}

fn written_lately(transcript: &crate::transcripts::Transcript, now: DateTime<Utc>) -> bool {
    let written = std::fs::metadata(&transcript.path).and_then(|meta| meta.modified());
    let written = written
        .ok()
        .map(|at| DateTime::<Utc>::from(at).timestamp_millis());
    active_within(READING_MS, written, now.timestamp_millis())
}

/// Whole minutes until a prompt cache runs out.
pub(crate) fn minutes_left(ends_ms: i64, now: DateTime<Utc>) -> Option<i64> {
    let left = ends_ms - now.timestamp_millis();
    (1..=READING_MS)
        .contains(&left)
        .then(|| (left + MINUTE_MS - 1) / MINUTE_MS)
}

/// A session that works before its usage is recorded: a Claude process, or a log Codex just wrote.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ClaudeProcessSession {
    pub(crate) since_ms: i64,
    lease: claude_activity::Lease,
    pub(crate) source: SessionSource,
    pub(crate) source_search_complete: bool,
}

impl ClaudeProcessSession {
    #[cfg(test)]
    pub(crate) fn fixture(state: State, now_ms: i64) -> Self {
        Self {
            since_ms: now_ms,
            lease: claude_activity::Lease::new(state, now_ms),
            source: SessionSource::default(),
            source_search_complete: false,
        }
    }

    pub(crate) fn state(&self, now_ms: i64) -> Option<State> {
        self.expires_after(now_ms).map(|_| self.lease.state)
    }

    pub(crate) fn expires_after(&self, now_ms: i64) -> Option<Duration> {
        self.lease.expires_after(now_ms)
    }

    fn active(&self, now_ms: i64) -> bool {
        self.lease.active(now_ms)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SessionPreviews {
    pub(crate) recorded: Vec<HomeSession>,
    pub(crate) claude: BTreeMap<String, ClaudeProcessSession>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HomeSession {
    pub key: Key,
    pub tokens: u128,
    pub last_active_ms: Option<i64>,
    models: Models,
    pub title: Option<String>,
    /// The name of its project, read for a session without a title.
    pub project: Option<String>,
    /// The session of the same tool that started this one.
    pub(crate) parent: Option<String>,
    pub(crate) setup: Setup,
    live: Live,
    lease: Option<claude_activity::Lease>,
    /// Only its last use says whether it runs.
    by_use: bool,
    /// The other device that ran it.
    pub(crate) device: Option<Arc<str>>,
    pub(crate) device_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Models {
    #[default]
    None,
    One(String),
    Many(Arc<[String]>),
}

impl Models {
    fn collect<'a>(mut names: impl Iterator<Item = &'a String>) -> Self {
        match (names.next(), names.next()) {
            (Some(first), Some(second)) => {
                let names = [first, second].into_iter().chain(names).cloned();
                Self::Many(names.collect())
            }
            (Some(name), None) => Self::One(name.clone()),
            _ => Self::None,
        }
    }

    fn names(&self) -> &[String] {
        match self {
            Self::None => &[],
            Self::One(name) => std::slice::from_ref(name),
            Self::Many(names) => names,
        }
    }
}

impl SessionPreviews {
    pub(crate) fn remove_titles(&mut self) {
        for row in &mut self.recorded {
            row.title = None;
        }
        for process in self.claude.values_mut() {
            process.source.title = None;
        }
    }
}

/// Cursor's bots work elsewhere, and their usage can come long after they are done.
fn cloud(session: &Session) -> bool {
    session.provider_name() == GroupKind::GrokBot.name()
}

impl HomeSession {
    pub(crate) fn new(session: &Session) -> Self {
        let models = session
            .models
            .iter()
            .filter_map(|(name, row)| (row.total() > 0).then_some(name));
        Self {
            key: (session.tool, session.id.clone()),
            tokens: session.total().into(),
            last_active_ms: session.last_active_ms,
            models: Models::collect(models),
            title: session.metadata.title.clone(),
            project: None,
            parent: session.metadata.parent.clone(),
            setup: Setup::default(),
            live: Live::default(),
            lease: None,
            by_use: !session.tool.records_activity() && !cloud(session),
            device: None,
            device_name: None,
        }
    }

    pub(crate) fn models(&self) -> &[String] {
        self.models.names()
    }

    #[cfg(all(test, desktop))]
    pub(crate) fn set_test_model(&mut self, name: &str) {
        self.models = Models::One(name.into());
    }

    /// A session from its usage alone, without what its log says.
    pub(crate) fn from_usage(session: &Session) -> Self {
        Self {
            by_use: !cloud(session),
            ..Self::new(session)
        }
    }

    /// A session that another device shares, with what it says about its state.
    pub(super) fn shared(row: &Row, setup: &Setup, activity: Option<&Activity>) -> Self {
        let title = Some(row.recorded_title()).filter(|title| !title.is_empty());
        Self {
            title: title.map(str::to_owned),
            project: row.session.projects.first().cloned(),
            setup: setup.clone(),
            live: Live {
                state: activity.map_or(State::Idle, |activity| activity.state),
                finished: activity.is_some_and(|activity| activity.finished),
                context: activity.and_then(|activity| activity.context),
                cache: activity.and_then(|activity| activity.cache),
                ..Live::default()
            },
            lease: activity
                .and_then(|activity| activity.seen)
                .map(|(state, at)| claude_activity::Lease::new(state, at)),
            by_use: activity.is_none_or(|activity| !activity.known) && !cloud(&row.session),
            device: row.owner.clone(),
            ..Self::new(&row.session)
        }
    }

    /// Takes in the usage and the activity of a session it started.
    fn take_in(&mut self, child: &Self, now: DateTime<Utc>) {
        self.tokens += child.tokens;
        self.last_active_ms = self.last_active_ms.max(child.last_active_ms);
        match child.state(now) {
            State::Running => self.live.subagent = true,
            State::Waiting if self.live.state == State::Idle => self.live.state = State::Waiting,
            _ => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture(session: &Session, setup: Setup, live: Live) -> Self {
        Self {
            setup,
            live,
            ..Self::new(session)
        }
    }

    fn recently_active(&self, now: DateTime<Utc>) -> bool {
        recently_active(self.last_active_ms, now.timestamp_millis())
    }

    fn readable(&self, now: DateTime<Utc>) -> bool {
        active_within(READING_MS, self.last_active_ms, now.timestamp_millis())
    }

    pub(crate) fn state(&self, now: DateTime<Utc>) -> State {
        if let Some(lease) = self
            .lease
            .filter(|lease| lease.expires_after(now.timestamp_millis()).is_some())
        {
            return match lease.state {
                State::Idle if self.subagent_works(now) => State::Running,
                state => state,
            };
        }
        let used = self.by_use && !self.live.finished && self.recently_active(now);
        if used || self.subagent_works(now) {
            State::Running
        } else if self.recently_active(now) {
            self.live.state
        } else {
            State::Idle
        }
    }

    #[cfg(test)]
    pub(crate) fn seen_for_test(id: &str, state: State, used_ms: i64, seen_ms: i64) -> Self {
        Self {
            key: (Tool::Claude, id.into()),
            tokens: 1,
            last_active_ms: Some(used_ms),
            models: Models::None,
            title: None,
            project: None,
            parent: None,
            setup: Setup::default(),
            live: Live::default(),
            lease: Some(claude_activity::Lease::new(state, seen_ms)),
            by_use: false,
            device: None,
            device_name: None,
        }
    }

    /// What another device may know about its turn. Without it, that device goes by the last use.
    pub(crate) fn turn(&self, now: DateTime<Utc>) -> Option<((Tool, [u8; 32]), TurnState)> {
        let now_ms = now.timestamp_millis();
        let lease = self
            .lease
            .filter(|lease| lease.expires_after(now_ms).is_some());
        let mut turn = TurnState {
            state: self.state(now),
            finished: self.finished(now),
            seen_ms: lease.map(|lease| lease.observed_ms),
            context: self.live.context,
            setup: self.setup.clone(),
            cache: self.live.cache,
        };
        if self.by_use && lease.is_none() {
            (turn.state, turn.finished) = (State::Idle, false);
        }
        let key = (self.key.0, crate::history::session_identity(&self.key.1));
        (self.device.is_none() && turn != TurnState::default()).then_some((key, turn))
    }

    fn subagent_works(&self, now: DateTime<Utc>) -> bool {
        self.live.subagent && self.recently_active(now)
    }

    /// The last turn ended while the session is still recent.
    pub(crate) fn finished(&self, now: DateTime<Utc>) -> bool {
        let now_ms = now.timestamp_millis();
        self.live.finished
            && !self.live.subagent
            && self.recently_active(now)
            // An open app is idle after each turn, which takes nothing back.
            && self.lease.is_none_or(|lease| {
                lease.state == State::Idle || lease.expires_after(now_ms).is_none()
            })
    }

    /// The context window's use, until the session goes quiet.
    pub(crate) fn context(&self, now: DateTime<Utc>) -> Option<Context> {
        self.live
            .context
            .filter(|_| self.state(now) != State::Idle || self.finished(now))
    }

    /// The last known context size, also once the session is quiet.
    pub(crate) fn last_context(&self) -> Option<Context> {
        self.live.context
    }

    /// When Claude's prompt cache runs out.
    pub(crate) fn cache_ends_ms(&self) -> Option<i64> {
        self.live.cache.map(PromptCache::ends_ms)
    }

    pub(crate) fn cache_minutes(&self, now: DateTime<Utc>) -> Option<i64> {
        minutes_left(self.cache_ends_ms()?, now)
    }

    /// When the state or the context next changes by itself.
    pub(crate) fn settles_after(&self, now: DateTime<Utc>) -> Option<Duration> {
        let now_ms = now.timestamp_millis();
        let quiet = self
            .finished(now)
            .then(|| {
                self.last_active_ms
                    .map(|stamp| stamp + ACTIVITY_MS + 1 - now_ms)
            })
            .flatten()
            .map(|wait| Duration::from_millis(wait.max(1) as u64));
        quiet.into_iter().chain(self.expires_after(now)).min()
    }

    /// The same with the cache minutes.
    pub(crate) fn changes_after(&self, now: DateTime<Utc>) -> Option<Duration> {
        let minute = self.cache_minutes(now).and_then(|minutes| {
            let left = self.cache_ends_ms()? - now.timestamp_millis();
            Some(Duration::from_millis(
                (left - (minutes - 1) * MINUTE_MS).max(1) as u64,
            ))
        });
        minute.into_iter().chain(self.settles_after(now)).min()
    }

    pub(crate) fn expires_after(&self, now: DateTime<Utc>) -> Option<Duration> {
        if let Some(remaining) = self
            .lease
            .and_then(|lease| lease.expires_after(now.timestamp_millis()))
        {
            return Some(remaining);
        }
        let stamp = self.last_active_ms?;
        (self.state(now) != State::Idle).then(|| {
            let age = now.timestamp_millis().saturating_sub(stamp);
            Duration::from_millis((ACTIVITY_MS - age + 1) as u64)
        })
    }

    fn order(&self) -> (Reverse<Option<i64>>, &Key) {
        (Reverse(self.last_active_ms), &self.key)
    }
}

type Link<'a> = (Tool, &'a str, Option<&'a str>);

fn home_link(row: &HomeSession) -> Link<'_> {
    (row.key.0, &row.key.1, row.parent.as_deref())
}

fn session_link(session: &Session) -> Link<'_> {
    (
        session.tool,
        &session.id,
        session.metadata.parent.as_deref(),
    )
}

/// Follow each parent chain once. Missing parents end a group, while cycles leave each row alone.
fn group_roots<'a>(links: impl Iterator<Item = Link<'a>> + Clone) -> Option<Vec<usize>> {
    if links.clone().all(|(_, _, parent)| parent.is_none()) {
        return None;
    }
    let places: BTreeMap<_, _> = links
        .clone()
        .enumerate()
        .map(|(index, (tool, id, _))| ((tool, id), index))
        .collect();
    let parents: Vec<_> = links
        .map(|(tool, _, parent)| places.get(&(tool, parent?)).copied())
        .collect();
    #[derive(Clone, Copy)]
    enum Visit {
        New,
        Following,
        Finished(Option<usize>),
    }
    let mut visits = vec![Visit::New; parents.len()];
    let mut trail = Vec::new();
    for (start, _) in parents.iter().enumerate() {
        if !matches!(visits[start], Visit::New) {
            continue;
        }
        let mut index = start;
        let root = loop {
            match visits[index] {
                Visit::Finished(root) => break root,
                Visit::Following => break None,
                Visit::New => {
                    visits[index] = Visit::Following;
                    trail.push(index);
                    let Some(parent) = parents[index] else {
                        break Some(index);
                    };
                    index = parent;
                }
            }
        };
        for index in trail.drain(..) {
            visits[index] = Visit::Finished(root);
        }
    }
    Some(
        visits
            .into_iter()
            .enumerate()
            .map(|(index, visit)| match visit {
                Visit::Finished(Some(root)) => root,
                _ => index,
            })
            .collect(),
    )
}

/// Choose complete groups by most recent activity and keep groups with extra live rows too.
fn group_members(
    roots: &[usize],
    mut limit: usize,
    mut extra: impl FnMut(usize) -> bool,
) -> Vec<bool> {
    let mut visible = vec![false; roots.len()];
    for (index, &root) in roots.iter().enumerate() {
        if !visible[root] && (limit > 0 || extra(index)) {
            visible[root] = true;
            limit = limit.saturating_sub(1);
        }
    }
    roots.iter().map(|&root| visible[root]).collect()
}

/// The rows with the subagents under the session that started them, the newest first.
pub(crate) fn with_subagents(rows: &[HomeSession], now: DateTime<Utc>) -> Cow<'_, [HomeSession]> {
    let Some(roots) = group_roots(rows.iter().map(home_link)) else {
        return Cow::Borrowed(rows);
    };
    if roots.iter().enumerate().all(|(at, &root)| at == root) {
        return Cow::Borrowed(rows);
    }
    let mut grouped = BTreeMap::<_, (_, BTreeSet<_>)>::new();
    for (index, &root) in roots.iter().enumerate() {
        let row = &rows[index];
        let (group, models) = grouped
            .entry(root)
            .or_insert_with(|| (rows[root].clone(), BTreeSet::new()));
        models.extend(row.models());
        if root != index {
            group.take_in(row, now);
        }
    }
    let mut grouped: Vec<_> = grouped
        .into_values()
        .map(|(mut row, models)| {
            row.models = Models::collect(models.into_iter());
            row
        })
        .collect();
    grouped.sort_by(|a, b| a.order().cmp(&b.order()));
    Cow::Owned(grouped)
}

/// These sessions and the ones of other devices, in the order of the list.
pub(crate) fn with_other_devices(own: &[HomeSession], others: &[HomeSession]) -> Vec<HomeSession> {
    let mut rows: Vec<_> = own.iter().chain(others).cloned().collect();
    rows.sort_by(|a, b| a.order().cmp(&b.order()));
    rows
}

/// Take the same groups from restored usage before live session metadata is ready.
pub(crate) fn saved_home_sessions(
    snapshot: &Snapshot,
    limit: usize,
    titles: bool,
) -> Vec<HomeSession> {
    let roots = group_roots(snapshot.sessions.iter().map(session_link));
    let selected = roots.map(|roots| group_members(&roots, limit, |_| false));
    snapshot
        .sessions
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            selected
                .as_ref()
                .map_or(*index < limit, |rows| rows[*index])
        })
        .map(|(_, session)| {
            let mut row = HomeSession::new(session);
            row.title = row.title.filter(|_| titles);
            row
        })
        .collect()
}

#[derive(Default)]
pub(super) struct HomeSessions {
    day: Option<NaiveDate>,
    today: Vec<HomeSession>,
    extra_live_today: Vec<HomeSession>,
    previous_tokens: BTreeMap<Key, u128>,
    previous_recent: Vec<HomeSession>,
    titles: TitleCache,
    claude_titles: ClaudeActivityCatalog,
    sources: Sources,
    readings: BTreeMap<Key, Reading>,
    /// The project of each untitled session that was looked at.
    projects: BTreeMap<Key, Option<String>>,
    lookup_keys: BTreeSet<Key>,
    next_lookup: Option<Instant>,
    retry_at: Option<Instant>,
    lease_poll_at: Option<Instant>,
    retries: u8,
    last_published: SessionPreviews,
    /// Usage was collected since the last lookup.
    new_usage: bool,
}

impl HomeSessions {
    pub(super) fn clear(&mut self, day: NaiveDate) {
        *self = Self {
            day: Some(day),
            ..Self::default()
        };
    }

    pub(super) fn today(&mut self, snapshot: &Snapshot) {
        if self.day != Some(snapshot.day) {
            self.clear(snapshot.day);
        }
        self.today = snapshot
            .sessions
            .iter()
            .take(usize::from(HOME_MAX_ROWS))
            .map(HomeSession::new)
            .collect();
        self.new_usage = true;
        let now_ms = Utc::now().timestamp_millis();
        let parents: BTreeSet<_> = snapshot
            .sessions
            .iter()
            .map(session_link)
            .filter_map(|(tool, _, parent)| parent.map(|parent| (tool, parent)))
            .collect();
        self.extra_live_today = snapshot
            .sessions
            .iter()
            .skip(usize::from(HOME_MAX_ROWS))
            .filter(|session| {
                matches!(session.tool, Tool::Claude | Tool::Codex | Tool::Antigravity)
                    || session.metadata.parent.is_some()
                    || parents.contains(&(session.tool, session.id.as_str()))
                    || active_within(READING_MS, session.last_active_ms, now_ms)
            })
            .map(HomeSession::new)
            .collect();
    }

    pub(super) fn history(&mut self, days: &[Snapshot], today: NaiveDate) {
        self.previous_tokens.clear();
        let mut recent = BTreeMap::<Key, HomeSession>::new();
        let month = days
            .iter()
            .filter(|day| (month_start(today)..today).contains(&day.day));
        let parents: BTreeSet<_> = month
            .clone()
            .flat_map(|day| &day.sessions)
            .map(session_link)
            .chain(
                self.today
                    .iter()
                    .chain(&self.extra_live_today)
                    .map(home_link),
            )
            .filter_map(|(tool, _, parent)| parent.map(|parent| (tool, parent)))
            .collect();
        let limit = usize::from(HOME_MAX_ROWS);
        for day in month {
            let selected = group_roots(day.sessions.iter().map(session_link))
                .map(|roots| group_members(&roots, limit, |_| false));
            for (index, session) in day.sessions.iter().enumerate() {
                *self
                    .previous_tokens
                    .entry((session.tool, session.id.clone()))
                    .or_default() += u128::from(session.total());
                let visible = selected.as_ref().map_or(index < limit, |rows| rows[index]);
                if !visible
                    && session.metadata.parent.is_none()
                    && !parents.contains(&(session.tool, session.id.as_str()))
                {
                    continue;
                }
                let row = HomeSession::new(session);
                let key = row.key.clone();
                if recent
                    .get(&key)
                    .is_none_or(|old| old.last_active_ms <= row.last_active_ms)
                {
                    recent.insert(key, row);
                }
            }
        }
        self.previous_recent = recent.into_values().collect();
        self.previous_recent
            .sort_unstable_by(|a, b| a.order().cmp(&b.order()));
        let linked_from_today: BTreeSet<_> = self
            .today
            .iter()
            .chain(&self.extra_live_today)
            .map(home_link)
            .filter_map(|(tool, _, parent)| parent.map(|parent| (tool, parent)))
            .collect();
        let selected = group_roots(self.previous_recent.iter().map(home_link)).map(|roots| {
            group_members(&roots, limit, |index| {
                let (tool, id, _) = home_link(&self.previous_recent[index]);
                linked_from_today.contains(&(tool, id))
            })
        });
        let mut index = 0;
        self.previous_recent.retain(|row| {
            let (tool, id, _) = home_link(row);
            let keep = selected.as_ref().map_or_else(
                || index < limit || linked_from_today.contains(&(tool, id)),
                |rows| rows[index],
            );
            index += 1;
            keep
        });
    }

    pub(super) fn update(
        &mut self,
        config: &Config,
        now: DateTime<Utc>,
        limit: usize,
        running: &RunningDistributions,
        projects: impl FnOnce(Sources, Instant) -> BTreeMap<Key, Arc<Project>>,
        cancelled: impl Fn() -> bool,
    ) -> Option<SessionPreviews> {
        let now_ms = now.timestamp_millis();
        let calm = config.calm_sessions.load(Ordering::Relaxed);
        let mut claude = self.read_claude(config, now_ms, &cancelled);
        let t3 = self.read_t3(config, running, now, &mut claude, &cancelled);
        let (mut rows, today_keys) = self.measured_candidates(&claude, &t3, now_ms, limit);
        let started = self.started_codex(config, now);
        if !started.is_empty() {
            self.lease_poll_at
                .get_or_insert_with(|| Instant::now() + claude_activity::POLL_INTERVAL);
        }
        let readable = |row: &HomeSession| today_keys.contains(&row.key) && row.readable(now);
        let selected = group_roots(rows.iter().map(home_link))
            .map(|roots| group_members(&roots, limit, |index| readable(&rows[index])));
        let keys: BTreeSet<_> = rows
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                selected
                    .as_ref()
                    .map_or_else(|| *index < limit || readable(row), |rows| rows[*index])
            })
            .map(|(_, row)| row.key.clone())
            .chain(started.iter().cloned())
            .collect();
        let title_deadline = Instant::now() + LOOKUP_BUDGET;
        let keys_changed = keys != self.lookup_keys;
        if keys_changed {
            self.retries = 0;
            self.retry_at = None;
        }
        let looks = !calm || self.new_usage || self.retry_at.is_some();
        let due =
            keys_changed || (looks && self.next_lookup.is_none_or(|when| when <= Instant::now()));
        if keys.is_empty() {
            self.lookup_keys.clear();
            self.sources.clear();
            self.retry_at = None;
            if due {
                self.next_lookup = Some(Instant::now() + LOOKUP_RETRY);
            }
        } else if !due {
            if calm && self.new_usage {
                // It came too soon after the last lookup.
                self.retry_at = self.next_lookup;
            }
        } else {
            self.lookup_keys = keys;
            self.new_usage = false;
            let catalog =
                self.titles
                    .scan_home(config, self.lookup_keys.iter().cloned(), running, || {
                        cancelled() || Instant::now() >= title_deadline
                    });
            let mut previous = std::mem::replace(&mut self.sources, catalog.sources);
            // Keep metadata only for current keys and revalidate files before opening them.
            if catalog.more_titles || cancelled() {
                for (key, source) in &mut self.sources {
                    if let Some(old) = previous.remove(key) {
                        if source.title.is_none() {
                            source.title = old.title;
                        }
                        if source.transcript.is_none() {
                            source.transcript = old.transcript;
                        }
                        source.setup = std::mem::take(&mut source.setup).or(&old.setup);
                        source.parent = source.parent.take().or(old.parent);
                        source.context = source.context.or(old.context);
                        source.last_ms = source.last_ms.or(old.last_ms);
                    }
                }
            }
            let finished = Instant::now();
            if !catalog.more_titles {
                self.retries = 0;
            }
            let again = catalog.more_titles && self.retries < MAX_LOOKUP_RETRIES;
            self.retry_at = again.then(|| finished + RETRY_DELAY * (1 << self.retries));
            self.retries += u8::from(again);
            self.next_lookup = Some(self.retry_at.unwrap_or(finished + LOOKUP_RETRY));
        }
        let activity_deadline = Instant::now() + ACTIVITY_BUDGET;
        let mut previous = std::mem::take(&mut self.readings);
        for row in &mut rows {
            if let Some(source) = self.sources.get(&row.key) {
                row.title = source.title.clone().or(row.title.take());
                row.setup.clone_from(&source.setup);
                row.parent = row.parent.take().or(source.parent.clone());
                let last = source.last_ms.filter(|last| *last <= now_ms);
                row.last_active_ms = row.last_active_ms.max(last);
                if row.key.0.records_activity()
                    && today_keys.contains(&row.key)
                    && let Some(transcript) = &source.transcript
                    // After a pause the log is written again before a scan has noticed.
                    && (row.readable(now)
                        || running.reaches(&transcript.path) && written_lately(transcript, now))
                {
                    let known = previous.remove(&row.key);
                    let reading = if cancelled() || Instant::now() >= activity_deadline {
                        known
                    } else if !due && running.must_list(&transcript.path) {
                        // The next lookup lists the distributions anyway.
                        if self.new_usage {
                            self.retry_at = self.next_lookup;
                        }
                        known
                    } else if !running.reaches(&transcript.path) {
                        None
                    } else {
                        let mut reading = transcript.live(now, known.as_ref()).ok();
                        if let Some(reading) = &reading {
                            let written = reading.written_ms.filter(|at| *at <= now_ms);
                            row.last_active_ms = row.last_active_ms.max(written);
                        }
                        if let Some(Reading { live, .. }) = &mut reading {
                            live.subagent = live.state == State::Idle
                                && row.recently_active(now)
                                && transcript.subagent_works();
                        }
                        reading
                    };
                    if let Some(reading) = reading {
                        row.setup = reading.live.setup.clone().or(&source.setup);
                        row.live = reading.live.clone();
                        self.readings.insert(row.key.clone(), reading);
                    }
                }
                row.live.context = row.live.context.or(source.context);
                row.live.finished |= source.ended == Some(true);
            }
        }
        let mut codex = BTreeMap::new();
        for key in started {
            let found = self.sources.get(&key);
            let found = found.and_then(|source| Some((source, source.transcript.as_ref()?)));
            let Some((source, transcript)) = found else {
                continue;
            };
            let known = previous.remove(&key);
            let reading = if cancelled() || Instant::now() >= activity_deadline {
                known
            } else {
                transcript.live(now, known.as_ref()).ok()
            };
            let Some(reading) = reading else { continue };
            if reading.live.state != State::Idle {
                let since_ms = self.last_published.claude.get(&key.1);
                let process = ClaudeProcessSession {
                    since_ms: since_ms.map_or(now_ms, |process| process.since_ms),
                    lease: claude_activity::Lease::new(reading.live.state, now_ms),
                    source: source.clone(),
                    source_search_complete: true,
                };
                codex.insert(key.1.clone(), process);
            }
            self.readings.insert(key, reading);
        }
        for (id, process) in &mut codex {
            let seen = t3.get(&t3::native(&(Tool::Codex, id.clone())));
            if let Some(seen) = seen.filter(|seen| seen.state != State::Idle) {
                process.lease = claude_activity::Lease::new(seen.state, seen.at_ms);
            }
        }
        for row in &mut rows {
            // It was resumed today and has no usage of today yet.
            if row.key.0 == Tool::Codex
                && let Some(process) = codex.get(&row.key.1)
            {
                row.lease = Some(process.lease);
            }
            let Some(seen) = t3.get(&t3::native(&row.key)) else {
                continue;
            };
            if seen.state != State::Idle {
                row.lease = Some(claude_activity::Lease::new(seen.state, seen.at_ms));
            } else if row.last_active_ms.is_none_or(|used| used <= seen.at_ms) {
                // It wasn't used elsewhere since T3 Code saw its last turn end.
                row.live.state = State::Idle;
                row.live.finished = true;
            }
        }
        let roots = config
            .default_roots()
            .into_iter()
            .filter_map(|(tool, path)| {
                (tool == Tool::Claude && local_directory(&path) == Some(true)).then_some(path)
            });
        let active_keys = claude
            .iter()
            .filter(|(_, process)| process.active(now_ms))
            .map(|(id, _)| (Tool::Claude, id.clone()))
            .filter(|key| !today_keys.contains(key))
            .collect();
        let (sources, complete) =
            self.claude_titles
                .scan(roots, active_keys, &cancelled, LEASE_BUDGET);
        for (id, process) in &mut claude {
            process.source = sources
                .get(&(Tool::Claude, id.clone()))
                .cloned()
                .unwrap_or_default();
            process.source_search_complete = complete;
        }
        if !t3.is_empty() {
            let started = claude.iter();
            let mut started: Sources = started
                .map(|(id, process)| ((Tool::Claude, id.clone()), process.source.clone()))
                .collect();
            self.titles
                .add_t3(config, &mut started, running, &cancelled);
            for ((_, id), source) in started {
                claude
                    .entry(id)
                    .and_modify(|process| process.source = source);
            }
        }
        claude.append(&mut codex);
        if calm {
            let active = claude.values().any(|process| process.active(now_ms))
                || t3.values().any(|seen| seen.state != State::Idle);
            self.lease_poll_at = active.then(|| Instant::now() + CALM_POLL);
        }
        if cancelled() {
            return None;
        }
        let active = |row: &HomeSession| {
            row.state(now) != State::Idle
                || row.finished(now)
                || row.cache_minutes(now).is_some()
                // The Sessions list takes the model and effort that were just read.
                || self.readings.contains_key(&row.key)
        };
        let selected = group_roots(rows.iter().map(home_link))
            .map(|roots| group_members(&roots, limit, |index| active(&rows[index])));
        let mut index = 0;
        rows.retain(|row| {
            let keep = selected
                .as_ref()
                .map_or_else(|| index < limit || active(row), |rows| rows[index]);
            index += 1;
            keep
        });
        let mut preview = SessionPreviews {
            recorded: rows,
            claude,
        };
        // Without its title, a session goes by its project.
        if config.hides_titles() {
            preview.remove_titles();
        }
        self.name_projects(&mut preview.recorded, due, projects, cancelled);
        (preview != self.last_published).then_some(preview)
    }

    /// Names untitled sessions by their project. A name stays once it's found, and the others are
    /// looked for again only with the titles or when there is a new session.
    fn name_projects(
        &mut self,
        rows: &mut [HomeSession],
        due: bool,
        projects: impl FnOnce(Sources, Instant) -> BTreeMap<Key, Arc<Project>>,
        cancelled: impl Fn() -> bool,
    ) {
        let untitled = rows.iter().filter(|row| row.title.is_none());
        let untitled: BTreeSet<_> = untitled.map(|row| row.key.clone()).collect();
        self.projects.retain(|key, _| untitled.contains(key));
        if due || untitled.len() > self.projects.len() {
            let nameless = |key: &Key| !matches!(self.projects.get(key), Some(Some(_)));
            let nameless: Sources = untitled
                .into_iter()
                .filter(nameless)
                .map(|key| {
                    let source = self.sources.get(&key).cloned().unwrap_or_default();
                    (key, source)
                })
                .collect();
            if !nameless.is_empty() {
                let keys: Vec<_> = nameless.keys().cloned().collect();
                let found = projects(nameless, Instant::now() + LOOKUP_BUDGET);
                for key in keys {
                    let label = found.get(&key).map(|project| project.label.clone());
                    // A search that newer usage stopped starts over after its scan.
                    if label.is_some() || !cancelled() {
                        self.projects.insert(key, label);
                    }
                }
            }
        }
        for row in rows {
            row.project = self.projects.get(&row.key).cloned().flatten();
        }
    }

    fn measured_candidates(
        &self,
        claude: &BTreeMap<String, ClaudeProcessSession>,
        t3: &BTreeMap<Key, t3::Seen>,
        now_ms: i64,
        limit: usize,
    ) -> (Vec<HomeSession>, BTreeSet<Key>) {
        let measured = self.today.iter().chain(&self.extra_live_today);
        let known_parent = |key: &Key| {
            self.sources
                .get(key)
                .and_then(|source| source.parent.as_deref())
        };
        let active = |row: &HomeSession| {
            let process = claude.get(&row.key.1).filter(|_| row.key.0 == Tool::Claude);
            active_within(READING_MS, row.last_active_ms, now_ms)
                || process.is_some_and(|process| process.active(now_ms))
                || t3
                    .get(&t3::native(&row.key))
                    .is_some_and(|seen| seen.state != State::Idle)
        };
        let roots = group_roots(measured.clone().map(|row| {
            let (tool, id, parent) = home_link(row);
            (tool, id, parent.or_else(|| known_parent(&row.key)))
        }));
        let selected = roots.map(|roots| {
            let by_index: Vec<_> = measured.clone().collect();
            group_members(&roots, limit, |index| active(by_index[index]))
        });
        let mut rows: Vec<_> = measured
            .enumerate()
            .filter(|(index, row)| {
                selected
                    .as_ref()
                    .map_or_else(|| *index < limit || active(row), |rows| rows[*index])
            })
            .map(|(_, row)| {
                let mut row = row.clone();
                if row.parent.is_none() {
                    row.parent = known_parent(&row.key).map(str::to_owned);
                }
                row
            })
            .collect();
        let today_keys: BTreeSet<_> = rows.iter().map(|row| row.key.clone()).collect();
        let previous = self
            .previous_recent
            .iter()
            .filter(|row| !today_keys.contains(&row.key));
        let selected =
            group_roots(rows.iter().chain(previous.clone()).map(home_link)).map(|roots| {
                let (today, previous) = roots.split_at(rows.len());
                let recent: BTreeSet<_> = today.iter().copied().collect();
                let mut older = BTreeSet::new();
                for &root in previous.iter().filter(|&&root| !recent.contains(&root)) {
                    if older.len() == limit {
                        break;
                    }
                    older.insert(root);
                }
                previous
                    .iter()
                    .map(|root| recent.contains(root) || older.contains(root))
                    .collect::<Vec<_>>()
            });
        let older: Vec<_> = previous
            .enumerate()
            .filter(|(index, _)| {
                selected
                    .as_ref()
                    .map_or(*index < limit, |rows| rows[*index])
            })
            .map(|(_, row)| row)
            .cloned()
            .collect();
        rows.extend(older);
        rows.sort_unstable_by(|a, b| a.order().cmp(&b.order()));
        for row in &mut rows {
            let previous = self.previous_tokens.get(&row.key).copied().unwrap_or(0);
            row.tokens = if today_keys.contains(&row.key) {
                row.tokens + previous
            } else {
                previous
            };
            if row.key.0 == Tool::Claude {
                row.lease = claude.get(&row.key.1).map(|process| process.lease);
            }
        }
        (rows, today_keys)
    }

    /// The logs Codex just wrote on this PC for sessions without usage today.
    fn started_codex(&self, config: &Config, now: DateTime<Utc>) -> Vec<Key> {
        if !config.tracks(Tool::Codex) {
            return Vec::new();
        }
        let measured: BTreeSet<_> = self
            .today
            .iter()
            .chain(&self.extra_live_today)
            .filter(|row| row.key.0 == Tool::Codex)
            .map(|row| transcript_id(Tool::Codex, &row.key.1))
            .collect();
        config
            .roots()
            .filter(|(tool, root)| *tool == Tool::Codex && local_directory(root) == Some(true))
            .flat_map(|(_, root)| recent_rollouts(&root, now))
            .filter(|id| !measured.contains(transcript_id(Tool::Codex, id)))
            .map(|id| (Tool::Codex, id))
            .collect()
    }

    fn read_claude(
        &mut self,
        config: &Config,
        now_ms: i64,
        cancelled: impl Fn() -> bool,
    ) -> BTreeMap<String, ClaudeProcessSession> {
        if !config.tracks(Tool::Claude) {
            self.lease_poll_at = None;
            return BTreeMap::new();
        }
        let lease_deadline = Instant::now() + LEASE_BUDGET;
        let registry = claude_activity::read(&config.claude_home, &config.home, now_ms, || {
            cancelled() || Instant::now() >= lease_deadline
        });
        self.lease_poll_at = registry
            .as_ref()
            .map(|_| Instant::now() + claude_activity::POLL_INTERVAL);
        let previous = &self.last_published.claude;
        let mut claude = BTreeMap::new();
        if let Some(registry) = registry {
            for (id, lease) in registry.leases {
                let since_ms = previous
                    .get(&id)
                    .filter(|reading| {
                        reading.lease.state != State::Idle && lease.state != State::Idle
                    })
                    .map_or(now_ms, |reading| reading.since_ms);
                claude.insert(
                    id,
                    ClaudeProcessSession {
                        since_ms,
                        lease,
                        source: SessionSource::default(),
                        source_search_complete: false,
                    },
                );
            }
            if !registry.complete {
                for (id, row) in previous.iter().filter(|(id, row)| {
                    process_tool(id) == Tool::Claude && row.expires_after(now_ms).is_some()
                }) {
                    claude.entry(id.clone()).or_insert_with(|| row.clone());
                }
            }
        }
        claude
    }

    /// What T3 Code says about the sessions it runs. Those of Claude join the ones that Claude
    /// Code itself lists.
    fn read_t3(
        &mut self,
        config: &Config,
        running: &RunningDistributions,
        now: DateTime<Utc>,
        claude: &mut BTreeMap<String, ClaudeProcessSession>,
        cancelled: impl Fn() -> bool,
    ) -> BTreeMap<Key, t3::Seen> {
        let deadline = Instant::now() + LEASE_BUDGET;
        let Some(mut seen) = t3::activity(config, running, now, || {
            cancelled() || Instant::now() >= deadline
        }) else {
            return BTreeMap::new();
        };
        self.lease_poll_at
            .get_or_insert_with(|| Instant::now() + claude_activity::POLL_INTERVAL);
        // The reference app leaves questions in Antigravity out as well.
        seen.retain(|(tool, _), seen| *tool != Tool::Antigravity || seen.state != State::Waiting);
        for ((tool, id), seen) in &seen {
            if *tool != Tool::Claude || seen.state == State::Idle {
                continue;
            }
            let since_ms = self.last_published.claude.get(id);
            let since_ms = since_ms.filter(|process| process.lease.state != State::Idle);
            let process = ClaudeProcessSession {
                since_ms: since_ms.map_or(seen.at_ms, |process| process.since_ms),
                lease: claude_activity::Lease::new(seen.state, seen.at_ms),
                source: SessionSource::default(),
                source_search_complete: false,
            };
            claude.insert(id.clone(), process);
        }
        seen
    }

    pub(super) fn retry_at(&self) -> Option<Instant> {
        self.retry_at.into_iter().chain(self.lease_poll_at).min()
    }

    pub(super) fn published(&mut self, preview: &SessionPreviews) {
        self.last_published.clone_from(preview);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Tokens;
    use crate::usage::project_roots::{ProjectRoots, Projects};

    #[test]
    fn activity_expires_and_rejects_future_session_dates() {
        let now = Utc::now();
        let mut row = HomeSession {
            key: (Tool::Codex, "generated".into()),
            tokens: 140,
            last_active_ms: Some(now.timestamp_millis() - ACTIVITY_MS),
            models: Models::None,
            title: None,
            project: None,
            parent: None,
            setup: Setup::default(),
            live: Live {
                state: State::Waiting,
                ..Live::default()
            },
            lease: None,
            by_use: false,
            device: None,
            device_name: None,
        };
        assert_eq!(row.state(now), State::Waiting);
        assert_eq!(row.expires_after(now), Some(Duration::from_millis(1)));
        let elapsed = now + chrono::TimeDelta::milliseconds(1);
        assert_eq!(row.state(elapsed), State::Idle);
        assert_eq!(row.expires_after(elapsed), None);

        row.last_active_ms = Some(now.timestamp_millis() + 1);
        assert_eq!(row.state(now), State::Idle);
        assert_eq!(row.expires_after(now), None);
    }

    #[test]
    fn subagents_count_with_the_session_that_started_them() {
        let now = Utc::now();
        let row = |id: &str, parent: Option<&str>, minutes: i64, state| HomeSession {
            key: (Tool::Codex, id.into()),
            tokens: 100,
            last_active_ms: Some(now.timestamp_millis() - minutes * MINUTE_MS),
            models: Models::One(id.into()),
            title: Some(id.into()),
            project: None,
            parent: parent.map(str::to_owned),
            setup: Setup::default(),
            live: Live {
                state,
                ..Live::default()
            },
            lease: None,
            by_use: false,
            device: None,
            device_name: None,
        };
        let rows = [
            row("grandchild", Some("child"), 1, State::Running),
            row("other", None, 2, State::Idle),
            row("child", Some("main"), 3, State::Idle),
            // Its parent isn't in the list.
            row("lost", Some("gone"), 4, State::Idle),
            row("main", None, 5, State::Idle),
        ];
        let shown = with_subagents(&rows, now);
        let ids: Vec<_> = shown.iter().map(|row| row.key.1.as_str()).collect();
        assert_eq!(ids, ["main", "other", "lost"]);
        assert_eq!(shown[0].tokens, 300);
        assert_eq!(shown[0].models(), ["child", "grandchild", "main"]);
        assert_eq!(shown[0].state(now), State::Running);
        let sessions = HomeSessions {
            today: rows.to_vec(),
            ..HomeSessions::default()
        };
        let (visible, _) = sessions.measured_candidates(
            &BTreeMap::new(),
            &BTreeMap::new(),
            now.timestamp_millis(),
            1,
        );
        let grouped = with_subagents(&visible, now);
        assert_eq!(
            (grouped[0].key.1.as_str(), grouped[0].tokens),
            ("main", 300)
        );

        let sessions = HomeSessions {
            today: vec![
                row("main", None, 0, State::Idle),
                row("other", None, 75, State::Idle),
            ],
            extra_live_today: vec![row("child", Some("main"), 90, State::Idle)],
            ..HomeSessions::default()
        };
        let (visible, _) = sessions.measured_candidates(
            &BTreeMap::new(),
            &BTreeMap::new(),
            now.timestamp_millis(),
            1,
        );
        let grouped = with_subagents(&visible, now);
        assert_eq!(grouped.len(), 1);
        assert_eq!(
            (grouped[0].key.1.as_str(), grouped[0].tokens),
            ("main", 200)
        );

        let around = [
            row("a", Some("b"), 1, State::Idle),
            row("b", Some("a"), 2, State::Idle),
        ];
        assert!(matches!(with_subagents(&around, now), Cow::Borrowed(_)));
    }

    #[test]
    fn a_group_stays_complete_across_midnight_and_the_history_caps() {
        let now = DateTime::parse_from_rfc3339("2026-12-14T01:00:00Z")
            .unwrap()
            .to_utc();
        let yesterday = now.date_naive().pred_opt().unwrap();
        let session = |id: String, minutes: i64, parent: Option<&str>| Session {
            id,
            tool: Tool::Codex,
            last_active_ms: Some(now.timestamp_millis() - minutes * MINUTE_MS),
            tokens: super::super::Tokens {
                input: 100,
                ..Default::default()
            },
            metadata: super::super::SessionMetadata {
                parent: parent.map(str::to_owned),
                ..Default::default()
            },
            models: BTreeMap::new(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
        };
        let mut sessions = vec![session("child".into(), 75, Some("parent"))];
        for index in 0..HOME_MAX_ROWS {
            sessions.push(session(
                format!("other-{index}"),
                76 + i64::from(index),
                None,
            ));
        }
        sessions.push(session("parent".into(), 150, None));
        let mut home = HomeSessions::default();
        home.history(
            &[Snapshot {
                day: yesterday,
                total: 0,
                tools: BTreeMap::new(),
                sessions,
            }],
            now.date_naive(),
        );
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let previews = home
            .update(
                &config,
                now,
                1,
                &Default::default(),
                |_, _| BTreeMap::new(),
                || false,
            )
            .unwrap();
        let shown = with_subagents(&previews.recorded, now);
        assert_eq!(shown.len(), 1);
        assert_eq!((shown[0].key.1.as_str(), shown[0].tokens), ("parent", 200));
    }

    #[test]
    fn a_session_runs_while_its_subagent_works_in_the_background() {
        use std::fs::{self, File};
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let project = config.claude_home.join("projects/fixture");
        let agents = project.join("main/subagents");
        fs::create_dir_all(&agents).unwrap();
        let reply = r#"{"type":"assistant","message":{"role":"assistant","stop_reason":"end_turn","usage":{}}}"#;
        fs::write(project.join("main.jsonl"), format!("{reply}\n")).unwrap();
        fs::write(agents.join("agent-1.jsonl"), "{}\n").unwrap();
        let ended = std::time::SystemTime::now();
        let set = |path: std::path::PathBuf, seconds: u64| {
            let file = File::options().write(true).open(path).unwrap();
            file.set_modified(ended + Duration::from_secs(seconds))
                .unwrap();
        };
        set(project.join("main.jsonl"), 0);
        let key = (Tool::Claude, "main".to_owned());
        let mut titles = TitleCache::default();
        let found = titles.scan_home(
            &config,
            [key.clone()].into_iter(),
            &Default::default(),
            || false,
        );
        let transcript = found.sources[&key].transcript.clone().unwrap();
        set(agents.join("agent-1.jsonl"), 0);
        assert!(!transcript.subagent_works());
        set(agents.join("agent-1.jsonl"), 5);
        assert!(transcript.subagent_works());
        let note = agents.join("agent-1.meta.json");
        for (text, works) in [
            (r#"{"finished":false}"#, true),
            (r#"{"finished":true}"#, false),
            ("{", true),
        ] {
            fs::write(&note, text).unwrap();
            assert_eq!(transcript.subagent_works(), works, "{text}");
        }

        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let mut row = HomeSession {
            key,
            tokens: 1,
            last_active_ms: Some(now_ms),
            models: Models::None,
            title: None,
            project: None,
            parent: None,
            setup: Setup::default(),
            live: Live {
                finished: true,
                subagent: true,
                ..Live::default()
            },
            lease: None,
            by_use: false,
            device: None,
            device_name: None,
        };
        assert_eq!((row.state(now), row.finished(now)), (State::Running, false));
        // Claude itself is idle then, or waits for an answer.
        row.lease = Some(claude_activity::Lease::new(State::Idle, now_ms));
        assert_eq!(row.state(now), State::Running);
        row.lease = Some(claude_activity::Lease::new(State::Waiting, now_ms));
        assert_eq!(row.state(now), State::Waiting);
        // After ten quiet minutes nothing says that it still works.
        let later = now + chrono::TimeDelta::milliseconds(ACTIVITY_MS + 1);
        assert_eq!(row.state(later), State::Idle);
    }

    #[test]
    fn active_process_registry_state_expires_to_transcript_state() {
        let now = Utc::now();
        let mut row = HomeSession {
            key: (Tool::Claude, "generated".into()),
            tokens: 260,
            last_active_ms: Some(now.timestamp_millis() - 1_000),
            models: Models::None,
            title: None,
            project: None,
            parent: None,
            setup: Setup::default(),
            live: Live {
                state: State::Running,
                ..Live::default()
            },
            lease: Some(claude_activity::Lease::new(
                State::Idle,
                now.timestamp_millis(),
            )),
            by_use: false,
            device: None,
            device_name: None,
        };
        assert_eq!(row.state(now), State::Idle);
        let (key, turn) = row.turn(now).unwrap();
        assert_eq!(
            key,
            (Tool::Claude, crate::history::session_identity("generated"))
        );
        assert_eq!(
            (turn.state, turn.seen_ms),
            (State::Idle, Some(now.timestamp_millis()))
        );
        assert_eq!(row.expires_after(now), Some(Duration::from_secs(30)));
        let elapsed = now + chrono::TimeDelta::seconds(30);
        assert_eq!(row.state(elapsed), State::Running);
        let (_, turn) = row.turn(elapsed).unwrap();
        assert_eq!((turn.state, turn.seen_ms), (State::Running, None));
        row.lease = Some(claude_activity::Lease::new(
            State::Waiting,
            now.timestamp_millis(),
        ));
        assert_eq!(row.state(now), State::Waiting);
        assert_eq!(row.state(elapsed), State::Running);
    }

    #[test]
    fn a_finished_session_keeps_its_context_and_counts_its_cache_down() {
        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let now_ms = now.timestamp_millis();
        let context = Context {
            tokens: 150_000,
            window: 200_000,
        };
        let mut row = HomeSession {
            key: (Tool::Claude, "generated".into()),
            last_active_ms: Some(now_ms - ACTIVITY_MS + 90_000),
            tokens: 10,
            models: Models::None,
            title: None,
            project: None,
            parent: None,
            setup: Setup::default(),
            live: Live {
                finished: true,
                context: Some(context),
                cache: Some(PromptCache {
                    used_ms: now_ms - 30 * MINUTE_MS + 20_000,
                    seconds: 3600,
                }),
                ..Live::default()
            },
            lease: None,
            by_use: false,
            device: None,
            device_name: None,
        };
        assert!(row.finished(now));
        assert_eq!(row.context(now), Some(context));
        assert_eq!(row.cache_minutes(now), Some(31));
        assert_eq!(row.changes_after(now), Some(Duration::from_secs(20)));

        // The next change is when the session goes quiet, a moment past its last activity.
        let later = now + chrono::TimeDelta::seconds(50);
        assert_eq!(row.cache_minutes(later), Some(30));
        assert_eq!(
            row.changes_after(later),
            Some(Duration::from_millis(30_000))
        );
        let quiet = now + chrono::TimeDelta::seconds(91);
        assert!(!row.finished(quiet));
        assert_eq!(row.context(quiet), None);
        assert_eq!(row.last_context(), Some(context));
        assert_eq!(row.cache_minutes(quiet), Some(29));

        let done = now + chrono::TimeDelta::minutes(31);
        assert_eq!(row.cache_minutes(done), None);
        assert_eq!(
            row.changes_after(done),
            None,
            "a quiet row must not wake the app"
        );

        row.lease = Some(claude_activity::Lease::new(State::Running, now_ms));
        assert!(!row.finished(now), "a running process is not finished");
        row.lease = Some(claude_activity::Lease::new(State::Idle, now_ms));
        assert!(row.finished(now), "an idle one leaves the turn finished");
    }

    #[test]
    fn an_untracked_claude_code_is_neither_shown_nor_polled() {
        let root = tempfile::tempdir().unwrap();
        let mut config = Config::fixture(root.path());
        let registry = config.claude_home.join("sessions");
        std::fs::create_dir_all(&registry).unwrap();
        let pid = std::process::id();
        let started = crate::platform::process_start(pid).unwrap();
        let record = serde_json::json!({
            "pid": pid, "pidDomain": crate::platform::process_domain(), "sessionId": "fixture", "status": "busy",
            "entrypoint": "cli", "procStart": crate::platform::testing::written_start(started),
        });
        std::fs::write(registry.join(format!("{pid}.json")), record.to_string()).unwrap();
        let mut home = HomeSessions::default();
        let mut running = |config: &Config| {
            let shown = home
                .update(
                    config,
                    Utc::now(),
                    5,
                    &Default::default(),
                    |_, _| BTreeMap::new(),
                    || false,
                )
                .unwrap_or_default();
            (shown.claude.len(), home.retry_at().is_some())
        };
        assert_eq!(running(&config), (1, true));
        config.untracked.insert(Tool::Claude);
        assert_eq!(running(&config), (0, false));
    }

    #[test]
    fn a_calm_look_comes_back_only_while_a_session_works() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let registry = config.claude_home.join("sessions");
        std::fs::create_dir_all(&registry).unwrap();
        let pid = std::process::id();
        let started = crate::platform::process_start(pid).unwrap();
        let write = |status: &str| {
            let record = serde_json::json!({
                "pid": pid, "pidDomain": crate::platform::process_domain(), "sessionId": "fixture", "status": status,
                "entrypoint": "cli", "procStart": crate::platform::testing::written_start(started),
            });
            std::fs::write(registry.join(format!("{pid}.json")), record.to_string()).unwrap();
        };
        let mut home = HomeSessions::default();
        let mut next = |calm| {
            config.calm_sessions.store(calm, Ordering::Relaxed);
            let projects = |_, _| BTreeMap::new();
            let now = Instant::now();
            home.update(
                &config,
                Utc::now(),
                50,
                &Default::default(),
                projects,
                || false,
            );
            home.retry_at().map(|at| at - now)
        };
        write("busy");
        // Before its state runs out, and not as often as for an open window.
        let wait = next(true).unwrap();
        assert!(wait > claude_activity::POLL_INTERVAL && wait < Duration::from_secs(30));
        write("idle");
        assert_eq!(next(true), None);
        assert!(next(false).is_some());
        std::fs::remove_file(registry.join(format!("{pid}.json"))).unwrap();
        assert_eq!(next(true), None);
    }

    #[test]
    fn a_session_works_again_after_a_pause_before_any_scan() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        for (number, event, minutes, expected) in [
            (1, "task_started", 17, State::Running),
            (2, "task_started", 200, State::Running),
            (3, "task_complete", 17, State::Idle),
        ] {
            let mut session = codex_session(&config, now, number, 1, event);
            let paused = now - chrono::TimeDelta::minutes(minutes);
            session.last_active_ms = Some(paused.timestamp_millis());
            let mut home = HomeSessions::default();
            home.today(&Snapshot {
                day: now.date_naive(),
                total: 0,
                tools: BTreeMap::new(),
                sessions: vec![session],
            });
            let (running, projects) = (Default::default(), |_, _| BTreeMap::new());
            // The log was written a moment after the test took the time.
            let now = Utc::now() + chrono::TimeDelta::seconds(1);
            let rows = home.update(&config, now, 5, &running, projects, || false);
            let row = &rows.unwrap().recorded[0];
            assert_eq!(row.state(now), expected, "{event} after {minutes} minutes");
            // Its log says when it was active last, whatever it does now.
            assert!(row.last_active_ms > Some(paused.timestamp_millis()));
        }
    }

    #[test]
    fn a_title_that_could_not_be_read_is_looked_for_again_a_few_times() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        config.calm_sessions.store(true, Ordering::Relaxed);
        let mut session = codex_session(&config, now, 1, 1, "task_complete");
        (session.tool, session.id) = (Tool::Grok, "g1".into());
        let summary = config.home.join(".grok/sessions/shop/g1/summary.json");
        std::fs::create_dir_all(summary.parent().unwrap()).unwrap();
        std::fs::write(&summary, "{").unwrap();
        let mut home = HomeSessions::default();
        home.today(&Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![session],
        });
        let update = |home: &mut HomeSessions| {
            home.next_lookup = None;
            let (running, projects) = (Default::default(), |_, _| BTreeMap::new());
            let started = Instant::now();
            let preview = home.update(&config, now, 5, &running, projects, || false);
            let title = preview.and_then(|preview| preview.recorded[0].title.clone());
            (title, home.retry_at.map(|at| at - started))
        };
        for doubled in [1, 2, 4] {
            let wait = update(&mut home).1.unwrap();
            assert!((RETRY_DELAY * doubled..RETRY_DELAY * (doubled + 2)).contains(&wait));
        }
        assert_eq!(update(&mut home), (None, None));

        std::fs::write(&summary, r#"{"generated_title":"Sort labels"}"#).unwrap();
        home.new_usage = true;
        assert_eq!(update(&mut home), (Some("Sort labels".into()), None));
    }

    #[test]
    fn a_stopped_project_search_leaves_the_rest_and_a_found_name_stays() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let mut titled = codex_session(&config, now, 1, 1, "task_started");
        titled.metadata.title = Some("Fix the map".into());
        let untitled = codex_session(&config, now, 2, 1, "task_started");
        let key = (untitled.tool, untitled.id.clone());
        let first = (titled.tool, titled.id.clone());
        let mut home = HomeSessions::default();
        home.today(&Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![titled, untitled],
        });
        let shown = |preview: Option<SessionPreviews>| {
            let row = |row: HomeSession| (row.state(now), row.title.or(row.project));
            let rows = preview.unwrap().recorded.into_iter().map(row);
            rows.collect::<Vec<_>>()
        };
        let title = (State::Running, Some("Fix the map".to_owned()));
        let stopped = std::cell::Cell::new(false);
        let search = |sources: Sources, deadline: Instant| {
            // The search gets the transcript that was already found, and little time.
            assert!(sources.keys().eq([&key]) && sources[&key].transcript.is_some());
            assert!(deadline <= Instant::now() + LOOKUP_BUDGET);
            stopped.set(true);
            BTreeMap::new()
        };
        let preview = home.update(&config, now, 5, &Default::default(), search, || {
            stopped.get()
        });
        assert_eq!(shown(preview), [title.clone(), (State::Running, None)]);

        let project = Project {
            path: "Q:/harbor-web".into(),
            label: "harbor-web".into(),
        };
        let found = |_, _| BTreeMap::from([(key.clone(), Arc::new(project))]);
        let named = [title, (State::Running, Some("harbor-web".to_owned()))];
        let preview = home.update(&config, now, 5, &Default::default(), found, || false);
        assert_eq!(shown(preview), named);
        // With titles off, the other session goes by its project too.
        config
            .hide_titles
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let project = |_: Sources, _| {
            let project = |name: &str| {
                Arc::new(Project {
                    path: name.into(),
                    label: name.into(),
                })
            };
            [
                (first.clone(), project("map-tools")),
                (key.clone(), project("harbor-web")),
            ]
            .into()
        };
        let untitled = [
            (State::Running, Some("map-tools".to_owned())),
            named[1].clone(),
        ];
        assert_eq!(
            shown(home.update(&config, now, 5, &Default::default(), project, || false)),
            untitled
        );
        config
            .hide_titles
            .store(false, std::sync::atomic::Ordering::Relaxed);
        // Neither the next update nor a later look at the titles asks for it again.
        let again = |_, _| panic!("asked again");
        assert_eq!(
            shown(home.update(&config, now, 5, &Default::default(), again, || false)),
            named
        );
        home.next_lookup = None;
        assert_eq!(
            shown(home.update(&config, now, 5, &Default::default(), again, || false)),
            named
        );
    }

    #[test]
    fn the_end_of_a_log_puts_a_session_before_one_whose_reply_began_later() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let project = config.claude_home.join("projects/fixture");
        std::fs::create_dir_all(&project).unwrap();
        let session = |id: &str, began: i64, ended: i64| {
            let line = |kind, seconds| {
                let at = now - chrono::TimeDelta::seconds(seconds);
                serde_json::json!({"type": kind, "timestamp": at, "sessionId": id}).to_string()
            };
            // The last line has no time of its own.
            let lines = [line("user", began), line("system", ended), "{}".into()];
            let path = project.join(format!("{id}.jsonl"));
            std::fs::write(path, lines.join("\n") + "\n").unwrap();
            let mut session = codex_session(&config, now, 1, 1, "task_started");
            (session.tool, session.id) = (Tool::Claude, id.to_owned());
            session.last_active_ms = Some(now.timestamp_millis() - began * 1000);
            session
        };
        let mut home = HomeSessions::default();
        home.today(&Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![session("early", 7201, 7201), session("late", 7205, 7195)],
        });
        let shown = home.update(
            &config,
            now,
            5,
            &Default::default(),
            |_, _| BTreeMap::new(),
            || false,
        );
        let rows = shown.unwrap().recorded.into_iter();
        let ago = |row: HomeSession| {
            let at = row.last_active_ms.unwrap();
            (row.key.1, (now.timestamp_millis() - at) / 1000)
        };
        let expected = [("early".to_owned(), 7201), ("late".to_owned(), 7195)];
        assert_eq!(rows.map(ago).collect::<BTreeMap<_, _>>(), expected.into());
    }

    #[test]
    fn buddy_sessions_run_between_steps_and_a_finished_subagent_stops() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        for (tool, folder) in [
            (Tool::CodeBuddy, ".codebuddy/projects"),
            (Tool::WorkBuddy, ".workbuddy/projects"),
        ] {
            let project = config.scanner_home.join(folder).join("generated");
            std::fs::create_dir_all(project.join("parent/subagents")).unwrap();
            let session = |id: &str, path: &str, kinds: [&str; 2]| {
                let meta = r#"{"type":"session-meta","sessionId":"agent-1"}"#;
                let rows = kinds.map(|kind| {
                    let row = serde_json::json!({
                        "sessionId": id, "type": kind, "role": "assistant", "status": "completed",
                    });
                    format!("{row}\n")
                });
                std::fs::write(project.join(path), format!("{meta}\n{}", rows.concat())).unwrap();
                let mut session = codex_session(&config, now, 1, 1, "task_started");
                (session.tool, session.id) = (tool, id.to_owned());
                session
            };
            let mut home = HomeSessions::default();
            home.today(&Snapshot {
                day: now.date_naive(),
                total: 0,
                tools: BTreeMap::new(),
                sessions: vec![
                    session("parent", "parent.jsonl", ["message", "function_call"]),
                    session("quiet", "quiet.jsonl", ["ai-title", "ai-title"]),
                    session(
                        "child",
                        "parent/subagents/agent-1.jsonl",
                        ["function_call", "message"],
                    ),
                ],
            });
            // The second session is outside the rows of Home and is still read.
            let preview = home.update(
                &config,
                now,
                1,
                &Default::default(),
                |_, _| BTreeMap::new(),
                || false,
            );
            let rows = preview.unwrap().recorded.into_iter();
            let rows: BTreeMap<_, _> = rows
                .map(|row| (row.key.1.clone(), (row.state(now), row.finished(now))))
                .collect();
            let expected = [
                ("parent", (State::Running, false)),
                ("quiet", (State::Running, false)),
                ("child", (State::Idle, true)),
            ];
            let expected = expected.map(|(id, shown)| (id.to_owned(), shown));
            assert_eq!(rows, expected.into(), "{tool:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_transcript_in_a_stopped_distribution_is_not_opened() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let today = Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![codex_session(&config, now, 1, 1, "task_started")],
        };
        let mut home = HomeSessions::default();
        let update = |home: &mut HomeSessions, running: &RunningDistributions| {
            home.today(&today);
            home.update(&config, now, 5, running, |_, _| BTreeMap::new(), || false);
            home.readings.len()
        };
        assert_eq!(update(&mut home, &Default::default()), 1);
        assert!(home.retry_at.is_none());

        // Between two lookups, the distributions aren't listed for this alone.
        let running = RunningDistributions::without(&config.codex_home);
        assert_eq!(update(&mut home, &running), 1);
        assert!(running.must_list(&config.codex_home));
        assert!(home.retry_at.is_some() && home.retry_at == home.next_lookup);

        home.next_lookup = None;
        assert_eq!(update(&mut home, &running), 0);
        assert!(!running.must_list(&config.codex_home));
        // The files found by the lookup before are not opened either.
        home.next_lookup = Some(Instant::now() + LOOKUP_RETRY);
        assert_eq!(update(&mut home, &running), 0);
    }

    #[test]
    fn a_codex_log_is_shown_before_its_first_usage() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let folder = recent_folder(&config, now);
        let write = |number: u32, event: &str| {
            let session = codex_session(&config, now, number, 1, event);
            let old = config.codex_home.join("sessions/2026/12/14");
            let name = format!("{}.jsonl", session.id);
            std::fs::rename(old.join(&name), folder.join(&name)).unwrap();
            session
        };
        let started = write(1, "task_started");
        let ended = write(2, "task_complete");
        let measured = write(3, "task_started");
        let mut home = HomeSessions::default();
        let mut today = Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![measured],
        };
        home.today(&today);
        let update = |home: &mut HomeSessions| {
            let projects = |_, _| BTreeMap::new();
            let shown = home.update(&config, now, 5, &Default::default(), projects, || false);
            let shown = shown.unwrap();
            home.published(&shown);
            shown
        };
        let shown = update(&mut home);
        assert_eq!(shown.claude.keys().collect::<Vec<_>>(), [&started.id]);
        let row = &shown.claude[&started.id];
        assert_eq!(row.state(now.timestamp_millis()), Some(State::Running));
        assert!(row.source.transcript.is_some());
        assert!(home.retry_at().is_some());

        // A resumed session keeps its own row, which shows that it runs.
        let mut before = ended.clone();
        before.id.clone_from(&started.id);
        before.last_active_ms = Some(now.timestamp_millis() - 20 * 60 * MINUTE_MS);
        let yesterday = Snapshot {
            day: now.date_naive().pred_opt().unwrap(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![before],
        };
        home.previous_recent = yesterday.sessions.iter().map(HomeSession::new).collect();
        let shown = update(&mut home);
        let resumed = shown.recorded.iter().find(|row| row.key.1 == started.id);
        assert_eq!(resumed.unwrap().state(now), State::Running);

        // Its first usage today replaces the row.
        today.sessions.push(started);
        home.today(&today);
        assert!(update(&mut home).claude.is_empty());
    }

    /// The folder where Codex starts its sessions today.
    fn recent_folder(config: &Config, now: DateTime<Utc>) -> std::path::PathBuf {
        let day = now.with_timezone(&chrono::Local).format("%Y/%m/%d");
        let folder = config.codex_home.join("sessions").join(day.to_string());
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn a_session_without_a_project_is_looked_at_again_only_after_a_while() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let mut today = Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![codex_session(&config, now, 1, 1, "task_started")],
        };
        let mut home = HomeSessions::default();
        let asked = |home: &mut HomeSessions| {
            let mut count = 0;
            let search = |sources: Sources, _| {
                count = sources.len();
                BTreeMap::new()
            };
            home.update(&config, now, 5, &Default::default(), search, || false);
            count
        };
        home.today(&today);
        assert_eq!([asked(&mut home), asked(&mut home)], [1, 0]);
        // Pi has no titles to look for.
        today.sessions[0].tool = Tool::Pi;
        home.today(&today);
        assert_eq!([asked(&mut home), asked(&mut home)], [1, 0]);
        home.next_lookup = Some(Instant::now());
        assert_eq!([asked(&mut home), asked(&mut home)], [1, 0]);
    }

    /// A session with a transcript of its own, last used some minutes ago in a project folder.
    fn codex_session(
        config: &Config,
        now: DateTime<Utc>,
        number: u32,
        minutes: i64,
        event: &str,
    ) -> Session {
        let folder = config.codex_home.join("sessions/2026/12/14");
        std::fs::create_dir_all(&folder).unwrap();
        let project = config.home.join("harbor-web");
        std::fs::create_dir_all(&project).unwrap();
        let id = format!("rollout-2026-12-14T00-00-00-00000000-0000-4000-8000-00000000000{number}");
        let at = now - chrono::TimeDelta::minutes(minutes);
        let line = |kind, payload| {
            serde_json::json!({"timestamp": at, "type": kind, "payload": payload}).to_string()
        };
        let lines = [
            line(
                "turn_context",
                serde_json::json!({"model": "gpt-5.4", "effort": "high", "cwd": project}),
            ),
            line("event_msg", serde_json::json!({"type": event})),
        ];
        std::fs::write(folder.join(format!("{id}.jsonl")), lines.join("\n") + "\n").unwrap();
        Session {
            tool: Tool::Codex,
            id,
            last_active_ms: Some(at.timestamp_millis()),
            tokens: Tokens {
                input: 10,
                ..Tokens::default()
            },
            models: BTreeMap::new(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        }
    }

    #[test]
    fn a_session_of_any_tool_runs_for_ten_minutes_after_its_last_use() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let used = |tool, minutes| Session {
            tool,
            ..codex_session(&config, now, 1, minutes, "task_started")
        };
        for tool in [Tool::OpenCode, Tool::Cursor, Tool::Dsh, Tool::Devin] {
            let row = HomeSession::new(&used(tool, 4));
            assert_eq!(row.state(now), State::Running);
            let left = Duration::from_millis(6 * 60_000 + 1);
            assert_eq!(row.settles_after(now), Some(left));
            let row = HomeSession::new(&used(tool, 11));
            assert_eq!(row.state(now), State::Idle);
            assert_eq!(row.settles_after(now), None);
        }
        // The log of Codex would say it, so only the usage alone counts like this.
        let codex = used(Tool::Codex, 4);
        assert_eq!(HomeSession::new(&codex).state(now), State::Idle);
        assert_eq!(HomeSession::from_usage(&codex).state(now), State::Running);
        // A bot can be done long before its usage arrives.
        let bot = Session {
            id: "sand-subagent-1".into(),
            ..used(Tool::Cursor, 4)
        };
        assert_eq!(HomeSession::new(&bot).state(now), State::Idle);
        assert_eq!(HomeSession::from_usage(&bot).state(now), State::Idle);
    }

    fn snapshot(now: DateTime<Utc>, sessions: Vec<Session>) -> Snapshot {
        Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions,
        }
    }

    #[test]
    fn the_log_of_dsh_ends_a_turn_and_has_its_context() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let session = Session {
            tool: Tool::Dsh,
            id: "count".into(),
            ..codex_session(&config, now, 1, 1, "task_started")
        };
        let folder = config.home.join(".dsh/sessions/shop/a");
        std::fs::create_dir_all(&folder).unwrap();
        let log = folder.join("session.jsonl");
        let mut lines = vec![
            serde_json::json!({"type": "session", "id": "count"}),
            serde_json::json!({"type": "turn/start"}),
            serde_json::json!({"type": "request/context", "data": {"contextWindow": 1000}}),
        ];
        let usage = |input: u64| {
            let usage = serde_json::json!({"inputTokens": input, "outputTokens": 50});
            serde_json::json!({"data": {"chunk": {"type": "usage", "usage": usage}}})
        };
        let look = |lines: &[serde_json::Value]| {
            let lines: String = lines.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(&log, lines).unwrap();
            let mut home = HomeSessions::default();
            home.today(&snapshot(now, vec![session.clone()]));
            let none = |_, _| BTreeMap::new();
            let shown = home.update(&config, now, 5, &Default::default(), none, || false);
            let row = shown.unwrap().recorded.remove(0);
            let context = row
                .context(now)
                .map(|context| (context.tokens, context.window));
            (row.state(now), row.finished(now), context)
        };
        assert_eq!(look(&lines), (State::Running, false, None));
        lines.extend([usage(200), usage(350)]);
        assert_eq!(look(&lines), (State::Running, false, Some((400, 1000))));
        lines.push(serde_json::json!({"type": "turn/end", "data": {"reason": "aborted"}}));
        assert_eq!(look(&lines), (State::Idle, true, Some((400, 1000))));
        // The size belongs to the model before.
        let model = serde_json::json!({"type": "request/context", "data": {"contextWindow": 9000}});
        lines.extend([serde_json::json!({"type": "turn/start"}), model]);
        assert_eq!(look(&lines), (State::Running, false, None));
    }

    #[test]
    fn t3_code_says_which_of_its_sessions_wait() {
        let root = tempfile::tempdir().unwrap();
        let config = Config::fixture(root.path());
        let mut server = t3::tests::Server::new();
        let now = server.started + chrono::TimeDelta::seconds(10);
        // It asked more than an hour ago, and is below the rows that are shown.
        let mut sessions: Vec<_> = (1..=3)
            .map(|number| codex_session(&config, now, number, 0, "task_started"))
            .collect();
        sessions.push(codex_session(&config, now, 4, 90, "task_started"));
        let sky = |id: &str, minutes| Session {
            tool: Tool::Antigravity,
            id: id.into(),
            ..codex_session(&config, now, 5, minutes, "task_started")
        };
        sessions.extend([sky("sky-done", 1), sky("sky-asks", 1)]);
        let native = |session: &Session| transcript_id(Tool::Codex, &session.id).to_owned();
        for (session, kind) in [(&sessions[0], "command"), (&sessions[3], "permission")] {
            server.session("codex", &native(session), "running", None);
            server.asks(&native(session), kind, "live", None);
        }
        server.session("claudeAgent", "asks", "running", None);
        server.names("asks", "Which shelf");
        server.asks("asks", "user_input", "live", None);
        server.session("antigravity", "sky-done", "completed", Some(3));
        server.session("antigravity", "sky-asks", "running", None);
        server.asks("sky-asks", "command", "live", None);
        let note = server.write(&config);
        let mut home = HomeSessions::default();
        home.today(&snapshot(now, sessions.clone()));
        let mut look = |calm| {
            config.calm_sessions.store(calm, Ordering::Relaxed);
            let none = |_, _| BTreeMap::new();
            let begun = Instant::now();
            let shown = home.update(&config, now, 2, &Default::default(), none, || false);
            (shown.unwrap(), home.retry_at().map(|at| at - begun))
        };
        let (shown, _) = look(false);
        let state = |id: &str| {
            let row = shown.recorded.iter().find(|row| row.key.1 == id);
            row.map(|row| (row.state(now), row.finished(now)))
        };
        assert_eq!(state(&sessions[0].id), Some((State::Waiting, false)));
        assert_eq!(state(&sessions[1].id), Some((State::Running, false)));
        assert_eq!(state(&sessions[3].id), Some((State::Waiting, false)));
        assert_eq!(state("sky-done"), Some((State::Idle, true)));
        assert_eq!(state("sky-asks"), Some((State::Running, false)));
        let asks = &shown.claude["asks"];
        assert_eq!(asks.state(now.timestamp_millis()), Some(State::Waiting));
        assert_eq!(asks.source.title.as_deref(), Some("Which shelf"));
        // The mark would go out after half a minute, so a closed window looks again before.
        let (_, wait) = look(true);
        assert!(wait.is_some_and(
            |wait| wait > claude_activity::POLL_INTERVAL && wait < Duration::from_secs(30)
        ));
        config.hide_titles.store(true, Ordering::Relaxed);
        let (shown, _) = look(true);
        assert_eq!(shown.claude["asks"].source.title, None);
        std::fs::remove_file(note).unwrap();
        let (shown, wait) = look(true);
        assert_eq!((shown.claude.len(), wait), (0, None));
    }

    #[test]
    fn a_quiet_session_past_the_row_limit_keeps_what_was_read_from_its_transcript() {
        let root = tempfile::tempdir().unwrap();
        let (config, now) = (Config::fixture(root.path()), Utc::now());
        let session =
            |number, minutes| codex_session(&config, now, number, minutes, "task_complete");
        let mut home = HomeSessions::default();
        home.today(&Snapshot {
            day: now.date_naive(),
            total: 0,
            tools: BTreeMap::new(),
            sessions: vec![session(1, 1), session(2, 28), session(3, 61)],
        });
        let mut titles = TitleCache::default();
        let mut roots = ProjectRoots::new(&config);
        let projects = |sessions, _| {
            let (agents, running) = Default::default();
            Projects::of_sessions(
                sessions,
                &config,
                &agents,
                &mut titles,
                &mut roots,
                &running,
                &|| false,
            )
        };
        let shown = home.update(&config, now, 1, &Default::default(), projects, || false);
        let shown = shown.unwrap().recorded;
        let read: Vec<_> = shown
            .iter()
            .map(|row| {
                let effort = row.setup.effort.as_deref();
                (row.state(now), effort, row.project.as_deref())
            })
            .collect();
        // The third was last used too long ago for its transcript to be read.
        assert_eq!(read, [(State::Idle, Some("high"), Some("harbor-web")); 2]);
    }

    #[test]
    fn month_history_counts_sessions_by_tool_and_uses_latest_date() {
        let make = |tool, id: &str, input, last_active_ms| Session {
            tool,
            id: id.to_owned(),
            last_active_ms: Some(last_active_ms),
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            models: BTreeMap::new(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
            metadata: Default::default(),
        };
        let day = |year, month, number, sessions| Snapshot {
            day: NaiveDate::from_ymd_opt(year, month, number).unwrap(),
            total: 0,
            tools: BTreeMap::new(),
            sessions,
        };
        let today = day(2026, 12, 14, vec![make(Tool::Codex, "same", 80, 5)]);
        let mut history = HomeSessions::default();
        history.today(&today);
        history.history(
            &[
                day(2026, 11, 30, vec![make(Tool::Codex, "same", 999, 1)]),
                day(2026, 12, 1, vec![make(Tool::Codex, "same", 40, 2)]),
                day(
                    2026,
                    12,
                    13,
                    vec![
                        make(Tool::Codex, "same", 60, 4),
                        make(Tool::Claude, "same", 80, 3),
                    ],
                ),
            ],
            today.day,
        );
        assert_eq!(history.previous_tokens[&(Tool::Codex, "same".into())], 100);
        assert_eq!(history.previous_tokens[&(Tool::Claude, "same".into())], 80);
        assert_eq!(history.previous_recent[0].last_active_ms, Some(4));
        assert_eq!(history.today[0].tokens, 80);

        let live = || make(Tool::Claude, "same", 65, 5);
        let mut recent: Vec<_> = (0..HOME_MAX_ROWS)
            .map(|i| make(Tool::Codex, &format!("new-{i}"), 10, 10 + i as i64))
            .collect();
        recent.push(live());
        history.today(&day(2026, 12, 14, recent));
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let processes = BTreeMap::from([
            (
                "same".to_owned(),
                ClaudeProcessSession::fixture(State::Waiting, now_ms),
            ),
            (
                "unmeasured".to_owned(),
                ClaudeProcessSession::fixture(State::Running, now_ms),
            ),
        ]);
        let (rows, today_keys) = history.measured_candidates(
            &processes,
            &BTreeMap::new(),
            now_ms,
            usize::from(HOME_DEFAULT_ROWS),
        );
        let key = (Tool::Claude, "same".to_owned());
        let mut matching = rows.iter().filter(|row| row.key == key);
        let resumed = matching.next().unwrap();
        assert!(matching.next().is_none());
        assert!(today_keys.contains(&key));
        assert_eq!(resumed.last_active_ms, Some(5));
        assert_eq!(resumed.tokens, 145);
        assert_eq!(resumed.state(now), State::Waiting);
        assert!(!rows.iter().any(|row| row.key.1 == "unmeasured"));
        let (rows, today_keys) = history.measured_candidates(
            &processes,
            &BTreeMap::new(),
            now_ms + 31_000,
            usize::from(HOME_DEFAULT_ROWS),
        );
        assert!(!today_keys.contains(&key));
        assert_eq!(rows.iter().find(|row| row.key == key).unwrap().tokens, 80);

        let many = |prefix| {
            (0..55)
                .rev()
                .map(|index| make(Tool::Codex, &format!("{prefix}-{index}"), 20, index))
                .collect()
        };
        let today = day(2026, 12, 14, many("today"));
        history.today(&today);
        history.history(&[day(2026, 12, 13, many("prior"))], today.day);
        assert_eq!(history.today.len(), usize::from(HOME_MAX_ROWS));
        assert_eq!(history.previous_recent.len(), usize::from(HOME_MAX_ROWS));
        let none = BTreeMap::new();
        let (default, _) = history.measured_candidates(
            &none,
            &BTreeMap::new(),
            now_ms,
            usize::from(HOME_DEFAULT_ROWS),
        );
        let (expanded, _) = history.measured_candidates(
            &none,
            &BTreeMap::new(),
            now_ms,
            usize::from(HOME_MAX_ROWS),
        );
        assert_eq!(default.len(), usize::from(HOME_DEFAULT_ROWS) * 2);
        assert_eq!(expanded.len(), usize::from(HOME_MAX_ROWS) * 2);

        let mut sessions = many("today");
        sessions.insert(51, make(Tool::Codex, "active-beyond-cap", 10, now_ms));
        history.today(&day(2026, 12, 14, sessions));
        for limit in [5, 24, 50] {
            let (_, candidates) =
                history.measured_candidates(&none, &BTreeMap::new(), now_ms, limit);
            assert!(candidates.contains(&(Tool::Codex, "active-beyond-cap".into())));
        }
        let (_, expired) =
            history.measured_candidates(&none, &BTreeMap::new(), now_ms + READING_MS + 1, 5);
        assert!(!expired.contains(&(Tool::Codex, "active-beyond-cap".into())));

        history.today(&day(2027, 1, 1, Vec::new()));
        assert!(history.previous_recent.is_empty() && history.previous_tokens.is_empty());
    }
}
