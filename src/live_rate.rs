pub use crate::scanner_report::Counters;
use crate::usage::Tool;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

pub(crate) const ACTIVE_FOR: Duration = Duration::from_secs(8);
/// How long the last reading stays up after the activity ends.
const SHOWN_FOR: Duration = Duration::from_secs(180);
pub const HISTORY: Duration = Duration::from_secs(300);
const HISTORY_SAMPLES: usize = 60;

/// Which of the two rates to show.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RateUnit {
    /// Output tokens per second.
    #[default]
    TokensPerSecond,
    /// All tokens per minute.
    TokensPerMinute,
}

impl RateUnit {
    pub fn label(self) -> &'static str {
        match self {
            Self::TokensPerSecond => "tok/s",
            Self::TokensPerMinute => "TPM",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::TokensPerSecond => Self::TokensPerMinute,
            Self::TokensPerMinute => Self::TokensPerSecond,
        }
    }

    /// The rate of some timed usage.
    pub fn of(self, usage: Counters) -> f64 {
        if usage.total_duration_ms == 0 {
            return 0.0;
        }
        let ms = usage.total_duration_ms as f64;
        match self {
            Self::TokensPerSecond => usage.timed_output_tokens as f64 * 1000.0 / ms,
            Self::TokensPerMinute => usage.timed_tokens as f64 * 60_000.0 / ms,
        }
    }
}

type Model = (Tool, String);
pub type ModelCounters = BTreeMap<Model, Counters>;

#[derive(Default)]
pub struct Tracker {
    previous: Option<ModelCounters>,
    sampled: bool,
    samples: BTreeMap<Model, (Counters, Instant)>,
    history: VecDeque<(Instant, Counters)>,
    revision: u64,
}

/// The latest rate, with the models behind it.
pub struct Latest<'a> {
    pub usage: Counters,
    pub models: Vec<(Tool, &'a str, Counters)>,
    /// Whether the activity behind it has ended.
    pub idle: bool,
    /// When this changes without new usage.
    pub until: Instant,
}

/// The live rate with the detail that the Dashboard shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Velocity {
    /// The usage behind the rate, and when that changes.
    pub current: Option<(Rate, Instant)>,
    pub sampled: bool,
    /// Recent readings, oldest first. Points stay here past `HISTORY` until the next one,
    /// so an idle Dashboard has nothing to redraw.
    pub history: Vec<(Instant, Rate)>,
    pub models: Vec<ModelRate>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    output_per_second: f64,
    tokens_per_minute: f64,
}

impl Rate {
    pub fn value(self, unit: RateUnit) -> f64 {
        match unit {
            RateUnit::TokensPerSecond => self.output_per_second,
            RateUnit::TokensPerMinute => self.tokens_per_minute,
        }
    }
}

impl From<Counters> for Rate {
    fn from(usage: Counters) -> Self {
        Self {
            output_per_second: RateUnit::TokensPerSecond.of(usage),
            tokens_per_minute: RateUnit::TokensPerMinute.of(usage),
        }
    }
}

