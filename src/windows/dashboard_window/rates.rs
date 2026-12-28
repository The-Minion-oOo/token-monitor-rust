use super::{DeviceFeed, DeviceMode, DeviceSource, DeviceState};
use crate::hub::DeviceSummary;
use crate::live_rate::{ACTIVE_FOR, Counters, Rate, RateUnit, Reading, Velocity};
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

const MAX_GAP: TimeDelta = TimeDelta::seconds(120);
const SAMPLES: usize = 60;

type Sample = (Rate, Instant);

#[derive(Clone, Copy)]
struct Report {
    day: NaiveDate,
    observed: DateTime<Utc>,
    received: DateTime<Utc>,
    totals: Counters,
}

#[derive(Default)]
struct Peer {
    previous: Option<Report>,
    current: Option<Sample>,
    history: VecDeque<(Instant, Rate)>,
}

impl Peer {
    fn observe(&mut self, report: Report, wall: DateTime<Utc>, now: Instant) {
        let Some(previous) = self.previous else {
            self.previous = Some(report);
            return;
        };
        if report.observed <= previous.observed && report.day == previous.day {
            return;
        }
        self.previous = Some(report);
        let elapsed = report.observed - previous.observed;
        let counters = (report.day == previous.day && elapsed <= MAX_GAP)
            .then(|| report.totals.delta(previous.totals))
            .flatten()
            .filter(|delta| delta.timed_output_tokens <= delta.timed_tokens);
        let Some(counters) = counters else {
            self.current = None;
            self.history.clear();
            return;
        };
        if counters.timed_tokens == 0 || counters.total_duration_ms == 0 {
            return;
        }
        let age = (wall - report.received).to_std().unwrap_or_default();
        let at = now.checked_sub(age).unwrap_or(now);
        let rate = Rate::from(counters);
        self.current = Some((rate, at + ACTIVE_FOR));
        remember(&mut self.history, at, rate);
    }

    fn active(&self, now: Instant) -> Option<Sample> {
        self.current.filter(|(_, expires)| now < *expires)
    }
}

fn remember(history: &mut VecDeque<(Instant, Rate)>, at: Instant, rate: Rate) {
    history.push_back((at, rate));
    if history.len() > SAMPLES {
        history.pop_front();
    }
}

#[derive(Default)]
pub(in crate::windows) struct Rates {
    source: Option<DeviceSource>,
    peers: BTreeMap<String, Peer>,
    fleet: Option<Sample>,
    fleet_history: VecDeque<(Instant, Rate)>,
    fleet_sampled: bool,
    native: Option<Reading>,
    native_history: VecDeque<(Instant, Reading)>,
}

pub(in crate::windows) struct View {
    pub velocity: Velocity,
    pub peers: BTreeMap<String, Sample>,
    pub unavailable: bool,
    pub partial: bool,
}

impl Rates {
    pub(super) fn sync_source(&mut self, source: Option<DeviceSource>) {
        if self.source != source {
            *self = Self {
                source,
                ..Self::default()
            };
        }
    }

