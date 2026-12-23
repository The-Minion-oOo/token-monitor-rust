//! Estimates how fast each quota window is being used, for the adaptive refresh.

use super::rpc::Window;
use chrono::{DateTime, Utc};
use std::time::Duration;

pub(in crate::windows) const BASE: Duration = Duration::from_secs(5 * 60);
const FLOOR: Duration = Duration::from_secs(60);
const SAMPLES_AHEAD: f64 = 4.0;
const RELEASE_WEIGHT: f64 = 0.3;

#[derive(Default)]
pub(super) struct BurnRate {
    at: Option<DateTime<Utc>>,
    /// Each window with its use in percent per second.
    windows: Vec<(Window, f64)>,
}

impl BurnRate {
    pub(super) fn record(&mut self, at: DateTime<Utc>, windows: &[Window]) {
        let elapsed = match self.at {
            Some(previous) if previous >= at => return,
            Some(previous) => (at - previous).as_seconds_f64(),
            None => 0.0,
        };
        let rate = |window: &Window| {
            let Some((old, rate)) = self
                .windows
                .iter()
                .find(|(old, _)| old.bucket == window.bucket && old.minutes == window.minutes)
            else {
                return 0.0;
            };
            // A new period starts from a new baseline and keeps the last estimate.
            if old.reset != window.reset || window.used < old.used {
                return *rate;
            }
            let latest = (window.used - old.used) / elapsed;
            if latest >= *rate {
                latest
            } else {
                RELEASE_WEIGHT * latest + (1.0 - RELEASE_WEIGHT) * rate
            }
        };
        self.windows = windows
            .iter()
            .map(|window| (window.clone(), rate(window)))
            .collect();
        self.at = Some(at);
    }

    /// Five minutes, or less when a quota could run out soon.
    pub(super) fn interval(&self) -> Duration {
        self.windows
            .iter()
            .filter(|(window, rate)| *rate > 0.0 && window.used < 100.0)
            .map(|(window, rate)| (100.0 - window.used) / rate / SAMPLES_AHEAD)
            .filter(|seconds| *seconds < BASE.as_secs_f64())
            .map(|seconds| Duration::from_secs_f64(seconds).max(FLOOR))
            .min()
            .unwrap_or(BASE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(readings: &[(i64, f64, i64)]) -> Duration {
        let mut burn = BurnRate::default();
        for &(minute, used, reset) in readings {
            let at = DateTime::from_timestamp(1_800_000_000 + minute * 60, 0).unwrap();
            let window = Window {
                bucket: None,
                minutes: 300,
                used,
                reset: DateTime::from_timestamp(reset, 0),
            };
            burn.record(at, &[window]);
        }
        burn.interval()
    }

    #[test]
    fn a_fast_burn_shortens_the_interval_down_to_one_minute() {
        assert_eq!(after(&[(0, 88.0, 1)]), BASE);
        assert_eq!(after(&[(0, 85.0, 1), (5, 85.0, 1)]), BASE);
        assert_eq!(after(&[(0, 60.0, 1), (5, 80.0, 1)]).as_secs(), 75);
        assert_eq!(after(&[(0, 68.0, 1), (5, 88.0, 1)]), FLOOR);
        assert_eq!(after(&[(0, 80.0, 1), (5, 100.0, 1)]), BASE);
    }

    #[test]
    fn a_pause_relaxes_slowly_and_a_reset_is_not_a_burn() {
        // The estimate falls to 70% of its last value, not to zero.
        let paused = after(&[(0, 60.0, 1), (5, 80.0, 1), (10, 80.0, 1)]);
        assert_eq!(paused.as_secs(), 107);
        assert_eq!(after(&[(0, 10.0, 1), (5, 60.0, 2)]), BASE);
        // The same reading twice changes nothing.
        assert_eq!(after(&[(0, 60.0, 1), (0, 90.0, 1)]), BASE);
    }
}
