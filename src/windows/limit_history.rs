//! What the history of one limits window shows: how much was left over time and how much
//! each day used.

use super::codex_limits::history::{readings, spend_readings};
use super::limit_readings::{Quota, Window};
use chrono::{DateTime, Local, TimeDelta, Utc};

pub(super) const DAYS: usize = 14;
/// Two readings can round the same reset differently.
const SAME_RESET: TimeDelta = TimeDelta::minutes(1);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chart {
    /// What was left, from 0 to 1 on both axes. A reset starts another line.
    pub(super) lines: Vec<Vec<[f32; 2]>>,
    /// The time runs from the start of the window to its reset, so even use is a straight line.
    pub(super) cycle: bool,
    /// Its first and its last moment.
    pub(super) span: (DateTime<Utc>, DateTime<Utc>),
    /// The percentage used between two readings of different days, which belongs to neither.
    pub(super) skipped: f64,
    /// The percentage each day used, today last. `None` without two readings to compare.
    pub(super) days: [Option<f64>; DAYS],
}

pub(super) type Point = (DateTime<Utc>, f64, Option<DateTime<Utc>>);

/// Whether `b` is a later reading of the same window before its reset.
pub(super) fn same_cycle(a: &Point, b: &Point) -> bool {
    let resets = match (a.2, b.2) {
        (Some(first), Some(second)) => (first - second).abs() <= SAME_RESET && first > b.0,
        (None, None) => true,
        _ => false,
    };
    resets && b.1 >= a.1
}

impl Chart {
    /// `None` for a balance, which has no percentage to follow.
    pub(super) fn new(quota: &Quota, window: &Window, now: DateTime<Utc>) -> Option<Self> {
        let current = (quota.checked, window.used?, window.reset);
        let mut points = readings(&quota.history, window);
        points.retain(|point| point.0 < current.0);
        points.sort_by_key(|point| point.0);
        points.push(current);
        let cycle = window.reset.zip(window.length);
        let cycle = cycle.and_then(|(at, length)| Some((at.checked_sub_signed(length)?, at)));
        let (start, end) = cycle.unwrap_or((now - TimeDelta::days(DAYS as i64), now));
        let span = (end - start).num_seconds().max(1) as f32;
        let mut lines: Vec<Vec<[f32; 2]>> = Vec::new();
        let mut days = [None; DAYS];
        let mut skipped = 0.0;
        let day = |at: DateTime<Utc>| at.with_timezone(&Local).date_naive();
        let mut before: Option<&Point> = None;
        for point in &points {
            let joined = before.filter(|before| same_cycle(before, point));
            if let Some(joined) = joined
                && let Ok(ago) = usize::try_from((day(now) - day(point.0)).num_days())
                && ago < DAYS
            {
                let used = point.1 - joined.1;
                if day(joined.0) == day(point.0) {
                    *days[DAYS - 1 - ago].get_or_insert(0.0) += used;
                } else {
                    skipped += used;
                }
            }
            if (start..=end).contains(&point.0) {
                let at = (point.0 - start).num_seconds() as f32 / span;
                let place = [at, 1.0 - point.1 as f32 / 100.0];
                match lines.last_mut() {
                    Some(line) if joined.is_some() => line.push(place),
                    _ => lines.push(vec![place]),
                }
            }
            before = Some(point);
        }
        Some(Self {
            lines,
            cycle: cycle.is_some(),
            span: (start, end),
            skipped,
            days,
        })
    }

    /// How high each day's bar is, from 0 to 1.
    pub(super) fn bars(&self) -> [Option<f32>; DAYS] {
        let peak = self
            .days
            .iter()
            .flatten()
            .fold(1.0, |peak, day| day.max(peak));
        let ceiling = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0];
        let ceiling = ceiling.into_iter().find(|step| *step >= peak);
        self.days
            .map(|day| Some((day? / ceiling.unwrap_or(peak)) as f32))
    }

    /// Whether there is nothing before the reading that is shown anyway.
    pub(super) fn is_empty(&self) -> bool {
        self.lines.iter().map(Vec::len).sum::<usize>() < 2 && self.days.iter().all(Option::is_none)
    }

    /// What today used, such as `12%`.
    pub(super) fn today(&self) -> Option<String> {
        self.days[DAYS - 1].map(|used| format!("{used:.0}%"))
    }
}

