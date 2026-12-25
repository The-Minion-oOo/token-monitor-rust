#[cfg(desktop)]
use chrono::{Datelike, Weekday};
use chrono::{Days, NaiveDate};
#[cfg(desktop)]
use std::sync::atomic::{AtomicU8, Ordering};

const ACTIVITY_DAYS: u64 = 370;

pub(crate) fn activity_start(through: NaiveDate) -> NaiveDate {
    through
        .checked_sub_days(Days::new(ACTIVITY_DAYS - 1))
        .unwrap_or(NaiveDate::MIN)
}

#[cfg(desktop)]
fn week_start_setting<T>(read: impl FnOnce(&AtomicU8) -> T) -> T {
    #[cfg(not(test))]
    static FIRST: AtomicU8 = AtomicU8::new(0);
    #[cfg(not(test))]
    return read(&FIRST);
    // Tests run at the same time, so each thread has its own.
    #[cfg(test)]
    {
        thread_local!(static FIRST: AtomicU8 = const { AtomicU8::new(0) });
        FIRST.with(read)
    }
}

/// Chooses the weekday that This Week starts on in every view. Returns whether it changed.
#[cfg(desktop)]
pub(crate) fn set_week_start(first: Weekday) -> bool {
    let first = first.num_days_from_monday() as u8;
    week_start_setting(|saved| saved.swap(first, Ordering::Relaxed)) != first
}

/// The first day of This Week.
#[cfg(desktop)]
pub(crate) fn week_start(today: NaiveDate) -> NaiveDate {
    let first = u32::from(week_start_setting(|saved| saved.load(Ordering::Relaxed)));
    let days = (today.weekday().num_days_from_monday() + 7 - first) % 7;
    today
        .checked_sub_days(Days::new(days.into()))
        .unwrap_or(NaiveDate::MIN)
}

#[cfg(desktop)]
pub(crate) fn home_activity_month(today: NaiveDate) -> NaiveDate {
    use chrono::Months;

    today
        .with_day(1)
        .and_then(|day| day.checked_sub_months(Months::new(11)))
        .unwrap_or(NaiveDate::MIN)
}

#[cfg(desktop)]
pub(crate) fn home_activity_start(today: NaiveDate) -> NaiveDate {
    let first = home_activity_month(today);
    first
        .checked_sub_days(Days::new(first.weekday().num_days_from_sunday().into()))
        .unwrap_or(first)
}

#[cfg(desktop)]
pub(crate) fn activity_scan_start(today: NaiveDate) -> NaiveDate {
    activity_start(today).min(home_activity_start(today))
}