    fn observe_peers<'a>(
        &mut self,
        devices: impl Iterator<Item = &'a DeviceSummary>,
        wall: DateTime<Utc>,
        now: Instant,
    ) {
        let known = devices.filter_map(|device| {
            if device.stale || device.accounting("today", wall).is_none() {
                return None;
            }
            let received = device.received_at.or(device.observed_at)?;
            if wall - received > MAX_GAP {
                return None;
            }
            let report = Report {
                day: device.observation_day?,
                observed: device.observed_at.unwrap_or(received),
                received,
                totals: device.report("today")?.timing?,
            };
            Some((device.id.as_str(), report))
        });
        let known: BTreeMap<_, _> = known.collect();
        self.peers.retain(|id, _| known.contains_key(id.as_str()));
        for (id, report) in known {
            self.peers
                .entry(id.to_owned())
                .or_default()
                .observe(report, wall, now);
        }
    }

    pub(in crate::windows) fn native(
        &mut self,
        feed: Option<&DeviceFeed>,
        local: Option<Reading>,
        wall: DateTime<Utc>,
        now: Instant,
    ) -> Option<Reading> {
        let feed = feed.filter(|feed| feed.ready && feed.peers().next().is_some());
        self.sync_source(feed.map(|feed| feed.source));
        self.observe_peers(feed.into_iter().flat_map(|feed| feed.peers()), wall, now);
        let local = local.map(|local| {
            (
                local.tokens_per_second,
                local.tokens_per_minute,
                local.expires,
            )
        });
        let active = self.peers.values().filter_map(|peer| peer.active(now));
        let all = active
            .map(|(rate, expires)| {
                (
                    rate.value(RateUnit::TokensPerSecond),
                    rate.value(RateUnit::TokensPerMinute),
                    expires,
                )
            })
            .chain(local)
            .reduce(
                |(speed, burn, expires), (other_speed, other_burn, other_expires)| {
                    (
                        speed + other_speed,
                        burn + other_burn,
                        expires.min(other_expires),
                    )
                },
            );
        let reading = all.map(|(tokens_per_second, tokens_per_minute, expires)| Reading {
            tokens_per_second,
            tokens_per_minute,
            expires,
        });
        if self.native != reading {
            self.native = reading;
            if let Some(reading) = reading {
                self.native_history.push_back((now, reading));
                if self.native_history.len() > SAMPLES {
                    self.native_history.pop_front();
                }
            }
        }
        reading
    }

    pub(in crate::windows) fn native_history(&self) -> &VecDeque<(Instant, Reading)> {
        &self.native_history
    }

    pub(super) fn observe(
        &mut self,
        scope: &DeviceState,
        local: Velocity,
        wall: DateTime<Utc>,
        now: Instant,
    ) -> View {
        self.sync_source(scope.rate_source());
        self.observe_peers(scope.current_peers(), wall, now);
        let peers: BTreeMap<_, _> = self
            .peers
            .iter()
            .filter_map(|(id, state)| Some((id.clone(), state.active(now)?)))
            .collect();
        let partial = scope.peers().any(|peer| !self.peers.contains_key(&peer.id));
        match scope.mode() {
            DeviceMode::Peer => {
                let selected = scope
                    .peers()
                    .next()
                    .and_then(|peer| self.peers.get(&peer.id));
                let velocity = selected.map_or_else(Velocity::default, |state| Velocity {
                    current: state.active(now),
                    sampled: !state.history.is_empty(),
                    history: state.history.iter().copied().collect(),
                    models: Vec::new(),
                });
                View {
                    velocity,
                    peers,
                    unavailable: selected.is_none(),
                    partial: false,
                }
            }
            DeviceMode::Local => View {
                velocity: local,
                peers,
                unavailable: false,
                partial: false,
            },
            DeviceMode::All => {
                let current = peers.values().copied().chain(local.current).reduce(
                    |(mut rate, expiry), (next, next_expiry)| {
                        rate += next;
                        (rate, expiry.min(next_expiry))
                    },
                );
                if current != self.fleet {
                    self.fleet = current;
                    if let Some((rate, _)) = current {
                        self.fleet_sampled = true;
                        remember(&mut self.fleet_history, now, rate);
                    }
                }
                let velocity = Velocity {
                    current,
                    sampled: self.fleet_sampled,
                    history: self.fleet_history.iter().copied().collect(),
                    models: local.models,
                };
                View {
                    velocity,
                    peers,
                    unavailable: false,
                    partial,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_rates_need_ordered_fresh_counters_on_the_same_day() {
        let wall: DateTime<Utc> = "2026-12-16T12:00:00Z".parse().unwrap();
        let now = Instant::now();
        let sample = |seconds, total, output, duration| Report {
            day: wall.date_naive(),
            observed: wall + TimeDelta::seconds(seconds),
            received: wall + TimeDelta::seconds(seconds),
            totals: Counters {
                timed_tokens: total,
                timed_output_tokens: output,
                total_duration_ms: duration,
            },
        };
        let mut peer = Peer::default();
        let first = sample(0, 400, 200, 2000);
        peer.observe(first, wall, now);
        assert!(peer.active(now).is_none());
        peer.observe(sample(1, 460, 220, 3000), wall + TimeDelta::seconds(1), now);
        let (rate, expires) = peer.active(now).unwrap();
        assert_eq!(
            rate.value(crate::live_rate::RateUnit::TokensPerSecond),
            20.0
        );
        assert_eq!(
            rate.value(crate::live_rate::RateUnit::TokensPerMinute),
            3600.0
        );
        peer.observe(first, wall, now);
        assert_eq!(peer.history.len(), 1);
        assert!(peer.active(expires).is_none());
        peer.observe(sample(2, 461, 240, 4000), wall + TimeDelta::seconds(2), now);
        assert!(peer.active(now).is_none());
        assert!(peer.history.is_empty());
        peer.observe(sample(3, 480, 250, 5000), wall + TimeDelta::seconds(3), now);
        assert!(peer.active(now).is_some());
        let mut next = sample(4, 1, 1, 1);
        next.day = next.day.succ_opt().unwrap();
        peer.observe(next, wall + TimeDelta::seconds(4), now);
        assert!(peer.history.is_empty());
    }

    #[test]
    fn a_hub_restart_clears_peer_and_fleet_samples() {
        let mut rates = Rates::default();
        rates.sync_source(Some(DeviceSource::Hosted));
        rates
            .peers
            .insert("returning-device".into(), Peer::default());
        rates.fleet_sampled = true;
        rates.sync_source(None);
        rates.sync_source(Some(DeviceSource::Hosted));
        assert!(rates.peers.is_empty());
        assert!(!rates.fleet_sampled);
    }
}
