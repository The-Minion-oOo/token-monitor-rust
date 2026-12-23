use super::appearance::Palette;
use super::{
    BenchmarkEvent, Page, Period, RangeUsage, TrayApp, emit_benchmark, model_settings, muted,
    show_cost_metric, usage_bar,
};
use crate::desktop_locale;
use crate::desktop_locale::phrase;
use crate::scanner_report::ModelUsage;
use crate::usage::Tool;
use eframe::egui::{self, RichText, Ui};
use std::cmp::Reverse;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, serde::Serialize)]
pub(super) struct BenchmarkRow {
    tool: Tool,
    tokens: u128,
    cost: Option<f64>,
    unpriced: Option<u64>,
    models: Vec<(String, u64)>,
}

fn ordered_models(models: &BTreeMap<String, ModelUsage>) -> Vec<(&String, &ModelUsage)> {
    let mut rows: Vec<_> = models.iter().collect();
    rows.sort_unstable_by(|(left_name, left), (right_name, right)| {
        right
            .tokens
            .total()
            .cmp(&left.tokens.total())
            .then_with(|| right.cost_usd.total_cmp(&left.cost_usd))
            .then_with(|| left_name.cmp(right_name))
    });
    rows
}

fn report_tools(
    ui: &Ui,
    period: Period,
    usage: &RangeUsage<'_>,
    tools: &[Tool],
    aliases: &model_settings::Aliases,
) {
    let Some(totals) = usage.totals else { return };
    let rows: Vec<_> = tools
        .iter()
        .map(|&tool| {
            let price = usage.pricing.and_then(|report| report.tools.get(&tool));
            let models = usage.pricing.and_then(|report| report.models.get(&tool));
            BenchmarkRow {
                tool,
                tokens: totals[tool.index()],
                cost: price.map(|price| price.cost_usd),
                unpriced: price.map(|price| price.unpriced_tokens),
                models: models
                    .into_iter()
                    .flat_map(ordered_models)
                    .map(|(name, usage)| {
                        (
                            model_settings::label(aliases, name).to_owned(),
                            usage.tokens.total(),
                        )
                    })
                    .collect(),
            }
        })
        .collect();
    let id = ui.make_persistent_id("tool-usage-benchmark");
    let changed = ui.data_mut(|data| {
        if data
            .get_temp::<(Period, Vec<BenchmarkRow>)>(id)
            .is_some_and(|(saved_period, saved_rows)| saved_period == period && saved_rows == rows)
        {
            return false;
        }
        data.insert_temp(id, (period, rows.clone()));
        true
    });
    if changed {
        emit_benchmark(BenchmarkEvent::ToolUsage { period, rows });
    }
}