impl std::ops::AddAssign for Rate {
    fn add_assign(&mut self, other: Self) {
        self.output_per_second += other.output_per_second;
        self.tokens_per_minute += other.tokens_per_minute;
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelRate {
    pub label: String,
    /// The recorded name, which decides the color.
    pub model: String,
    pub usage: Counters,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub tokens_per_second: f64,
    pub tokens_per_minute: f64,
    pub expires: Instant,
}

impl Tracker {
    pub fn observe(&mut self, current: ModelCounters, now: Instant) {
        let Some(previous) = self.previous.replace(current) else {
            return;
        };
        let current = self.previous.as_ref().unwrap();
        // A removal or counter reset can reattribute old usage. Start a new baseline.
        if previous.iter().any(|(model, old)| {
            current
                .get(model)
                .and_then(|value| value.delta(*old))
                .is_none()
        }) {
            self.samples.clear();
            self.history.clear();
            self.sampled = false;
            return;
        }
        let known = self.revision;
        for (model, counters) in current {
            let old = previous.get(model).copied().unwrap_or_default();
            if let Some(change) = counters.delta(old)
                && change.total_duration_ms > 0
                && change.timed_tokens > 0
            {
                if self.revision == known {
                    self.samples.retain(|_, (_, expires)| now < *expires);
                    self.revision += 1;
                }
                self.samples
                    .insert(model.clone(), (change, now + ACTIVE_FOR));
                self.sampled = true;
            }
        }
        if self.revision != known {
            self.history.push_back((now, self.active(now).0));
            if self.history.len() > HISTORY_SAMPLES {
                self.history.pop_front();
            }
        }
    }

    /// Changes with every new reading.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The readings of the last five minutes, oldest first.
    pub fn history(&self, now: Instant) -> impl Iterator<Item = (Instant, Counters)> {
        self.history
            .iter()
            .filter(move |(at, _)| now < *at + HISTORY)
            .copied()
    }

    /// The usage still counted at `now`, and when that changes.
    fn active(&self, now: Instant) -> (Counters, Option<Instant>) {
        let mut usage = Counters::default();
        let mut expiry: Option<Instant> = None;
        for &(sample, expires) in self.samples.values().filter(|(_, expires)| now < *expires) {
            usage.add(sample);
            expiry = Some(expiry.map_or(expires, |first| first.min(expires)));
        }
        (usage, expiry)
    }

    /// The current reading, or the last one for a while after it.
    pub fn latest(&self, now: Instant) -> Option<Latest<'_>> {
        let (mut usage, mut until) = self.active(now);
        let last = self.samples.values().map(|(_, expires)| *expires).max()?;
        let idle = until.is_none();
        if idle {
            until = Some(last + (SHOWN_FOR - ACTIVE_FOR)).filter(|until| now < *until);
        }
        let shown = |expires| if idle { expires == last } else { now < expires };
        let models: Vec<_> = self
            .samples
            .iter()
            .filter(|(_, (_, expires))| shown(*expires))
            .map(|((tool, model), (sample, _))| (*tool, model.as_str(), *sample))
            .collect();
        if idle {
            models.iter().for_each(|model| usage.add(model.2));
        }
        Some(Latest {
            usage,
            models,
            idle,
            until: until?,
        })
    }

    /// `label` names a model. Models with the same name share a row.
    pub fn velocity<'a>(&'a self, now: Instant, label: impl Fn(&'a str) -> &'a str) -> Velocity {
        let mut models = BTreeMap::<_, (&str, Counters)>::new();
        for ((_, model), (sample, _)) in self.samples.iter().filter(|(_, row)| now < row.1) {
            let row = models.entry(label(model));
            row.or_insert((model, Counters::default())).1.add(*sample);
        }
        let (usage, expires) = self.active(now);
        Velocity {
            current: expires.map(|expires| (usage.into(), expires)),
            sampled: self.sampled,
            history: self
                .history
                .iter()
                .map(|&(at, sample)| (at, sample.into()))
                .collect(),
            models: models
                .into_iter()
                .map(|(label, (model, usage))| ModelRate {
                    label: label.to_owned(),
                    model: model.to_owned(),
                    usage,
                })
                .collect(),
        }
    }

    pub fn reading(&self, now: Instant) -> Option<Reading> {
        let (usage, expires) = self.active(now);
        Some(Reading {
            tokens_per_second: RateUnit::TokensPerSecond.of(usage),
            tokens_per_minute: RateUnit::TokensPerMinute.of(usage),
            expires: expires?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(total: u128, output: u128, ms: u128) -> Counters {
        Counters {
            timed_tokens: total,
            timed_output_tokens: output,
            total_duration_ms: ms,
        }
    }

    fn codex(value: Counters) -> ModelCounters {
        BTreeMap::from([((Tool::Codex, "gpt".into()), value)])
    }

    #[test]
    fn startup_equal_counts_and_rollover_do_not_create_activity() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.observe(codex(sample(100, 20, 2_000)), now);
        assert!(tracker.reading(now).is_none());
        tracker.observe(codex(sample(300, 70, 4_000)), now);
        let first = tracker.reading(now).unwrap();
        assert_eq!(
            (first.tokens_per_second, first.tokens_per_minute),
            (25.0, 6_000.0)
        );
        tracker.observe(codex(sample(300, 70, 4_000)), now + Duration::from_secs(3));
        assert_eq!(tracker.reading(now + Duration::from_secs(7)), Some(first));
        assert!(tracker.reading(now + ACTIVE_FOR).is_none());
        tracker.observe(codex(sample(5, 0, 1_000)), now + Duration::from_secs(7));
        // The new baseline starts a new history too.
        let restarted = tracker.velocity(now + Duration::from_secs(7), |model| model);
        assert_eq!(restarted, Velocity::default());
        tracker.observe(codex(sample(15, 0, 2_000)), now + ACTIVE_FOR);
        assert_eq!(
            tracker.reading(now + ACTIVE_FOR).unwrap().tokens_per_second,
            0.0
        );
    }

    #[test]
    fn overlapping_models_keep_their_own_expiration_and_use_matched_duration() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.observe(BTreeMap::new(), now);
        let mut rows = codex(sample(100, 20, 2_000));
        tracker.observe(rows.clone(), now);
        rows.insert((Tool::Claude, "sonnet".into()), sample(360, 120, 4_000));
        tracker.observe(rows, now + Duration::from_secs(3));
        let both = tracker.reading(now + Duration::from_secs(3)).unwrap();
        assert_eq!(both.tokens_per_minute, 4_600.0);
        assert_eq!(both.expires, now + ACTIVE_FOR);
        let remaining = tracker.reading(now + ACTIVE_FOR).unwrap();
        assert_eq!(remaining.tokens_per_second, 30.0);
        assert_eq!(remaining.tokens_per_minute, 5_400.0);
    }

    #[test]
    fn the_last_reading_stays_for_a_while_with_its_history() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        tracker.observe(BTreeMap::new(), start);
        assert!(tracker.latest(start).is_none());
        let mut rows = codex(sample(100, 20, 2_000));
        tracker.observe(rows.clone(), start);
        rows.insert((Tool::Claude, "sonnet".into()), sample(360, 120, 4_000));
        tracker.observe(rows.clone(), at(3));
        tracker.observe(rows, at(5));
        assert_eq!(tracker.revision(), 2);

        let both = tracker.latest(at(3)).unwrap();
        assert_eq!(
            (both.models.len(), both.idle, both.until),
            (2, false, at(8))
        );
        // Only the model that was active last is left, first live and then idle.
        for (now, idle, until) in [(8, false, 11), (11, true, 183), (182, true, 183)] {
            let latest = tracker.latest(at(now)).unwrap();
            assert_eq!((latest.idle, latest.until), (idle, at(until)));
            assert_eq!(latest.models.len(), 1);
            assert_eq!(RateUnit::TokensPerSecond.of(latest.usage), 30.0);
            assert_eq!(RateUnit::TokensPerMinute.of(latest.usage), 5_400.0);
        }
        assert!(tracker.latest(at(183)).is_none());

        let speeds = |now| -> Vec<_> {
            let history = tracker.history(at(now));
            history
                .map(|(_, usage)| RateUnit::TokensPerSecond.of(usage))
                .collect()
        };
        assert_eq!(speeds(200), [10.0, 140.0 / 6.0]);
        assert_eq!(speeds(301), [140.0 / 6.0]);
        assert!(speeds(303).is_empty());
    }

    #[test]
    fn the_history_keeps_the_newest_sixty_readings() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        for turn in 0..=70 {
            tracker.observe(codex(sample(turn * 10, turn * turn, turn * 1_000)), now);
        }
        assert_eq!(tracker.history(now).count(), HISTORY_SAMPLES);
        assert_eq!(
            tracker.history(now).last().unwrap().1.timed_output_tokens,
            139
        );
    }

