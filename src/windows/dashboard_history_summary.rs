use super::dashboard_window::{DeviceUsage, LifetimeDays};
use super::{
    appearance::Palette, currency, dashboard::duration_label, detail_tokens, model_settings,
};
use crate::desktop_locale::{self, Text};
use crate::desktop_look::{self, Look, bold, heavy_font, icons, scaled};
use crate::usage::{LifetimeOverview, ModelReport};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(super) struct Summary {
    tokens: Option<u128>,
    usd: Option<f64>,
    unpriced: u128,
    active_days: Option<usize>,
    streak: Option<usize>,
    active_ms: Option<u64>,
    peak: Option<u128>,
    model: Option<String>,
    messages: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    dates_partial: bool,
}

impl Summary {
    pub(super) fn new(
        overview: &LifetimeOverview,
        models: &ModelReport,
        aliases: &model_settings::Aliases,
    ) -> Self {
        let tokens = models.tool_totals().into_iter().sum();
        let (usd, unpriced) = models.pricing_totals();
        Self {
            tokens: Some(tokens),
            usd: (usd.is_finite() && (usd > 0.0 || unpriced == 0)).then_some(usd),
            unpriced,
            active_days: Some(overview.active_dates.len()),
            streak: Some(overview.current_streak),
            active_ms: overview.counts.active_ms,
            peak: Some(overview.peak_tokens),
            model: overview
                .favorite_model
                .as_deref()
                .map(|model| model_settings::label(aliases, model).to_owned()),
            messages: overview.counts.messages,
            dates_partial: !overview.dates_complete,
        }
    }

    pub(super) fn scoped(
        usage: DeviceUsage,
        known_dates: Option<(chrono::NaiveDate, LifetimeDays)>,
        model: Option<String>,
    ) -> Self {
        let tokens = usage.tokens.filter(|_| !usage.partial());
        let price = usage.price.filter(|_| tokens.is_some());
        let usd = price
            .filter(|&(usd, tokens, unpriced)| {
                crate::scanner_report::known_cost(usd, tokens, unpriced)
            })
            .map(|(usd, _, _)| usd);
        let counts = tokens.map_or_else(Default::default, |_| usage.counts);
        let mut summary = Self {
            tokens,
            usd,
            unpriced: price.map_or(0, |(_, _, unpriced)| unpriced),
            active_ms: counts.active_ms,
            messages: counts.messages,
            model: model.filter(|_| tokens.is_some()),
            ..Self::default()
        };
        if let Some((today, dates)) =
            known_dates.filter(|(_, dates)| Some(dates.values().sum()) == tokens)
        {
            let active = |day: &chrono::NaiveDate| dates.get(day).is_some_and(|&tokens| tokens > 0);
            summary.active_days = Some(dates.keys().filter(|day| active(day)).count());
            summary.streak = Some(
                std::iter::successors(Some(today), |day| day.pred_opt())
                    .take_while(active)
                    .count(),
            );
            summary.peak = Some(dates.values().copied().max().unwrap_or_default());
        }
        summary
    }

