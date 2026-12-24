use chrono::{Datelike, Months, NaiveDate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::windows) enum RenewalMove {
    OneOff,
    #[default]
    Reanchor,
}

impl RenewalMove {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub(super) fn one_off() -> Self {
        Self::OneOff
    }
}

#[derive(Clone, Copy)]
pub(super) struct Schedule {
    first: NaiveDate,
    step: u32,
    stop: Option<NaiveDate>,
    moved: Option<(u32, NaiveDate, RenewalMove)>,
}

impl Schedule {
    pub(super) fn new(
        first: NaiveDate,
        step: u32,
        stop: Option<NaiveDate>,
        moved: Option<NaiveDate>,
        rule: RenewalMove,
    ) -> Self {
        let moved = moved.map(|date| {
            let mut index = (month_distance(first, date) / step).max(1);
            if index > 1 && anchored(first, index * step).is_none_or(|unmoved| unmoved > date) {
                index -= 1;
            }
            let nearest = anchored(first, index * step)
                .zip(anchored(first, (index + 1) * step))
                .filter(|&(before, after)| before <= date && after > date)
                .map_or(index, |(before, after)| {
                    if date - before <= after - date {
                        index
                    } else {
                        index + 1
                    }
                });
            (nearest, date, rule)
        });
        Self {
            first,
            step,
            stop,
            moved,
        }
    }

    fn charge(self, index: u32) -> Option<NaiveDate> {
        let date = match self.moved {
            Some((moved, date, _)) if index == moved => Some(date),
            Some((moved, date, RenewalMove::Reanchor)) if index > moved => {
                anchored(date, (index - moved) * self.step)
            }
            _ => anchored(self.first, index * self.step),
        }?;
        self.stop.is_none_or(|stop| date < stop).then_some(date)
    }

    fn first_index(self, start: NaiveDate) -> u32 {
        let last = NaiveDate::from_ymd_opt(9999, 12, 31).expect("valid maximum billing date");
        let mut left = 0;
        let mut right = month_distance(self.first, last) / self.step + 2;
        while left < right {
            let mid = left + (right - left) / 2;
            if self.charge(mid).is_some_and(|date| date < start) {
                left = mid + 1;
            } else {
                right = mid;
            }
        }
        left
    }

    pub(super) fn first_on_or_after(self, start: NaiveDate) -> Option<NaiveDate> {
        self.charge(self.first_index(start))
    }

    pub(super) fn between(
        self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> impl Iterator<Item = NaiveDate> + use<> {
        (self.first_index(start)..)
            .map_while(move |index| self.charge(index).filter(|&day| day <= end))
    }
}

fn anchored(first: NaiveDate, months: u32) -> Option<NaiveDate> {
    first
        .checked_add_months(Months::new(months))
        .filter(|date| date.year() <= 9999)
}

fn month_distance(first: NaiveDate, later: NaiveDate) -> u32 {
    let elapsed = (later.year() - first.year()) * 12 + later.month() as i32 - first.month() as i32;
    elapsed.max(0) as u32
}

#[cfg(test)]
mod tests {
    use super::{NaiveDate, RenewalMove, Schedule};

    fn day(value: &str) -> NaiveDate {
        value.parse().unwrap()
    }

    #[test]
    fn a_move_just_after_a_short_month_reanchors_the_nearest_bill() {
        let schedule = Schedule::new(
            day("2028-01-31"),
            1,
            None,
            Some(day("2028-03-01")),
            RenewalMove::Reanchor,
        );
        let charges: Vec<_> = schedule
            .between(day("2028-02-01"), day("2028-05-01"))
            .collect();
        assert_eq!(
            charges,
            [day("2028-03-01"), day("2028-04-01"), day("2028-05-01")]
        );
    }

    #[test]
    fn ties_move_the_earlier_bill_and_an_end_day_is_not_charged() {
        let tied = Schedule::new(
            day("2027-12-30"),
            1,
            None,
            Some(day("2028-02-14")),
            RenewalMove::Reanchor,
        );
        assert_eq!(
            tied.first_on_or_after(day("2028-01-30")),
            Some(day("2028-02-14"))
        );
        let ending = Schedule::new(
            day("2028-01-31"),
            1,
            Some(day("2028-02-29")),
            None,
            RenewalMove::OneOff,
        );
        assert_eq!(
            ending
                .between(day("2028-01-01"), day("2028-12-31"))
                .collect::<Vec<_>>(),
            [day("2028-01-31")]
        );
    }
}
