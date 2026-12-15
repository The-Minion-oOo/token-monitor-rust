use super::Period;
use crate::desktop_locale::{Language, Text};
use serde::{Deserialize, Serialize};

pub(super) const ORDER: [Period; 7] = [
    Period::Today,
    Period::Yesterday,
    Period::Week,
    Period::Last7,
    Period::Last30,
    Period::Month,
    Period::AllTime,
];

pub(super) fn label(period: Period, language: Language) -> &'static str {
    language.text(match period {
        Period::Today => Text::DashboardRangeToday,
        Period::Yesterday => Text::DashboardRangeYesterday,
        Period::Week => Text::DashboardRangeWeek,
        Period::Last7 => Text::DashboardRangeLast7,
        Period::Last30 => Text::DashboardRangeLast30,
        Period::Month => Text::DashboardRangeMonth,
        Period::AllTime => Text::DashboardRangeAllTime,
    })
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct Choices {
    pub follow_main: bool,
    visible: [bool; ORDER.len()],
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            follow_main: false,
            visible: [true; ORDER.len()],
        }
    }
}

impl Choices {
    pub(super) fn normalize(&mut self) {
        if !self.visible.contains(&true) {
            self.visible = [true; ORDER.len()];
        }
    }

    pub(super) fn can_toggle(self, index: usize) -> bool {
        !self.follow_main
            && (!self.visible[index] || self.visible.into_iter().filter(|on| *on).count() > 1)
    }

    pub(super) fn toggle(&mut self, period: Period) -> bool {
        let Some(index) = ORDER.iter().position(|&choice| choice == period) else {
            return false;
        };
        if !self.can_toggle(index) {
            return false;
        }
        self.visible[index] = !self.visible[index];
        true
    }

    pub(super) fn order(self, main: &Main) -> Vec<Period> {
        if self.follow_main {
            if main.order.is_empty() {
                vec![Period::Today, main.middle, Period::AllTime]
            } else {
                main.order.clone()
            }
        } else {
            ORDER
                .into_iter()
                .zip(self.visible)
                .filter_map(|(period, visible)| visible.then_some(period))
                .collect()
        }
    }
}

pub(super) struct Main {
    order: Vec<Period>,
    middle: Period,
    pub default: Period,
}

impl Default for Main {
    fn default() -> Self {
        Self {
            order: Vec::new(),
            middle: Period::Month,
            default: Period::Today,
        }
    }
}

impl Main {
    pub(super) fn update(&mut self, order: &[Period], middle: Period, default: Period) -> bool {
        if self.order == order && self.middle == middle && self.default == default {
            return false;
        }
        self.order.clear();
        self.order.extend_from_slice(order);
        self.middle = middle;
        self.default = default;
        true
    }

    pub(super) fn select(&self, order: &[Period], current: Option<Period>) -> Period {
        current
            .filter(|period| order.contains(period))
            .or_else(|| order.contains(&self.default).then_some(self.default))
            .or_else(|| order.first().copied())
            .unwrap_or(Period::Today)
    }
}

#[derive(Deserialize)]
pub(super) struct MainFixture {
    pub order: Vec<Period>,
    pub middle: Period,
    pub default: Period,
}

#[cfg(test)]
mod tests {
    use super::{Choices, Main, ORDER, Period};

    #[test]
    fn following_home_preserves_the_independent_choices() {
        let mut choices = Choices::default();
        for period in ORDER.into_iter().skip(1) {
            assert!(choices.toggle(period));
        }
        assert!(!choices.toggle(Period::Today));

        let mut main = Main::default();
        assert!(main.update(&[], Period::Last7, Period::Week));
        choices.follow_main = true;
        assert_eq!(
            choices.order(&main),
            [Period::Today, Period::Last7, Period::AllTime]
        );
        assert!(!choices.toggle(Period::Week));

        let saved_order = [Period::Yesterday, Period::Today, Period::Week];
        assert!(main.update(&saved_order, Period::Month, Period::Week));
        assert_eq!(choices.order(&main), saved_order);

        choices.follow_main = false;
        assert_eq!(choices.order(&main), [Period::Today]);
    }

    #[test]
    fn selection_preserves_the_current_range_then_uses_the_saved_default() {
        let mut main = Main::default();
        let order = [Period::Yesterday, Period::Month];
        assert!(main.update(&order, Period::Month, Period::Month));
        assert!(!main.update(&order, Period::Month, Period::Month));
        assert_eq!(
            main.select(&order, Some(Period::Yesterday)),
            Period::Yesterday
        );
        assert_eq!(main.select(&order, Some(Period::Today)), Period::Month);
        assert_eq!(main.select(&order, None), Period::Month);
        assert_eq!(main.select(&[Period::Yesterday], None), Period::Yesterday);
    }

    #[test]
    fn loading_empty_choices_restores_the_standard_order() {
        let mut choices = Choices {
            visible: [false; ORDER.len()],
            ..Choices::default()
        };
        choices.normalize();
        assert_eq!(choices.order(&Main::default()), ORDER);
    }
}
