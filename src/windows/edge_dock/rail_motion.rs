//! Transient number motion for the visible rows of the native Edge Dock.

#[cfg(windows)]
mod roll;

use crate::desktop_ui::Compact;
use crate::windows::{currency, display_options::Numbers};
#[cfg(windows)]
pub(super) use roll::Motion;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Unit {
    Tokens,
    Count,
    Rate,
    LabelledRate,
    Percent,
    CachePercent,
    Cost { partial: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Value(pub(super) f64, pub(super) Unit);

impl Value {
    pub(super) fn label(self, compact: Compact, currency: currency::Display) -> String {
        let Self(value, unit) = self;
        match unit {
            Unit::Tokens => compact.tray_count(value.round() as u128),
            Unit::Count => (value.round() as u128).to_string(),
            Unit::Rate => compact.rate(value),
            Unit::LabelledRate => format!("{} tok/s", compact.rate(value)),
            Unit::Percent => format!("{value:.0}%"),
            Unit::CachePercent if value > 0.0 && value < 1.0 => "<1%".into(),
            Unit::CachePercent => format!("{value:.0}%"),
            Unit::Cost { partial } => {
                let amount = currency.short_cost(value, compact);
                if partial {
                    format!("{amount} + ?")
                } else {
                    amount
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub(super) numbers: Numbers,
    pub(super) compact: Compact,
    pub(super) currency: currency::Display,
    pub(super) show_used: bool,
}
