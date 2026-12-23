use super::profiles::Profiles;
use crate::hub_client::titles::{Intent, Outcome, Report, Worker};
use eframe::egui::Context;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

const RETRY: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct Sharing {
    worker: Option<Worker>,
    running: bool,
    claim: Option<String>,
    retry: BTreeMap<String, Instant>,
    suppressed: BTreeSet<String>,
    error: Option<&'static str>,
}

impl Sharing {
    pub(super) fn enabled(&self, profiles: &Profiles, id: u64) -> bool {
        profiles
            .title_grant(id)
            .is_some_and(|grant| !self.suppressed.contains(&grant.owner))
    }

    pub(super) fn owner<'a>(&self, profiles: &'a Profiles, id: u64) -> Option<&'a str> {
        let grant = profiles.title_grant(id)?;
        (grant.ready && !self.suppressed.contains(&grant.owner)).then_some(grant.owner.as_str())
    }

    pub(super) fn error(&self) -> Option<&'static str> {
        self.error
    }

    /// Tries pending removals now instead of at the next retry.
    pub(super) fn retry(&mut self) {
        self.retry.clear();
    }

    pub(super) fn owner_changed(&mut self, profiles: &mut Profiles, id: u64, owner: &str) {
        if self.enabled(profiles, id) && self.owner(profiles, id) == Some(owner) {
            self.retire(profiles, id, owner);
            self.error =
                Some("The Hub title owner changed. Choose title sharing again to claim it.");
        }
    }

    pub(super) fn change(&mut self, profiles: &mut Profiles, id: u64, enabled: bool) {
        self.error = None;
        if enabled {
            match profiles.enable_titles(id) {
                Ok(owner) => self.claim = Some(owner),
                Err(error) => self.error = Some(error),
            }
        } else if let Some(grant) = profiles.title_grant(id) {
            let owner = grant.owner.clone();
            self.retire(profiles, id, &owner);
        }
    }

    pub(super) fn retire(&mut self, profiles: &mut Profiles, id: u64, owner: &str) {
        if profiles
            .title_grant(id)
            .is_none_or(|grant| grant.owner != owner)
        {
            return;
        }
        if self.claim.as_deref() == Some(owner) {
            self.claim = None;
        }
        self.suppressed.insert(owner.to_owned());
        match profiles.disable_titles(id) {
            Ok(()) => {
                self.suppressed.remove(owner);
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Removes the titles every saved Hub still holds.
    pub(super) fn retire_all(&mut self, profiles: &mut Profiles) {
        let grants: Vec<_> = profiles
            .title_grants()
            .map(|(id, grant)| (id, grant.owner.clone()))
            .collect();
        for (id, owner) in grants {
            self.retire(profiles, id, &owner);
        }
    }

    pub(super) fn poll(&mut self, profiles: &mut Profiles, current: Option<u64>, ctx: &Context) {
        let now = Instant::now();
        if let Some(report) = self.worker.as_ref().and_then(Worker::reply) {
            self.running = false;
            self.apply(profiles, report, now);
        }
        if self.running {
            return;
        }

        let known = |owner: &str| {
            profiles.cleanup_owners().any(|saved| saved == owner)
                || profiles
                    .title_grants()
                    .any(|(_, grant)| grant.owner == owner)
        };
        self.retry.retain(|owner, _| known(owner));
        self.suppressed.retain(|owner| known(owner));

        let dismissed = profiles.title_grants().find_map(|(id, grant)| {
            ((self.suppressed.contains(&grant.owner)
                || (Some(id) == current
                    && !grant.armed
                    && self.claim.as_deref() != Some(&grant.owner)))
                && self.due(&grant.owner, now))
            .then(|| (id, grant.owner.clone()))
        });
        if let Some((id, owner)) = dismissed {
            self.retire(profiles, id, &owner);
            if self.suppressed.contains(&owner) {
                self.retry.insert(owner, now + RETRY);
            }
        }
        let cleanup = profiles
            .cleanup_owners()
            .find(|owner| self.due(owner, now))
            .map(str::to_owned);
        let mut attempted_claim = false;
        let mut owner = cleanup.clone();
        let job = if let Some(owner) = cleanup {
            profiles.cleanup_job(&owner).map(Some)
        } else if let Some(id) = current
            && let Some(grant) = profiles.title_grant(id)
            && !grant.ready
            && !self.suppressed.contains(&grant.owner)
            && self.due(&grant.owner, now)
        {
            owner = Some(grant.owner.clone());
            attempted_claim = grant.armed && self.claim.as_deref() == Some(&grant.owner);
            let intent = if !grant.armed {
                Intent::Probe
            } else if attempted_claim {
                Intent::Claim
            } else {
                Intent::Renew
            };
            profiles.active_title_job(id, intent).map(Some)
        } else {
            Ok(None)
        };
        match job {
            Ok(Some(job)) => {
                if self.worker.is_none() {
                    let wake = ctx.clone();
                    self.worker = Worker::start(move || {
                        wake.request_repaint_of(eframe::egui::ViewportId::ROOT)
                    })
                    .ok();
                }
                self.running = self.worker.as_ref().is_some_and(|worker| worker.send(job));
                if self.running && attempted_claim {
                    self.claim = None;
                }
            }
            Ok(None) => (),
            Err(error) => self.error = Some(error),
        }
        if !self.running
            && let Some(owner) = owner
        {
            self.retry.insert(owner, now + RETRY);
        }
        if let Some(due) = self.retry.values().filter(|&&due| due > now).min() {
            ctx.request_repaint_after(due.saturating_duration_since(now));
        }
    }

    fn due(&self, owner: &str, now: Instant) -> bool {
        self.retry.get(owner).is_none_or(|&when| when <= now)
    }

    fn apply(&mut self, profiles: &mut Profiles, report: Report, now: Instant) {
        let owner = &report.owner;
        self.retry.remove(owner);
        if report.intent == Intent::Revoke {
            if report.outcome == Outcome::Cleared && profiles.finish_cleanup(owner).is_ok() {
                return;
            }
            self.retry.insert(report.owner, now + RETRY);
            return;
        }
        if profiles
            .title_grant(report.profile)
            .is_none_or(|grant| grant.owner != *owner)
            || self.suppressed.contains(owner)
        {
            return;
        }
        match report.outcome {
            Outcome::Available | Outcome::Granted(_) => {
                let ready = matches!(report.outcome, Outcome::Granted(_));
                if let Err(error) = profiles.mark_title_grant(report.profile, owner, ready) {
                    self.error = Some(error);
                    self.retry.insert(report.owner, now + RETRY);
                } else {
                    self.error = None;
                }
            }
            Outcome::OwnerChanged => {
                self.retire(profiles, report.profile, owner);
                self.error =
                    Some("The Hub title owner changed. Choose title sharing again to claim it.");
            }
            Outcome::Unsupported => {
                self.error = Some("Title sync is not enabled on the server.");
                self.retry.insert(report.owner, now + RETRY);
            }
            Outcome::Unauthorized | Outcome::Waiting | Outcome::Cleared => {
                self.retry.insert(report.owner, now + RETRY);
            }
        }
    }
}
