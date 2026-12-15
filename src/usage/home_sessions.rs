use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use super::{Config, Session, Snapshot, Tool, claude_activity, month_start};
use crate::session_activity::State;
use crate::transcripts::{Sources, TitleCache};
use chrono::{DateTime, NaiveDate, Utc};

const RECENT_ROWS: usize = 5;
const ACTIVE_CANDIDATES: usize = 24;
const ACTIVITY_MS: i64 = 10 * 60 * 1000;
const LOOKUP_RETRY: Duration = Duration::from_secs(15);
const LOOKUP_BUDGET: Duration = Duration::from_millis(120);
const ACTIVITY_BUDGET: Duration = Duration::from_millis(100);
const LEASE_BUDGET: Duration = Duration::from_millis(50);
const RETRY_DELAY: Duration = Duration::from_millis(750);
const MAX_LOOKUP_RETRIES: u8 = 2;

type Key = (Tool, String);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HomeSession {
    pub key: Key,
    pub tokens: u128,
    pub last_active_ms: Option<i64>,
    pub model: Option<String>,
    pub model_count: usize,
    pub title: Option<String>,
    state: State,
    lease: Option<claude_activity::Lease>,
}

impl HomeSession {
    pub(crate) fn new(session: &Session) -> Self {
        let mut models = session.models.iter().filter(|(_, value)| value.total() > 0);
        let first = models.next().map(|(model, _)| model);
        let model_count = models.count() + usize::from(first.is_some());
        let model = first.filter(|_| model_count == 1).cloned();
        Self {
            key: (session.tool, session.id.clone()),
            tokens: session.total().into(),
            last_active_ms: session.last_active_ms,
            model,
            model_count,
            title: None,
            state: State::Idle,
            lease: None,
        }
    }

    fn recently_active(&self, now: DateTime<Utc>) -> bool {
        self.last_active_ms.is_some_and(|stamp| {
            (0..=ACTIVITY_MS).contains(&now.timestamp_millis().saturating_sub(stamp))
        })
    }