    #[test]
    fn the_detail_agrees_with_the_reading() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.observe(BTreeMap::new(), now);
        assert_eq!(tracker.velocity(now, |model| model), Velocity::default());
        let (gpt, sonnet) = (sample(100, 20, 2_000), sample(360, 120, 4_000));
        let mut rows = codex(gpt);
        rows.insert((Tool::Claude, "sonnet".into()), sonnet);
        tracker.observe(rows.clone(), now);
        let velocity = tracker.velocity(now, |model| model);
        // Home, the tray and the Edge Dock read `reading`.
        let reading = tracker.reading(now).unwrap();
        let (rate, expires) = velocity.current.unwrap();
        assert_eq!(expires, reading.expires);
        assert_eq!(
            [RateUnit::TokensPerSecond, RateUnit::TokensPerMinute].map(|unit| rate.value(unit)),
            [reading.tokens_per_second, reading.tokens_per_minute]
        );
        assert_eq!(velocity.history, [(now, rate)]);
        let row = |label: &str, model: &str, usage| ModelRate {
            label: label.into(),
            model: model.into(),
            usage,
        };
        assert_eq!(
            velocity.models,
            [row("gpt", "gpt", gpt), row("sonnet", "sonnet", sonnet)]
        );
        // Two models with one name combine the way the headline does.
        let named = tracker.velocity(now, |_| "work");
        let mut usage = gpt;
        usage.add(sonnet);
        assert_eq!(named.models, [row("work", "gpt", usage)]);
        // Repeated counters and an expired reading leave the history alone.
        let later = now + ACTIVE_FOR;
        tracker.observe(rows, later);
        let idle = tracker.velocity(later, |model| model);
        assert!(idle.current.is_none() && idle.models.is_empty() && idle.sampled);
        assert_eq!(idle.history, velocity.history);
    }
}