    pub(super) fn draw(&self, ui: &mut Ui, display: currency::Display) {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        if self.dates_partial {
            ui.small(language.phrase("Dated records only in activity metrics"));
        }
        let tokens = detail_tokens::Mode::read(ui);
        let compact = |count| tokens.compact_count(count, language);
        let rows = [
            (Text::DashboardHistoryTokens, self.tokens.map(compact)),
            (
                Text::DashboardHistoryCost,
                self.usd
                    .map(|usd| display.compact_dashboard_cost(usd, tokens.compact(language))),
            ),
            (
                Text::DashboardHistoryDays,
                self.active_days.map(|value| compact(value as u128)),
            ),
            (
                Text::DashboardHistoryStreak,
                self.streak.map(|value| compact(value as u128)),
            ),
            (
                Text::DashboardHistoryTime,
                self.active_ms.map(duration_label),
            ),
            (Text::DashboardHistoryPeak, self.peak.map(compact)),
            (Text::DashboardHistoryModel, self.model.clone()),
            (
                Text::DashboardHistoryMessages,
                self.messages.map(|value| compact(u128::from(value))),
            ),
        ];
        let widest = rows
            .iter()
            .map(|(label, _)| {
                let name = language.text(*label).to_owned();
                let font = desktop_look::bold_font(ui, 10.5);
                let name = ui.painter().layout_no_wrap(name, font, palette.secondary);
                name.size().x + 14.0
            })
            .fold(92.0, f32::max);
        let columns = (ui.available_width() / widest).floor().clamp(1.0, 8.0) as usize;
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 10.0);
        for rows in rows.chunks(columns) {
            ui.columns(columns, |cells| {
                for (index, (ui, (label, value))) in cells.iter_mut().zip(rows).enumerate() {
                    let cell = ui.max_rect();
                    ui.spacing_mut().item_spacing.y = 3.5;
                    self.value(ui, *label, value.as_deref().unwrap_or("—"), display);
                    ui.vertical_centered(|ui| {
                        let name = bold(ui, language.text(*label)).size(scaled(ui, 10.5));
                        ui.add(egui::Label::new(name.color(palette.readable())).truncate());
                    });
                    if index > 0 {
                        let middle = (cell.top() + ui.min_rect().bottom()) * 0.5;
                        ui.painter().vline(
                            cell.left(),
                            middle - 14.0..=middle + 14.0,
                            (1.0, Look::of(ui).line(0.075)),
                        );
                    }
                }
            });
        }
    }

    fn value(&self, ui: &mut Ui, label: Text, value: &str, display: currency::Display) {
        let language = desktop_locale::language(ui);
        let is_cost = matches!(label, Text::DashboardHistoryCost);
        let missing = (is_cost && self.unpriced > 0).then(|| {
            let reason = if self.usd.is_some() {
                Text::DashboardActivityPartial
            } else {
                Text::NoPricing
            };
            format!(
                "{} · {} {}",
                language.text(reason),
                language.count(self.unpriced),
                language.text(Text::Tokens)
            )
        });
        let exact = match label {
            Text::DashboardHistoryTokens => self.tokens,
            Text::DashboardHistoryPeak => self.peak,
            Text::DashboardHistoryDays => self.active_days.map(|days| days as u128),
            Text::DashboardHistoryStreak => self.streak.map(|days| days as u128),
            Text::DashboardHistoryMessages => self.messages.map(u128::from),
            _ => None,
        };
        let hover = if let Some(exact) = exact {
            language.count(exact)
        } else if let Some(usd) = self.usd.filter(|_| is_cost) {
            display.dashboard_cost(language, usd)
        } else {
            value.to_owned()
        };
        let mark = if missing.is_some() { 18.0 } else { 0.0 };
        let size = egui::vec2(ui.available_width(), scaled(ui, 22.0));
        let (cell, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let text = egui::WidgetText::from(
            RichText::new(value)
                .font(heavy_font(ui, 17.0))
                .color(Palette::workspace(ui).text),
        )
        .into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (cell.width() - mark - 8.0).max(0.0),
            egui::TextStyle::Body,
        );
        let area = egui::Rect::from_min_size(
            cell.center_top() - egui::vec2((text.size().x + mark) * 0.5, 0.0),
            egui::vec2(text.size().x, cell.height()),
        );
        ui.put(area, egui::Label::new(text)).on_hover_text(hover);
        let Some(missing) = missing else { return };
        let area = egui::Rect::from_min_size(
            area.right_top() + egui::vec2(4.0, 0.0),
            egui::vec2(mark - 4.0, cell.height()),
        );
        let info = ui.interact(area, ui.scope_id().with("cost-info"), egui::Sense::click());
        let palette = Palette::workspace(ui);
        let color = if info.hovered() || info.has_focus() {
            palette.text
        } else {
            palette.secondary
        };
        let mark = egui::Rect::from_center_size(area.center(), egui::Vec2::splat(12.0));
        icons::paint(ui.painter(), icons::INFO, mark, color);
        info.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &missing));
        if info.clicked() {
            info.request_focus();
        }
        if info.has_focus() {
            egui::Tooltip::for_widget(&info).show(|ui| {
                ui.label(missing);
            });
        } else {
            info.on_hover_text(missing);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::appearance::{Palette, text_that_does_not_fit};
    use super::super::dashboard_ribbon::{Ribbon, RibbonGrouping};
    use super::*;
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};

    #[test]
    fn scoped_summary_only_counts_days_that_cover_the_lifetime_total() {
        let today: chrono::NaiveDate = "2026-12-16".parse().unwrap();
        let prior = today.pred_opt().unwrap();
        let usage = DeviceUsage::from_local(Some(50), Some((0.2, 50, 10)), None, None);
        let covered = Summary::scoped(
            usage,
            Some((today, [(prior, 30), (today, 20)].into())),
            None,
        );
        assert_eq!(covered.active_days, Some(2));
        assert_eq!(covered.streak, Some(2));
        assert_eq!(covered.peak, Some(30));
        assert_eq!(covered.usd, Some(0.2));
        assert_eq!(covered.unpriced, 10);

        let partial = Summary::scoped(usage, Some((today, [(today, 20)].into())), None);
        assert_eq!(partial.tokens, Some(50));
        assert_eq!(partial.active_days, None);
        assert_eq!(partial.streak, None);
        assert_eq!(partial.peak, None);
    }

    fn contains_text(shape: &egui::Shape, value: &str) -> bool {
        match shape {
            egui::Shape::Text(paint) => paint.galley.text().contains(value),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, value)),
            _ => false,
        }
    }

    #[test]
    fn review_a_the_history_summary_identifies_counters_limited_to_dated_records() {
        use super::super::surface_facts::tests::with_facts;
        use std::{collections::BTreeMap, sync::Arc};

        with_facts(None, |facts| {
            let today = facts.usage.today;
            let mut overview = LifetimeOverview {
                today: [0; crate::usage::Tool::ALL.len()],
                counts: crate::usage::OverviewCounts {
                    active_ms: Some(300_000),
                    messages: Some(5),
                },
                peak_tokens: 400,
                active_dates: Box::new([today]),
                dates_complete: false,
                date_tokens: Arc::new(BTreeMap::from([(today, 400)])),
                current_streak: 1,
                favorite_model: None,
                activity_prices: BTreeMap::new(),
                year: None,
                days: None,
                archive: None,
                recap_note: None,
            };
            let directory = tempfile::tempdir().unwrap();
            let display = currency::Settings::open(directory.path()).display();
            let ctx = egui::Context::default();
            for complete in [false, true] {
                overview.dates_complete = complete;
                let summary = Summary::new(
                    &overview,
                    facts.usage.lifetime.unwrap(),
                    &Default::default(),
                );
                let mut output =
                    ctx.run_ui(egui::RawInput::default(), |ui| summary.draw(ui, display));
                output.textures_delta.clear();
                assert_eq!(
                    output.shapes.iter().any(|shape| contains_text(
                        &shape.shape,
                        "Dated records only in activity metrics"
                    )),
                    !complete,
                );
            }
        });
    }

    #[test]
    fn larger_text_fits_the_summary() {
        let directory = tempfile::tempdir().unwrap();
        let display = currency::Settings::open(directory.path()).display();
        let summary = Summary {
            tokens: Some(100),
            usd: Some(1_200.0),
            unpriced: 20,
            ..Summary::default()
        };
        let ribbon = Ribbon::new(
            Some(RibbonGrouping::Tokens),
            Some([12_345, 900, 700, 0, 4_000]),
            None,
        );
        for width in [360.0, 980.0] {
            let size = egui::vec2(width, 600.0);
            let (fixed, overlaps) = text_that_does_not_fit(size, |ui| {
                summary.draw(ui, display);
                ribbon.draw(ui, Palette::workspace(ui));
            });
            assert!(fixed.is_empty(), "{width}: {fixed:?}");
            assert!(overlaps.is_empty(), "{width}: {overlaps:#?}");
        }
    }

    #[test]
    fn only_the_missing_price_information_adds_a_keyboard_control() {
        let directory = tempfile::tempdir().unwrap();
        let display = currency::Settings::open(directory.path()).display();
        for (summary, expected_buttons) in [
            (Summary::default(), 0),
            (
                Summary {
                    tokens: Some(100),
                    usd: Some(1_200.0),
                    unpriced: 20,
                    ..Summary::default()
                },
                1,
            ),
        ] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| summary.draw(ui, display));
            output.textures_delta.clear();
            let update = output.platform_output.accesskit_update.unwrap();
            let buttons: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.role() == Role::Button && node.supports_action(Action::Focus)
                })
                .collect();
            assert_eq!(buttons.len(), expected_buttons);
            if let Some((button_id, button)) = buttons.first() {
                assert!(
                    button
                        .label()
                        .is_some_and(|label| label.contains("20 tokens"))
                );
                assert!(
                    output
                        .shapes
                        .iter()
                        .any(|shape| contains_text(&shape.shape, "$1.2K"))
                );
                let mut requested = ctx.run_ui(
                    egui::RawInput {
                        events: vec![egui::Event::AccessKitActionRequest(ActionRequest {
                            action: Action::Focus,
                            target_tree: TreeId::ROOT,
                            target_node: *button_id,
                            data: None,
                        })],
                        ..Default::default()
                    },
                    |ui| summary.draw(ui, display),
                );
                requested.textures_delta.clear();
                let mut focused = ctx.run_ui(egui::RawInput::default(), |ui| {
                    summary.draw(ui, display);
                });
                focused.textures_delta.clear();
                assert!(
                    focused
                        .shapes
                        .iter()
                        .any(|shape| contains_text(&shape.shape, "20 tokens"))
                );
            }
        }
    }
}
