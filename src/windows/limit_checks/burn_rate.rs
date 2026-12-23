//! Estimates how fast each quota window is being used, for the adaptive refresh.

use crate::windows::limit_readings::Window;
use chrono::{DateTime, Utc};
use std::time::Duration;

pub(in crate::windows) const BASE: Duration = Duration::from_secs(5 * 60);
const FLOOR: Duration = Duration::from_secs(60);
const SAMPLES_AHEAD: f64 = 4.0;
const RELEASE_WEIGHT: f64 = 0.3;

#[derive(Default)]
pub(super) struct BurnRate {
    at: Option<DateTime<Utc>>,
    /// Each window with a percentage, that percentage and its use in percent per second.
    windows: Vec<(Window, f64, f64)>,
}

impl BurnRate {
    pub(super) fn record(&mut self, at: DateTime<Utc>, windows: &[Window]) {
        let elapsed = match self.at {
            Some(previous) if previous >= at => return,
            Some(previous) => (at - previous).as_seconds_f64(),
            None => 0.0,
        };
        let rate = |window: &Window, used: f64| {
            let Some((old, old_used, rate)) = self
                .windows
                .iter()
                .find(|(old, ..)| old.label == window.label)
            else {
                return 0.0;
            };
            // A new period starts from a new baseline and keeps the last estimate.
            if old.reset != window.reset || used < *old_used {
                return *rate;
            }
            let latest = (used - old_used) / elapsed;
            if latest >= *rate {
                latest
            } else {
                RELEASE_WEIGHT * latest + (1.0 - RELEASE_WEIGHT) * rate
            }
        };
        self.windows = windows
            .iter()
            .filter_map(|window| {
                let used = window.used?;
                Some((window.clone(), used, rate(window, used)))
            })
            .collect();
        self.at = Some(at);
    }

    /// Five minutes, or less when a quota could run out soon.
    pub(super) fn interval(&self) -> Duration {
        self.windows
            .iter()
            .filter(|(_, used, rate)| *rate > 0.0 && *used < 100.0)
            .map(|(_, used, rate)| (100.0 - used) / rate / SAMPLES_AHEAD)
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
            let reset = DateTime::from_timestamp(1_800_000_000 + reset * 18_000, 0);
            let window = Window::timed(300, used, reset);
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
