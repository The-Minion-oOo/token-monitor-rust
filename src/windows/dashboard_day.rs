//! One day's usage in the Dashboard's drawer.

use super::appearance::Palette;
use super::dashboard_drawer::{self as drawer, BarRow, Mark};
use super::{currency, detail_tokens};
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{bold, scaled};
use crate::hub::history::dashboard::trends::TrendAmount;
use chrono::NaiveDate;
use eframe::egui::{Color32, Ui};

/// One day's usage by tool or by model.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DayDetail {
    pub date: NaiveDate,
    pub by_model: bool,
    pub usage: TrendAmount,
    /// Label, color and usage, with the most tokens first.
    pub series: Vec<(String, Color32, TrendAmount)>,
}

/// `None` when none of the tokens have a price.
pub(super) fn priced(usage: &TrendAmount) -> Option<f64> {
    (usage.unpriced == 0 || usage.usd > 0.0).then_some(usage.usd)
}

/// The known cost, marked with `≈` when some of the tokens have no price.
pub(super) fn cost(display: currency::Display, language: Language, usage: &TrendAmount) -> String {
    priced(usage).map_or_else(
        || "—".into(),
        |usd| {
            let known = display.dashboard_cost(language, usd);
            if usage.unpriced > 0 {
                format!("≈{known}")
            } else {
                known
            }
        },
    )
}

/// The drawer's contents: the day's totals, then its parts by tool, by model or both.
pub(super) fn contents(ui: &mut Ui, days: &[DayDetail], display: currency::Display) {
    let Some(usage) = days.first().map(|day| day.usage) else {
        return;
    };
    let language = desktop_locale::language(ui);
    let units = detail_tokens::Mode::read(ui);
    let tokens = units.compact_count(usage.tokens, language);
    let partial = usage.unpriced > 0 && usage.usd > 0.0;
    drawer::totals(ui, &tokens, &cost(display, language, &usage), partial);
    for day in days.iter().filter(|day| !day.series.is_empty()) {
        let title = language.text(if day.by_model {
            Text::DashboardByModel
        } else {
            Text::DashboardByTool
        });
        ui.add_space(14.0);
        let title = bold(ui, title.to_uppercase()).size(scaled(ui, 10.5));
        ui.label(title.color(Palette::workspace(ui).secondary));
        ui.add_space(6.0);
        for (label, color, amount) in &day.series {
            let row = BarRow {
                mark: Mark::Swatch(*color),
                label,
                note: "",
                fraction: amount.tokens as f32 / usage.tokens.max(1) as f32,
                color: *color,
                value: &units.compact_count(amount.tokens, language),
                share: "",
                columns: [1.5, 48.0, 42.0],
            };
            row.label(ui, 26.0);
        }
    }
}
