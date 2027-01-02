//! What leaves this computer for a Hub, built the same way for every one of them.

use crate::history::{SessionDay, SessionDayError};
use crate::hub::fixed_ranges::outbound::TurnStates;
use crate::hub_client::{Offer, PriorDays, SessionSource, Sessions};
use crate::hub_wire::Usage;
use crate::session_activity::State;
use crate::transcripts::SharedTitles;
use crate::usage::{HomeSession, SessionSharing, Tool};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

/// Which sessions of this computer run, as Home last showed them.
#[derive(Default)]
pub(super) struct Turns {
    seen: Option<Arc<[HomeSession]>>,
    pub states: Arc<TurnStates>,
    /// Moves on when a session starts, waits or ends its turn, not each time it is looked at.
    pub version: u64,
    sent_ms: i64,
}

impl Turns {
    pub(super) fn follow(&mut self, sessions: &Arc<[HomeSession]>, now: DateTime<Utc>) {
        if (self.seen.as_ref()).is_some_and(|seen| Arc::ptr_eq(seen, sessions)) {
            return;
        }
        self.seen = Some(Arc::clone(sessions));
        let now_ms = now.timestamp_millis();
        // A device forgets what an app said after 30 seconds and then goes by the last use. That
        // says something else for a session that waits, or that has just stopped.
        let renews = sessions.iter().any(|row| {
            row.turn(now).is_some_and(|(key, turn)| {
                let recent = row.last_active_ms.is_some_and(|at| now_ms - at < 600_000);
                let differs = match turn.state {
                    State::Waiting => key.0 != Tool::Codex,
                    State::Idle => recent && !turn.finished,
                    State::Running => false,
                };
                let sent = self.states.get(&key).and_then(|turn| turn.seen_ms);
                differs && turn.seen_ms > sent
            })
        });
        let states: TurnStates = sessions.iter().filter_map(|row| row.turn(now)).collect();
        let turns = |states: &TurnStates| -> Vec<_> {
            let rows = states.iter().filter(|(_, turn)| turn.has_turn());
            rows.map(|(key, turn)| (*key, turn.state, turn.finished))
                .collect()
        };
        let changed = turns(&states) != turns(&self.states);
        if changed || renews && now_ms - self.sent_ms >= 15_000 {
            self.version = self.version.wrapping_add(1);
            self.sent_ms = now_ms;
        }
        self.states = Arc::new(states);
    }
}

/// What one Hub gets of this computer's usage.
pub(super) struct For<'a> {
    pub device: &'a str,
    pub sharing: SessionSharing,
    pub details: bool,
    pub lifetime_history: bool,
    pub connection: uuid::Uuid,
    /// The longest time between two uploads.
    pub interval: Duration,
    pub states: Arc<TurnStates>,
    pub titles: Option<(Arc<str>, Arc<SharedTitles>)>,
    pub limits: Option<Value>,
}

/// The usage of this computer, as far as it is known.
pub(super) struct Known<'a> {
    pub usage: Usage<'a>,
    pub stamp: DateTime<Utc>,
    pub days: Option<&'a PriorDays>,
    pub interval: Duration,
    pub untracked: BTreeSet<Tool>,
}

impl Known<'_> {
    pub(super) fn offer(&self, to: For<'_>) -> Option<Offer> {
        let snapshot = self.usage.snapshot;
        if snapshot.day != Local::now().date_naive() {
            return None;
        }
        let interval = self.interval.max(to.interval);
        let mut usage = self.usage;
        if !to.lifetime_history {
            usage.archive = None;
        }
        let mut summary = crate::hub_wire::sender_device(to.device, usage, self.stamp, interval);
        let tracks = |tool| !self.untracked.contains(&tool);
        crate::hub_wire::name_tracked(&mut summary, tracks);
        if let Some(limits) = to.limits {
            summary["limits"] = limits;
        }
        let projects = to.sharing == SessionSharing::Projects;
        if projects {
            let days = self.days.and_then(|days| days.as_ref().ok());
            let known = days.and_then(|days| days.projects.as_ref());
            crate::hub_wire::add_projects(&mut summary, known, to.details);
        }
        let sessions = match self.days {
            _ if to.sharing == SessionSharing::Off => Sessions::Disabled,
            Some(Ok(days)) => {
                let mut room = crate::history::MAX_SHARED_SESSIONS;
                let today = SessionDay::today(snapshot, days, tracks, &mut room);
                today.map_or(Sessions::TooLarge, |today| {
                    Sessions::Ready(Box::new(SessionSource {
                        today,
                        days: days.clone(),
                        connection: to.connection,
                        states: to.states,
                        titles: to.titles,
                        details: to.details,
                        projects,
                    }))
                })
            }
            Some(Err(SessionDayError::TooLarge)) => Sessions::TooLarge,
            Some(Err(SessionDayError::Unavailable)) | None => Sessions::Preparing,
        };
        Offer::new(to.device, summary, self.stamp, interval, sessions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hub_hears_of_a_new_turn_and_again_of_one_that_waits() {
        let start = Utc::now();
        let mut turns = Turns::default();
        let mut follow = |seconds: i64, state, last_used: i64| {
            let now = start + chrono::TimeDelta::seconds(seconds);
            let used = (start + chrono::TimeDelta::seconds(last_used)).timestamp_millis();
            let row = HomeSession::seen_for_test("one", state, used, now.timestamp_millis());
            turns.follow(&vec![row].into(), now);
            (turns.version, turns.states.len())
        };
        assert_eq!(follow(0, State::Running, 0), (1, 1));
        assert_eq!(follow(20, State::Running, 0), (1, 1));
        assert_eq!(follow(30, State::Waiting, 0), (2, 1));
        assert_eq!(follow(40, State::Waiting, 0), (2, 1));
        assert_eq!(follow(50, State::Waiting, 0), (3, 1));
        // One that stopped looks like it runs to others only as long as its use is recent.
        assert_eq!(follow(60, State::Idle, 0), (4, 1));
        assert_eq!(follow(80, State::Idle, 0), (5, 1));
        assert_eq!(follow(800, State::Idle, 0), (5, 1));
    }
}