pub(super) fn spend_days(
    quota: &Quota,
    window: &Window,
    now: DateTime<Utc>,
) -> [Option<f64>; DAYS] {
    let mut samples = spend_readings(&quota.history, window);
    let cycle = window
        .reset
        .zip(window.length)
        .and_then(|(reset, length)| Some((reset.checked_sub_signed(length)?, reset)));
    samples.retain(|(time, spent, _)| {
        *time <= now
            && spent.is_finite()
            && *spent >= 0.0
            && cycle.is_none_or(|(start, end)| (start..end).contains(time))
    });
    samples.sort_unstable_by_key(|sample| sample.0);
    let day = |at: DateTime<Utc>| at.with_timezone(&Local).date_naive();
    let today = day(now);
    let mut days = [None; DAYS];
    for [(before, old, first), (time, value, since)] in samples.array_windows::<2>() {
        let days_ago = (today - day(*time)).num_days();
        if (0..DAYS as i64).contains(&days_ago)
            && before < time
            && first == since
            && old <= value
            && day(*before) == day(*time)
        {
            *days[DAYS - 1 - days_ago as usize].get_or_insert(0.0) += value - old;
        }
    }
    days
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::windows::codex_limits::history::tests::sample;
    use crate::windows::limit_readings::{Provider, tests::quota};
    use chrono::TimeZone;

    /// Some places skip the hour after midnight when their clocks change.
    fn day_start(day: chrono::NaiveDate) -> DateTime<Utc> {
        let hours = (0..3).filter_map(|hour| day.and_hms_opt(hour, 0, 0));
        let mut starts = hours.filter_map(|hour| Local.from_local_datetime(&hour).earliest());
        starts.next().unwrap().with_timezone(&Utc)
    }

    /// A weekly window that used 12 % yesterday and 6 % today.
    pub(in crate::windows) fn weekly(now: DateTime<Utc>) -> Quota {
        let reset = Some(now + TimeDelta::days(3));
        let midnight = day_start(now.with_timezone(&Local).date_naive());
        let at = |minutes: i64| midnight + TimeDelta::minutes(minutes);
        let mut quota = quota(Provider::CODEX, vec![Window::timed(10_080, 41.0, reset)]);
        quota.checked = now;
        let earlier = [
            (at(-6000), 90.0, Some(at(-5000))),
            (at(-900), 20.0, reset),
            (at(-300), 32.0, reset),
            (at(0), 35.0, reset),
        ];
        let earlier = earlier.into_iter().rev();
        quota.history = earlier
            .map(|(at, used, reset)| sample(at, 10_080, used, reset))
            .collect();
        quota
    }

    #[test]
    fn a_reset_nobody_can_mean_is_left_out() {
        let now = Utc::now();
        let mut quota = weekly(now);
        for reset in [DateTime::<Utc>::MIN_UTC, DateTime::<Utc>::MAX_UTC] {
            let named = Window::named("Weekly".into(), None, Some(5.0), None, Some(reset));
            let timed = Window::timed(300, 5.0, Some(reset));
            assert!(named.reset.is_none() && timed.reset.is_none());
            // Even such a value has a chart.
            quota.windows[0].reset = Some(reset);
            assert!(Chart::new(&quota, &quota.windows[0], now).is_some());
        }
        let soon = now + TimeDelta::days(400);
        assert_eq!(Window::timed(300, 5.0, Some(soon)).reset, Some(soon));
    }

    #[test]
    fn a_chart_splits_at_a_reset_and_counts_only_changes_within_a_day() {
        let day = Local::now().date_naive().and_hms_opt(12, 0, 0).unwrap();
        let now = Local
            .from_local_datetime(&day)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        let quota = weekly(now);
        let chart = Chart::new(&quota, &quota.windows[0], now).unwrap();
        // The change over midnight belongs to neither day.
        assert_eq!(chart.days[DAYS - 2..], [Some(12.0), Some(6.0)]);
        assert!(chart.days[..DAYS - 2].iter().all(Option::is_none));
        assert_eq!(chart.skipped, 3.0);
        assert_eq!(chart.today().as_deref(), Some("6%"));
        assert_eq!(chart.bars()[DAYS - 1], Some(0.3));
        assert!(chart.cycle);
        assert_eq!(chart.lines.len(), 1);
        assert_eq!(chart.lines[0].len(), 4);
        assert!((chart.lines[0][3][1] - 0.59).abs() < 1e-6);

        let mut other = quota.clone();
        other.windows = vec![Window::timed(300, 5.0, None)];
        let chart = Chart::new(&other, &other.windows[0], now).unwrap();
        assert_eq!((chart.lines.len(), chart.cycle), (1, false));
        assert_eq!(chart.today(), None);
        assert!(chart.is_empty());
    }
}
