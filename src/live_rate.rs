use crate::usage::Tool;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const ACTIVE_FOR: Duration = Duration::from_secs(8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub timed_tokens: u128,
    pub timed_output_tokens: u128,
    pub total_duration_ms: u128,
}

impl Counters {
    pub fn add(&mut self, other: Self) {
        self.timed_tokens += other.timed_tokens;
        self.timed_output_tokens += other.timed_output_tokens;
        self.total_duration_ms += other.total_duration_ms;
    }

    fn delta(self, previous: Self) -> Option<Self> {
        Some(Self {
            timed_tokens: self.timed_tokens.checked_sub(previous.timed_tokens)?,
            timed_output_tokens: self
                .timed_output_tokens
                .checked_sub(previous.timed_output_tokens)?,
            total_duration_ms: self
                .total_duration_ms
                .checked_sub(previous.total_duration_ms)?,
        })
    }
}

type Model = (Tool, String);
pub type ModelCounters = BTreeMap<Model, Counters>;

#[derive(Default)]
pub struct Tracker {
    previous: Option<ModelCounters>,
    sampled: bool,
    samples: BTreeMap<Model, (Counters, Instant)>,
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
            self.sampled = false;
            return;
        }
        self.samples.retain(|_, (_, expires)| now < *expires);
        for (model, counters) in current {
            let old = previous.get(model).copied().unwrap_or_default();
            if let Some(change) = counters.delta(old)
                && change.total_duration_ms > 0
                && change.timed_tokens > 0
            {
                self.samples
                    .insert(model.clone(), (change, now + ACTIVE_FOR));
                self.sampled = true;
            }
        }
    }

    pub fn sampled(&self) -> bool {
        self.sampled
    }

    pub fn reading(&self, now: Instant) -> Option<Reading> {
        let mut total = Counters::default();
        let mut expiry = None;
        for &(sample, expires) in self.samples.values().filter(|(_, expires)| now < *expires) {
            total.add(sample);
            expiry = Some(expiry.map_or(expires, |first: Instant| first.min(expires)));
        }
        let expires = expiry?;
        Some(Reading {
            tokens_per_second: total.timed_output_tokens as f64 * 1000.0
                / total.total_duration_ms as f64,
            tokens_per_minute: total.timed_tokens as f64 * 60_000.0
                / total.total_duration_ms as f64,
            expires,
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
        assert!(tracker.reading(now + Duration::from_secs(7)).is_none());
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
}
