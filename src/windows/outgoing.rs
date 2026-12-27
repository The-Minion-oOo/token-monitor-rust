//! What leaves this computer for a Hub, built the same way for every one of them.

use crate::history::{SessionDay, SessionDayError};
use crate::hub_client::{Offer, PriorDays, SessionSource, Sessions};
use crate::hub_wire::Usage;
use crate::transcripts::SharedCodexTitles;
use crate::usage::{SessionSharing, Tool};
use chrono::{DateTime, Local, Utc};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

/// What one Hub gets of this computer's usage.
pub(super) struct For<'a> {
    pub device: &'a str,
    pub sharing: SessionSharing,
    pub details: bool,
    pub lifetime_history: bool,
    pub connection: uuid::Uuid,
    /// The longest time between two uploads.
    pub interval: Duration,
    pub titles: Option<(Arc<str>, Arc<SharedCodexTitles>)>,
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
