use chrono::{Days, NaiveDate};

const ACTIVITY_DAYS: u64 = 370;

pub(crate) fn activity_start(through: NaiveDate) -> NaiveDate {
    through
        .checked_sub_days(Days::new(ACTIVITY_DAYS - 1))
        .unwrap_or(NaiveDate::MIN)
}
