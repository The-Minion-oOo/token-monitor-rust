use super::{
    appearance::Palette, currency, dashboard::duration_label, detail_tokens, model_settings,
};
use crate::desktop_locale::{self, Text};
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
        }
    }

    pub(super) fn draw(&self, ui: &mut Ui, display: currency::Display) {
        let language = desktop_locale::language(ui);
        let palette = Palette::workspace(ui);
        let tokens = detail_tokens::Mode::read(ui);
        let compact = |count| tokens.compact_count(count, language);
        ui.small(language.text(Text::DashboardHistoryScope));
        let rows = [
            (Text::DashboardHistoryTokens, self.tokens.map(compact)),
            (
                Text::DashboardHistoryCost,
                self.usd
                    .map(|usd| display.compact_dashboard_cost(language, usd, tokens)),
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
        let available = ui.available_width();
        let minimum_width = rows
            .iter()
            .map(|(label, _)| {
                ui.painter()
                    .layout_no_wrap(
                        language.text(*label).to_owned(),
                        egui::FontId::proportional(10.0),
                        palette.secondary,
                    )
                    .size()
                    .x
                    + 14.0
            })
            .fold(92.0, f32::max);
        let columns = ((available + 8.0) / (minimum_width + 8.0))
            .floor()
            .clamp(1.0, 8.0) as usize;
        let width = (available - 8.0 * (columns - 1) as f32) / columns as f32;
        egui::Grid::new("dashboard-history-summary")
            .num_columns(columns)
            .spacing([8.0, 8.0])
            .show(ui, |ui| {
                for (index, (label, value)) in rows.into_iter().enumerate() {
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        let name = language.text(label);
                        ui.add(
                            egui::Label::new(
                                RichText::new(name).size(10.0).color(palette.secondary),
                            )
                            .wrap(),
                        );
                        let value = value.as_deref().unwrap_or("—");
                        ui.horizontal(|ui| {
                            if matches!(label, Text::DashboardHistoryCost) && self.unpriced > 0 {
                                let reason = if self.usd.is_some() {
                                    Text::DashboardActivityPartial
                                } else {
                                    Text::NoPricing
                                };
                                let missing = format!(
                                    "{} · {} {}",
                                    language.text(reason),
                                    language.count(self.unpriced),
                                    language.text(Text::Tokens)
                                );
                                let info = ui.small_button("ⓘ");
                                info.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Button, true, &missing)
                                });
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
                            let exact = match label {
                                Text::DashboardHistoryTokens => self.tokens,
                                Text::DashboardHistoryPeak => self.peak,
                                Text::DashboardHistoryDays => {
                                    self.active_days.map(|days| days as u128)
                                }
                                Text::DashboardHistoryStreak => {
                                    self.streak.map(|days| days as u128)
                                }
                                Text::DashboardHistoryMessages => self.messages.map(u128::from),
                                _ => None,
                            };
                            let response =
                                ui.add(egui::Label::new(RichText::new(value).strong()).truncate());
                            if let Some(exact) = exact {
                                response.on_hover_text(language.count(exact));
                            } else if matches!(label, Text::DashboardHistoryCost)
                                && let Some(amount) = self.usd
                            {
                                response.on_hover_text(display.dashboard_cost(language, amount));
                            } else {
                                response.on_hover_text(value);
                            }
                        });
                    });
                    if (index + 1).is_multiple_of(columns) {
                        ui.end_row();
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::{Action, ActionRequest, Role, TreeId};

    fn contains_text(shape: &egui::Shape, value: &str) -> bool {
        match shape {
            egui::Shape::Text(paint) => paint.galley.text().contains(value),
            egui::Shape::Vec(shapes) => shapes.iter().any(|shape| contains_text(shape, value)),
            _ => false,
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