impl TrayApp {
    pub(super) fn tools_usage_ui(&mut self, ui: &mut Ui) {
        self.workspace_navigation(ui, Page::Tools);
        if self.page != Page::Tools {
            return;
        }
        let period = self.period;
        let usage = self.current_usage().detail_for_period(
            period,
            self.usage_freshness(),
            &self.retained_history_days,
        );
        self.show_period_total(ui, &usage, true);
        if !matches!(period, Period::Today | Period::Month | Period::AllTime) {
            ui.small(desktop_locale::text(ui, period.title()));
        }
        if period != Period::Yesterday && self.snapshot_saved && self.snapshot.is_some() {
            ui.small("Showing saved usage for today.");
        }
        let range_error = match period {
            Period::Today => None,
            Period::AllTime => self.lifetime_error,
            _ => self.history_error,
        };
        for message in [self.message, range_error, self.price_message]
            .into_iter()
            .flatten()
        {
            ui.small(phrase(ui, message));
        }
        let Some(totals) = usage.totals else {
            if range_error.is_none() && self.message.is_none() {
                ui.small("Reading tool usage…");
            }
            return;
        };
        let mut tools: Vec<_> = Tool::ALL
            .into_iter()
            .filter(|tool| totals[tool.index()] != 0)
            .collect();
        tools.sort_by_key(|tool| Reverse(totals[tool.index()]));
        if self.benchmark {
            report_tools(ui, period, &usage, &tools, &self.model_settings.aliases);
        }
        let Some(peak) = tools.first().map(|tool| totals[tool.index()]) else {
            ui.small("No tool usage in this date range.");
            return;
        };
        let total = totals.into_iter().sum::<u128>();
        let palette = Palette::workspace(ui);
        let language = desktop_locale::language(ui);
        let currency = self.currency.display();
        let aliases = &self.model_settings.aliases;
        egui::ScrollArea::vertical()
            .id_salt("tools-usage")
            .show(ui, |ui| {
                for tool in tools {
                    let tokens = totals[tool.index()];
                    let share = 100.0 * tokens as f64 / total as f64;
                    let mode = super::detail_tokens::Mode::read(ui);
                    let report = usage.pricing;
                    let body = |ui: &mut Ui| {
                        if let Some(tool_price) = report.and_then(|report| report.tools.get(&tool))
                        {
                            let unpriced = u128::from(tool_price.unpriced_tokens);
                            let price = currency.localized_cost(
                                language,
                                tool_price.cost_usd,
                                tokens,
                                unpriced,
                            );
                            show_cost_metric(ui, (&price, tool_price.cost_usd, unpriced, currency));
                        }
                        if let Some(models) = report.and_then(|report| report.models.get(&tool)) {
                            for (model, value) in ordered_models(models) {
                                ui.scope_builder(
                                    egui::UiBuilder::new().scope_id(egui::Id::unique((
                                        "tool-model-count",
                                        tool.name(),
                                        model,
                                    ))),
                                    |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(model_settings::label(aliases, model))
                                                .on_hover_text(model);
                                            let tokens = value.tokens.total();
                                            let label = RichText::new(
                                                mode.localized_count(tokens, language),
                                            )
                                            .color(muted(ui));
                                            mode.label(ui, label, || {
                                                crate::desktop_ui::format_tokens(tokens)
                                            });
                                        });
                                    },
                                );
                            }
                        } else {
                            ui.small("No model breakdown is available for this range.");
                        }
                    };
                    if mode.enabled() {
                        let id = ui.make_persistent_id(tool.name());
                        let mut state =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                id,
                                false,
                            );
                        let header = ui.scope_builder(
                            egui::UiBuilder::new().scope_id(id.with("compact-header")),
                            |ui| {
                                ui.horizontal(|ui| {
                                    let name = tool.name();
                                    let icon = if state.is_open() { "⌄" } else { "›" };
                                    let disclosure = ui.add(
                                        egui::Button::new(
                                            RichText::new(format!("{icon}  {name}")).monospace(),
                                        )
                                        .frame_when_inactive(false),
                                    );
                                    if disclosure.clicked() {
                                        state.toggle(ui);
                                    }
                                    disclosure.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::Role::DisclosureTriangle,
                                            ui.is_enabled(),
                                            name,
                                        )
                                    });
                                    ui.ctx().accesskit_node_builder(disclosure.id, |node| {
                                        node.set_expanded(state.is_open());
                                    });
                                    mode.label(
                                        ui,
                                        RichText::new(mode.localized_count(tokens, language))
                                            .monospace(),
                                        || crate::desktop_ui::format_tokens(tokens),
                                    );
                                    ui.monospace(format!("· {share:.1}%"));
                                })
                            },
                        );
                        state.show_body_indented(&header.response, ui, body);
                    } else {
                        let heading =
                            format!("{} · {} · {share:.1}%", tool.name(), language.count(tokens));
                        egui::CollapsingHeader::new(RichText::new(heading).monospace())
                            .id_salt(tool.name())
                            .show(ui, body);
                    }
                    usage_bar(ui, tokens as f64, peak as f64, palette.tool_color(tool));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner_report::Tokens;

    #[test]
    fn expanded_models_sort_by_tokens_then_cost_then_id() {
        let models = [
            ("gamma", 100, 0.70),
            ("alpha", 100, 0.10),
            ("delta", 101, 0.01),
            ("beta", 100, 0.70),
        ]
        .map(|(name, input, cost_usd)| {
            (
                name.to_owned(),
                ModelUsage {
                    tokens: Tokens {
                        input,
                        ..Default::default()
                    },
                    cost_usd,
                    ..Default::default()
                },
            )
        });
        let models = BTreeMap::from(models);
        let rows = ordered_models(&models);
        let names: Vec<_> = rows.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, ["delta", "beta", "gamma", "alpha"]);
        assert_eq!(
            rows.iter().map(|(_, row)| row.tokens.total()).sum::<u64>(),
            401
        );
        assert!((rows.iter().map(|(_, row)| row.cost_usd).sum::<f64>() - 1.51).abs() < 1e-12);
    }
}
