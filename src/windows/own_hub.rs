use crate::hub::Hub;
use crate::hub_client::{Endpoint, Offer, Producer};
use crate::usage::SessionSharing;
use chrono::NaiveDate;
use std::time::{Duration, Instant};

/// An upload that was already on its way when the sharing ended has arrived by then.
const LATE_UPLOAD: Duration = Duration::from_secs(5);

/// What this computer shows of its spend and its sessions on the Hub that the app runs itself.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Choices {
    pub spend: bool,
    pub lifetime_history: bool,
    pub sessions: bool,
    pub details: bool,
    pub projects: bool,
    pub titles: bool,
}

impl Choices {
    pub(super) fn sharing(self) -> SessionSharing {
        match (self.sessions, self.projects) {
            (false, _) => SessionSharing::Off,
            (true, false) => SessionSharing::Usage,
            (true, true) => SessionSharing::Projects,
        }
    }
}

/// The state of the usage that the next upload has.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Observed {
    pub version: u64,
    /// Changes when a session starts or ends its turn.
    pub turns: u64,
    pub day: NaiveDate,
    /// Whether the sessions are known.
    pub ready: bool,
}

/// Sends the sessions of this computer to the app's own Hub, as an agent on it would. The Hub
/// counts them instead of what the app publishes.
#[derive(Default)]
pub(super) struct OwnHub {
    /// The Hub with the protected secret that the uploads use.
    producer: Option<(String, Vec<u8>, Producer)>,
    connection: uuid::Uuid,
    sent: Option<(Observed, Choices)>,
    remove_again: Option<Instant>,
    /// Whether the Hub was told to drop the titles, which it can also have from before a restart.
    untitled: bool,
}

impl OwnHub {
    /// Follows the choices for `hub`. Another program can send the same usage, and then the app
    /// doesn't.
    pub(super) fn follow(
        &mut self,
        hub: Option<(&Hub, &[u8])>,
        device: &str,
        choices: Choices,
        observed: Option<Observed>,
        endpoint: impl FnOnce() -> Option<Endpoint>,
        build: impl FnOnce(uuid::Uuid) -> Option<Offer>,
    ) {
        let Some((hub, secret)) = hub else {
            *self = Self::default();
            return;
        };
        if let Some(at) = self.remove_again {
            if at <= Instant::now() {
                self.remove_again = None;
                hub.remove_device(device);
            } else if choices.sessions {
                return;
            }
        }
        if !choices.sessions {
            if self.producer.take().is_some() {
                self.sent = None;
                self.remove_again = Some(Instant::now() + LATE_UPLOAD);
                hub.remove_device(device);
            }
            return;
        }
        self.remove_again = None;
        if !choices.titles && !self.untitled {
            if self.sent.take_if(|(_, sent)| sent.titles).is_some()
                && let Some((_, _, producer)) = &self.producer
            {
                producer.offer(None);
            }
            hub.remove_titles(device);
        }
        self.untitled = !choices.titles;
        let address = hub.address.to_string();
        let current = self
            .producer
            .as_ref()
            .is_some_and(|(at, with, _)| *at == address && with == secret);
        if !current {
            self.sent = None;
            self.connection = uuid::Uuid::new_v4();
            let producer = endpoint().and_then(|endpoint| Producer::start(endpoint).ok());
            self.producer = producer.map(|producer| (address, secret.to_vec(), producer));
        }
        let Some(((_, _, producer), observed)) = self.producer.as_ref().zip(observed) else {
            return;
        };
        let waits = self.sent.is_some_and(|(sent, chosen)| {
            let same = chosen == choices;
            // The sessions follow a moment after the totals, so the last ones stay until then.
            same && (sent == observed
                || (sent.ready && !observed.ready && sent.day == observed.day))
        });
        if waits {
            return;
        }
        if let Some(offer) = build(self.connection) {
            producer.offer(Some(offer));
            self.sent = Some((observed, choices));
        }
    }

    /// How long until the Hub has to remove the device once more. Someone has to call `follow` then.
    pub(super) fn wait(&self) -> Option<Duration> {
        let due = self.remove_again?;
        Some(due.saturating_duration_since(Instant::now()))
    }

    /// Stops without taking anything back, because another program sends the same usage.
    pub(super) fn leave(&mut self) {
        *self = Self::default();
    }

