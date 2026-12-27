use crate::desktop_locale::Language;
use crate::desktop_ui::Compact;
use crate::scanner_report::ModelReport;
use objc2::MainThreadMarker;
use serde::{Deserialize, Serialize};
use tray_icon::TrayIcon;

use super::{PERIODS, Reports};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Usage {
    pub(super) tokens: u128,
    cost: f64,
    unpriced: u128,
}

impl From<&ModelReport> for Usage {
    fn from(report: &ModelReport) -> Self {
        let (cost, unpriced) = report.pricing_totals();
        Self {
            tokens: report.total_tokens(),
            cost,
            unpriced,
        }
    }
}

impl Usage {
    pub(super) fn cost_label(self) -> String {
        if !crate::scanner_report::known_cost(self.cost, self.tokens, self.unpriced) {
            return "—".into();
        }
        let partial = if self.unpriced > 0 { " + ?" } else { "" };
        format!("${}{partial}", Language::English.money(self.cost, 2))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Content {
    #[default]
    Icon,
    Tokens,
    Cost,
    TokensAndCost,
}

impl Content {
    pub(super) const ALL: [Self; 4] = [Self::Icon, Self::Tokens, Self::Cost, Self::TokensAndCost];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Icon => "Icon",
            Self::Tokens => "Tokens",
            Self::Cost => "Cost",
            Self::TokensAndCost => "Tokens and cost",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Period {
    #[default]
    Today,
    Month,
    AllTime,
}

impl Period {
    pub(super) const ALL: [Self; 3] = [Self::Today, Self::Month, Self::AllTime];

    fn index(self) -> usize {
        match self {
            Self::Today => 0,
            Self::Month => 1,
            Self::AllTime => 2,
        }
    }

    pub(super) fn label(self) -> &'static str {
        PERIODS[self.index()]
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Layout {
    pub(super) content: Content,
    pub(super) period: Period,
    pub(super) cost_first: bool,
}

impl Layout {
    pub(super) fn text(self, reports: Option<&Reports>) -> Option<String> {
        let usage = reports
            .filter(|_| self.content != Content::Icon)
            .map(|reports| Usage::from(&reports[self.period.index()]));
        let tokens = || {
            usage.map_or_else(
                || "—".into(),
                |row| Compact::default().tray_count(row.tokens),
            )
        };
        let cost = || usage.map_or_else(|| "—".into(), Usage::cost_label);
        match self.content {
            Content::Icon => None,
            Content::Tokens => Some(tokens()),
            Content::Cost => Some(cost()),
            Content::TokensAndCost if self.cost_first => Some(format!("{} · {}", cost(), tokens())),
            Content::TokensAndCost => Some(format!("{} · {}", tokens(), cost())),
        }
    }
}

pub(super) fn update_title(
    tray: &TrayIcon,
    cached: &mut Option<String>,
    next: Option<String>,
) -> bool {
    if *cached == next {
        return false;
    }
    tray.set_title(next.as_deref());
    *cached = next;
    true
}

pub(super) fn native_title(tray: &TrayIcon) -> Option<String> {
    let mtm = MainThreadMarker::new()?;
    Some(tray.ns_status_item()?.button(mtm)?.title().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_readout_distinguishes_missing_and_partial_prices() {
        assert_eq!(
            Usage {
                tokens: 0,
                cost: 0.0,
                unpriced: 0
            }
            .cost_label(),
            "$0.00"
        );
        assert_eq!(
            Usage {
                tokens: 20,
                cost: 0.0,
                unpriced: 20
            }
            .cost_label(),
            "—"
        );
        assert_eq!(
            Usage {
                tokens: 50,
                cost: 0.15,
                unpriced: 20
            }
            .cost_label(),
            "$0.15 + ?"
        );
    }
}