    pub(crate) fn state(&self, now: DateTime<Utc>) -> State {
        if let Some(lease) = self
            .lease
            .filter(|lease| lease.expires_after(now.timestamp_millis()).is_some())
        {
            return lease.state;
        }
        if self.recently_active(now) {
            self.state
        } else {
            State::Idle
        }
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

#[derive(Default)]
pub(super) struct HomeSessions {
    day: Option<NaiveDate>,
    today: Vec<HomeSession>,
    previous_tokens: BTreeMap<Key, u128>,
    previous_recent: Vec<HomeSession>,
    titles: TitleCache,
    sources: Sources,
    lookup_keys: BTreeSet<Key>,
    next_lookup: Option<Instant>,
    retry_at: Option<Instant>,
    lease_poll_at: Option<Instant>,
    retries: u8,
    last_published: Vec<HomeSession>,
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
            .take(ACTIVE_CANDIDATES)
            .map(HomeSession::new)
            .collect();
    }

    pub(super) fn history(&mut self, days: &[Snapshot], today: NaiveDate) {
        self.previous_tokens.clear();
        let mut recent = BTreeMap::<Key, HomeSession>::new();
        for day in days
            .iter()
            .filter(|day| (month_start(today)..today).contains(&day.day))
        {
            for session in &day.sessions {
                *self
                    .previous_tokens
                    .entry((session.tool, session.id.clone()))
                    .or_default() += u128::from(session.total());
            }
            for session in day.sessions.iter().take(RECENT_ROWS) {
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
        self.previous_recent.truncate(RECENT_ROWS);
    }

    pub(super) fn update(
        &mut self,
        config: &Config,
        now: DateTime<Utc>,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<HomeSession>> {
        let today_keys: BTreeSet<_> = self.today.iter().map(|row| row.key.clone()).collect();
        let mut rows: Vec<_> = self
            .previous_recent
            .iter()
            .filter(|row| !today_keys.contains(&row.key))
            .chain(&self.today)
            .cloned()
            .collect();
        rows.sort_unstable_by(|a, b| a.order().cmp(&b.order()));
        let keys: BTreeSet<_> = rows
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                row.key.0.is_core()
                    && (*index < RECENT_ROWS
                        || (today_keys.contains(&row.key) && row.recently_active(now)))
            })
            .map(|(_, row)| row.key.clone())
            .collect();
        let title_deadline = Instant::now() + LOOKUP_BUDGET;
        let keys_changed = keys != self.lookup_keys;
        if keys_changed {
            self.retries = 0;
            self.retry_at = None;
        }
        if keys.is_empty() {
            self.lookup_keys.clear();
            self.sources.clear();
            self.next_lookup = None;
            self.retry_at = None;
        } else if keys_changed || self.next_lookup.is_none_or(|when| when <= Instant::now()) {
            self.lookup_keys = keys;
            let catalog = self
                .titles
                .scan_home(config, self.lookup_keys.iter().cloned(), || {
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
                    }
                }
            }
            let finished = Instant::now();
            self.retry_at = if catalog.more_titles && self.retries < MAX_LOOKUP_RETRIES {
                self.retries += 1;
                Some(finished + RETRY_DELAY)
            } else {
                None
            };
            self.next_lookup = Some(self.retry_at.unwrap_or(finished + LOOKUP_RETRY));
        }
        let lease_deadline = Instant::now() + LEASE_BUDGET;
        let claude_sessions = self
            .today
            .iter()
            .filter(|row| row.key.0 == Tool::Claude)
            .map(|row| row.key.1.as_str())
            .collect();
        let leases = claude_activity::read(
            &config.claude_home,
            &config.home,
            &claude_sessions,
            now.timestamp_millis(),
            || cancelled() || Instant::now() >= lease_deadline,
        );
        self.lease_poll_at = leases
            .as_ref()
            .map(|_| Instant::now() + claude_activity::POLL_INTERVAL);
        let activity_deadline = Instant::now() + ACTIVITY_BUDGET;
        for row in &mut rows {
            let before_today = self.previous_tokens.get(&row.key).copied().unwrap_or(0);
            row.tokens = if today_keys.contains(&row.key) {
                row.tokens + before_today
            } else {
                before_today
            };
            if row.key.0 == Tool::Claude {
                row.lease = leases
                    .as_ref()
                    .and_then(|leases| leases.get(&row.key.1))
                    .copied();
            }
            if let Some(source) = self.sources.get(&row.key) {
                row.title = source.title.clone();
                if !cancelled()
                    && Instant::now() < activity_deadline
                    && today_keys.contains(&row.key)
                    && row.recently_active(now)
                    && let Some(transcript) = &source.transcript
                {
                    row.state = transcript.home_activity(now).unwrap_or(State::Idle);
                }
            }
        }
        if cancelled() {
            return None;
        }
        let mut index = 0;
        rows.retain(|row| {
            index += 1;
            index <= RECENT_ROWS || row.state(now) != State::Idle
        });
        if rows == self.last_published {
            return None;
        }
        Some(rows)
    }

    pub(super) fn retry_at(&self) -> Option<Instant> {
        self.retry_at.into_iter().chain(self.lease_poll_at).min()
    }

    pub(super) fn published(&mut self, rows: &[HomeSession]) {
        self.last_published.clear();
        self.last_published.extend_from_slice(rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Tokens;

    #[test]
    fn activity_expires_and_rejects_future_session_dates() {
        let now = Utc::now();
        let mut row = HomeSession {
            key: (Tool::Codex, "generated".into()),
            tokens: 140,
            last_active_ms: Some(now.timestamp_millis() - ACTIVITY_MS),
            model: None,
            model_count: 0,
            title: None,
            state: State::Waiting,
            lease: None,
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
    fn active_process_registry_state_expires_to_transcript_state() {
        let now = Utc::now();
        let mut row = HomeSession {
            key: (Tool::Claude, "generated".into()),
            tokens: 260,
            last_active_ms: Some(now.timestamp_millis() - 1_000),
            model: None,
            model_count: 0,
            title: None,
            state: State::Running,
            lease: Some(claude_activity::Lease::new(
                State::Idle,
                now.timestamp_millis(),
            )),
        };
        assert_eq!(row.state(now), State::Idle);
        assert_eq!(row.expires_after(now), Some(Duration::from_secs(30)));
        let elapsed = now + chrono::TimeDelta::seconds(30);
        assert_eq!(row.state(elapsed), State::Running);
        row.lease = Some(claude_activity::Lease::new(
            State::Waiting,
            now.timestamp_millis(),
        ));
        assert_eq!(row.state(now), State::Waiting);
        assert_eq!(row.state(elapsed), State::Running);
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
        history.today(&day(2027, 1, 1, Vec::new()));
        assert!(history.previous_recent.is_empty() && history.previous_tokens.is_empty());
    }
}