    pub(super) fn withdraw_lifetime_history(&mut self, hub: &Hub, device: &str) {
        if self.sent.is_some_and(|(_, sent)| sent.lifetime_history) {
            self.producer = None;
            self.sent = None;
            self.remove_again = Some(Instant::now() + LATE_UPLOAD);
            hub.remove_device(device);
        }
        hub.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{HubSettings, LocalUsage};
    use crate::hub_client::work::tests::offer;
    use crate::hub_wire::Usage;
    use crate::usage::{Snapshot, core_counts};
    use chrono::{Local, Utc};
    use serde_json::Value;

    const SECRET: &str = "generated-own-hub-secret";

    #[test]
    fn the_own_hub_counts_this_computer_once_with_only_the_chosen_sessions() {
        let settings = HubSettings::new("127.0.0.1:0", SECRET.into()).unwrap();
        let profile = tempfile::tempdir().unwrap();
        let hub = Hub::start(settings.in_profile(profile.path())).unwrap();
        let day = Local::now().date_naive();
        let snapshot = Snapshot {
            day,
            total: 200,
            tools: crate::usage::Tool::ALL
                .into_iter()
                .zip(core_counts(200, 0))
                .filter(|(_, tokens)| *tokens > 0)
                .map(|(tool, tokens)| {
                    let input = crate::usage::Tokens {
                        input: tokens,
                        ..Default::default()
                    };
                    (tool, input)
                })
                .collect(),
            sessions: Vec::new(),
        };
        let publish = || {
            let usage = LocalUsage::new("laptop", Usage::of(&snapshot));
            hub.publish(usage, Utc::now(), false);
        };
        publish();
        let mut own = OwnHub::default();
        let mut version = 0;
        let mut follow = |choices: Choices| {
            version += 1;
            let observed = Observed {
                turns: 0,
                version,
                day,
                ready: true,
            };
            own.follow(
                Some((&hub, b"protected")),
                "laptop",
                choices,
                Some(observed),
                || Endpoint::new(&format!("http://{}", hub.address), SECRET).ok(),
                |_| {
                    Some(offer(
                        [choices.details, choices.projects, choices.titles],
                        Utc::now(),
                    ))
                },
            );
        };
        let until = |done: &dyn Fn(&Value) -> bool| {
            let end = Instant::now() + Duration::from_secs(30);
            loop {
                let stats = hub.dashboard_inventory().map(|all| all.stats.clone());
                if let Some(stats) = stats.filter(|stats| done(stats)) {
                    // Whoever sends it, this computer is there once.
                    assert_eq!(stats["devices"].as_array().unwrap().len(), 1, "{stats}");
                    assert_eq!(stats["periods"]["today"]["totalTokens"], 200);
                    return stats;
                }
                assert!(Instant::now() < end, "the Hub took too long");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let sent = |stats: &Value| stats["fixedRangeRevisions"]["laptop"].is_string();
        let names = |stats: &Value| stats["devices"].to_string().contains("Shop");
        let titled = |stats: &Value| stats.to_string().contains("Write the release notes");

        follow(Choices::default());
        assert!(!sent(&until(&|stats| !stats["devices"].is_null())));
        let sessions = Choices {
            sessions: true,
            ..Choices::default()
        };
        follow(sessions);
        assert!(!names(&until(&sent)));
        publish();
        follow(Choices {
            details: true,
            projects: true,
            ..sessions
        });
        until(&|stats| sent(stats) && names(stats));
        follow(sessions);
        until(&|stats| sent(stats) && !names(stats));
        hub.accept_session_titles(true);
        let with_titles = Choices {
            details: true,
            titles: true,
            ..sessions
        };
        follow(with_titles);
        until(&|stats| sent(stats) && titled(stats));
        follow(Choices {
            titles: false,
            ..with_titles
        });
        until(&|stats| !titled(stats));
        // They come back with the next choice, and go when the Hub takes no titles any more.
        follow(with_titles);
        until(&titled);
        // After a restart the Hub still has them, and nothing is known yet to send without them.
        let mut restarted = OwnHub::default();
        let endpoint = || Endpoint::new(&format!("http://{}", hub.address), SECRET).ok();
        let without = Choices {
            titles: false,
            ..with_titles
        };
        let secret: &[u8] = b"protected";
        restarted.follow(
            Some((&hub, secret)),
            "laptop",
            without,
            None,
            endpoint,
            |_| None,
        );
        until(&|stats| sent(stats) && !titled(stats));
        follow(without);
        follow(with_titles);
        until(&titled);
        hub.accept_session_titles(false);
        until(&|stats| !titled(stats));
        follow(Choices::default());
        let stats = until(&|stats| !sent(stats) && stats["devices"][0]["deviceId"] != "laptop");
        assert!(!names(&stats));
        // Nothing draws the hidden window, so the app has to know when to look again.
        let wait = own.wait().unwrap();
        assert!(!wait.is_zero() && wait <= LATE_UPLOAD);
        own.remove_again = Some(Instant::now());
        assert_eq!(own.wait(), Some(Duration::ZERO));
        let secret: &[u8] = b"protected";
        let off = Choices::default();
        own.follow(Some((&hub, secret)), "laptop", off, None, || None, |_| None);
        assert_eq!(own.wait(), None);
    }
}
