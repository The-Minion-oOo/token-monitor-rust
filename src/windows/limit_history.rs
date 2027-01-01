//! What the history of one limits window shows: how much was left over time and how much
//! each day used.

use super::codex_limits::history::{balance, balances, readings};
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
    /// What was used between two readings of different days, which belongs to neither.
    pub(super) skipped: f64,
    /// What each day used in percent or in its currency, today last. `None` without two readings to compare.
    pub(super) days: [Option<f64>; DAYS],
    /// The currency of a balance and the amount at the top of its axis.
    pub(super) money: Option<(String, f64)>,
}

/// Two decimals at most.
pub(super) fn short(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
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
    /// `None` without a percentage or a balance to follow.
    pub(super) fn new(quota: &Quota, window: &Window, now: DateTime<Utc>) -> Option<Self> {
        // What is gone from a balance is used, so its amounts count down from zero.
        let left = window.used.is_none().then(|| balance(window)).flatten();
        let used = window.used.or(left.as_ref().map(|(_, left)| -left))?;
        let current = (quota.checked, used, window.reset);
        let mut points = if left.is_some() {
            let known = balances(&quota.history, window).into_iter();
            known.map(|(at, left)| (at, -left, window.reset)).collect()
        } else {
            readings(&quota.history, window)
        };
        points.retain(|point| point.0 < current.0);
        points.sort_by_key(|point| point.0);
        points.push(current);
        let cycle = window.reset.zip(window.length);
        let cycle = cycle.and_then(|(at, length)| Some((at.checked_sub_signed(length)?, at)));
        let (start, end) = cycle.unwrap_or((now - TimeDelta::days(DAYS as i64), now));
        let span = (end - start).num_seconds().max(1) as f32;
        let money = left.map(|_| {
            let shown = points
                .iter()
                .filter(|point| (start..=end).contains(&point.0));
            let most = shown.fold(1.0, |most, point| f64::max(most, -point.1));
            let currency = match (&window.money, &window.spend) {
                (Some((currency, _)), _) => currency.clone(),
                (None, Some(spend)) => spend.currency.clone(),
                _ => "Credits".into(),
            };
            (currency, most * 1.08)
        });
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
                let left = match &money {
                    Some((_, top)) => -point.1.min(0.0) / top,
                    None => 1.0 - point.1 / 100.0,
                };
                let place = [at, left as f32];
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
            money,
        })
    }

    /// How high each day's bar is, from 0 to 1.
    pub(super) fn bars(&self) -> [Option<f32>; DAYS] {
        let peak = self
            .days
            .iter()
            .flatten()
            .fold(1.0, |peak, day| day.max(peak));
        let step = 10_f64.powf(peak.log10().floor());
        let ceiling = [1.0, 2.0, 5.0].map(|times| times * step);
        let ceiling = ceiling.into_iter().find(|step| *step >= peak);
        let ceiling = ceiling.unwrap_or(10.0 * step);
        self.days.map(|day| Some((day? / ceiling) as f32))
    }

    /// Whether there is no reading to show.
    pub(super) fn is_empty(&self) -> bool {
        self.lines.iter().all(Vec::is_empty) && self.days.iter().all(Option::is_none)
    }

    /// A used amount, such as `12%` or `3.5 USD`.
    pub(super) fn amount(&self, used: f64) -> String {
        match &self.money {
            Some((currency, _)) => format!("{} {currency}", short(used)),
            None => format!("{:.0}%", used.round()),
        }
    }

    pub(super) fn today(&self) -> Option<String> {
        self.days[DAYS - 1].map(|used| self.amount(used))
    }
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
        // One reading is a start, so nothing asks for the first.
        assert!(!chart.is_empty());
    }

    #[test]
    fn a_balance_has_a_trend_in_its_currency() {
        use super::super::codex_limits::history::tests::left;
        use crate::windows::limit_readings::{Counter, Provider, Spend, tests::quota};

        let noon = Local::now().date_naive().and_hms_opt(12, 0, 0).unwrap();
        let now = noon.and_local_timezone(Local).unwrap().to_utc();
        let ago = |hours| now - TimeDelta::hours(hours);
        let mut window = Window::named("Balance".into(), None, None, None, None);
        window.money = Some(("USD".into(), "18.00".into()));
        let spend = Spend {
            currency: "USD".into(),
            counter: Some(Counter::Left(18.0)),
            ..Spend::default()
        };
        for spend in [None, Some(spend)] {
            window.spend = spend;
            let mut quota = quota(Provider::CODEX, vec![window.clone()]);
            quota.checked = now;
            // A top-up of ten this morning starts another line and isn't spend.
            let amounts = [(30, 14.0), (28, 12.0), (3, 10.0), (2, 20.0), (1, 18.5)];
            let history = amounts.map(|(hours, amount)| left(ago(hours), &window, amount));
            quota.history = history.to_vec().into();
            let chart = Chart::new(&quota, &window, now).unwrap();
            assert_eq!(chart.lines.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3]);
            assert_eq!(chart.money, Some(("USD".into(), 20.0 * 1.08)));
            assert_eq!(chart.today().as_deref(), Some("2 USD"));
            assert_eq!((chart.days[DAYS - 2], chart.skipped), (Some(2.0), 2.0));
            assert!((chart.lines[1][0][1] - 1.0 / 1.08).abs() < 1e-6);
        }
        window.spent = true;
        window.spend = None;
        let other = quota(Provider::CODEX, vec![window.clone()]);
        assert!(Chart::new(&other, &window, now).is_none());
    }
}
