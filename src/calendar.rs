use chrono::{Days, NaiveDate};

const ACTIVITY_DAYS: u64 = 370;

pub(crate) fn activity_start(through: NaiveDate) -> NaiveDate {
    through
        .checked_sub_days(Days::new(ACTIVITY_DAYS - 1))
        .unwrap_or(NaiveDate::MIN)
}

#[cfg(windows)]
pub(crate) fn home_activity_month(today: NaiveDate) -> NaiveDate {
    use chrono::{Datelike, Months};

    today
        .with_day(1)
        .and_then(|day| day.checked_sub_months(Months::new(11)))
        .unwrap_or(NaiveDate::MIN)
}

#[cfg(windows)]
pub(crate) fn home_activity_start(today: NaiveDate) -> NaiveDate {
    use chrono::Datelike;

    let first = home_activity_month(today);
    first
        .checked_sub_days(Days::new(first.weekday().num_days_from_sunday().into()))
        .unwrap_or(first)
}

#[cfg(windows)]
pub(crate) fn activity_scan_start(today: NaiveDate) -> NaiveDate {
    activity_start(today).min(home_activity_start(today))
}
