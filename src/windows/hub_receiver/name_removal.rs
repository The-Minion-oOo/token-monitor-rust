use super::profiles::Profiles;
use crate::hub_client::names::{Outcome, Worker};
use eframe::egui::Context;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The first look waits this long too, for an upload that was already on its way.
const RETRY: Duration = Duration::from_secs(15);
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// Removes the project names that Hubs still have after the sharing ended, and this computer
/// where a Hub has it under an earlier ID.
#[derive(Default)]
pub(super) struct NameRemoval {
    worker: Option<Worker>,
    running: bool,
    /// When each Hub gets the next try, and the wait before it.
    tries: BTreeMap<String, (Instant, Duration)>,
}

impl NameRemoval {
    /// Tries again now. A new connection is a good moment for it too.
    pub(super) fn retry(&mut self) {
        for (due, wait) in self.tries.values_mut() {
            (*due, *wait) = (Instant::now(), RETRY);
        }
    }

    pub(super) fn poll(&mut self, profiles: &mut Profiles, ctx: &Context) {
        let now = Instant::now();
        if let Some((key, outcome)) = self.worker.as_ref().and_then(Worker::reply) {
            self.running = false;
            let cleared = outcome == Outcome::Cleared && profiles.finish_names(&key).is_ok();
            if cleared {
                self.tries.remove(&key);
            } else if let Some((due, wait)) = self.tries.get_mut(&key) {
                if outcome == Outcome::Waiting {
                    *wait = (*wait * 2).min(LONGEST);
                }
                *due = now + *wait;
            }
        }
        let (mut kept, mut next) = (BTreeMap::new(), None);
        for (key, removes) in profiles.name_jobs() {
            let saved = self.tries.get(key).copied();
            // A device that stays would count twice.
            let first = if removes { now } else { now + RETRY };
            let (due, wait) = saved.unwrap_or((first, RETRY));
            kept.insert(key.to_owned(), (due, wait));
            if due <= now && next.is_none() {
                next = Some(key.to_owned());
            }
        }
        self.tries = kept;
        if self.running {
            return;
        }
        if let Some(key) = next {
            if self.worker.is_none() {
                let ctx = ctx.clone();
                let wake = move || ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
                self.worker = Worker::start(wake).ok();
            }
            let job = profiles.name_job(&key).ok();
            let worker = self.worker.as_ref().zip(job);
            self.running = worker.is_some_and(|(worker, job)| worker.send(job));
            if !self.running {
                self.tries.insert(key, (now + LONGEST, LONGEST));
            }
        }
        if let Some((due, _)) = self.tries.values().filter(|(due, _)| *due > now).min() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }
}
