//! The Models view. Each model shows its tokens and price and opens to the token categories.

use super::{
    appearance::Palette,
    currency,
    home::model_rows::{ModelTotals, combine_models, model_mark},
    model_settings, motion,
    search_field::SearchField,
    usage_rows::{self, Row},
};
use crate::desktop_locale::{Text, phrase, text};
use crate::desktop_look::Look;
use crate::usage::{ModelReport, Tokens, Tool};
use eframe::egui::{self, RichText, TextStyle, Ui, vec2};

#[derive(Default)]
pub(super) struct View {
    search: SearchField,
    open: Option<String>,
}

impl View {
    /// The buttons beside the total.
    pub(super) fn actions(&mut self, ui: &mut Ui) {
        self.search.button(ui, phrase(ui, "Filter models"));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        report: &ModelReport,
        currency: currency::Display,
        settings: &model_settings::Settings,
    ) {
        if self.search.open {
            let hint = phrase(ui, "Filter models");
            ui.add_space(-8.0);
            self.search.input(ui, hint, "model-search");
            ui.add_space(12.0 - ui.spacing().item_spacing.y);
        }
        let (rows, by_cost) = ranked(report, settings);
        if rows.is_empty() {
            usage_rows::ghosts(ui, Some("No model usage in this period"), false);
            return;
        }
        let needle = self.search.query.trim().to_lowercase();
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(id, row)| {
                let name = match id {
                    UNATTRIBUTED => text(ui, Text::RibbonUnclassified),
                    _ => id,
                };
                let value = if by_cost {
                    row.cost_usd
                } else {
                    row.tokens as f64
                };
                (id, name, value, row)
            })
            .filter(|(_, name, ..)| needle.is_empty() || name.to_lowercase().contains(&needle))
            .collect();
        let Some(peak) = rows.first().map(|(_, _, value, _)| *value) else {
            self.no_matches(ui);
            return;
        };
        let palette = Palette::workspace(ui);
        let open = &mut self.open;
        egui::ScrollArea::vertical()
            .id_salt("model-usage")
            .show(ui, |ui| {
                for (place, (id, name, value, row)) in rows.iter().enumerate() {
                    let style = || {
                        let codex_only = row.codex_only();
                        let color = match row.model {
                            "unknown" if codex_only => palette.tool_color(Tool::Codex),
                            "unknown" => palette.secondary,
                            _ => palette.model_color(row.model),
                        };
                        (model_mark(row.model, codex_only), color)
                    };
                    let line = Row {
                        key: id,
                        style: &style,
                        name,
                        hint: (*id != row.model && *id != UNATTRIBUTED).then_some(row.model),
                        tokens: row.tokens,
                        cost: Some((row.cost_usd, row.unpriced)),
                        length: usage_rows::length(*value, peak),
                    };
                    let detail = |ui: &mut Ui| usage_rows::categories(ui, row.tokens, row.parts);
                    motion::reorder(ui, id, place, |ui| {
                        usage_rows::show(ui, &line, currency, open, Some(detail));
                    });
                }
            });
    }

    fn no_matches(&mut self, ui: &mut Ui) {
        let look = Look::of(ui);
        let size = TextStyle::Body.resolve(ui.style()).size;
        ui.add_space(16.0);
        let none = RichText::new(phrase(ui, "No matching models")).size(size);
        ui.label(none.color(look.muted));
        ui.add_space(5.0);
        let text = RichText::new(text(ui, Text::ClearSearch));
        let clear = egui::Button::new(text.size(size / 1.1).color(look.accent))
            .fill(egui::Color32::TRANSPARENT)
            .stroke(egui::Stroke::new(1.0, look.tint(look.accent, 0.24)))
            .corner_radius(6)
            .min_size(vec2(0.0, 24.0));
        if ui.add(clear).clicked() {
            self.search.query.clear();
            self.search.focus = true;
        }
    }
}

/// The key of the usage that no model has.
const UNATTRIBUTED: &str = "";

/// The models from the most to the least tokens, or cost when the setting asks for it and there
/// are prices. Also returns whether it was the cost.
fn ranked<'a>(
    report: &'a ModelReport,
    settings: &'a model_settings::Settings,
) -> (Vec<(&'a str, ModelTotals<'a>)>, bool) {
    let mut models = combine_models(report, &settings.aliases);
    let total = report.total_tokens();
    let known: u128 = models.values().map(|row| row.tokens).sum();
    if total > known {
        let (usd, unpriced) = report.pricing_totals();
        let rest = usd - models.values().map(|row| row.cost_usd).sum::<f64>();
        let row = ModelTotals {
            model: UNATTRIBUTED,
            tokens: total - known,
            // Sums of the same costs in another order differ after many decimals.
            cost_usd: ((rest * 1e6).round() / 1e6).max(0.0),
            unpriced: unpriced.saturating_sub(models.values().map(|row| row.unpriced).sum()),
            parts: Tokens::default(),
            codex: 0,
        };
        models.insert(UNATTRIBUTED, row);
    }
    let by_cost = settings.ranks_by_cost() && models.values().any(|row| row.cost_usd > 0.0);
    let mut rows: Vec<_> = models.into_iter().collect();
    rows.sort_unstable_by(|(id_a, a), (id_b, b)| {
        let tokens = b.tokens.cmp(&a.tokens);
        let cost = b.cost_usd.total_cmp(&a.cost_usd);
        let order = if by_cost { cost.then(tokens) } else { tokens };
        order.then_with(|| id_a.cmp(id_b))
    });
    (rows, by_cost)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile_json;
    use crate::windows::{
        model_settings::Aliases,
        usage_rows::tests::{frame, press},
    };
    use chrono::NaiveDate;
    use eframe::egui::{Context, Rect};
    use std::collections::BTreeMap;

    #[test]
    fn models_view_ranks_tokens_and_costs_and_searches_display_aliases() {
        use crate::usage::{ModelUsage, Tokens};

        let codex = ModelUsage {
            tokens: Tokens {
                input: 140,
                ..Default::default()
            },
            cost_usd: 0.42,
            unpriced_tokens: 35,
        };
        let claude = ModelUsage {
            tokens: Tokens {
                input: 260,
                ..Default::default()
            },
            cost_usd: 0.17,
            unpriced_tokens: 0,
        };
        let report = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: BTreeMap::from([(Tool::Codex, codex), (Tool::Claude, claude)]),
            models: BTreeMap::from([
                (Tool::Codex, BTreeMap::from([("gpt-5.4".into(), codex)])),
                (
                    Tool::Claude,
                    BTreeMap::from([("claude-sonnet-4-6".into(), claude)]),
                ),
            ]),
        };
        let aliases = Aliases::from([
            ("gpt-5.4".into(), "Daily Codex".into()),
            ("claude-sonnet-4-6".into(), "Daily Claude".into()),
        ]);
        let root = tempfile::tempdir().unwrap();
        profile_json::write(&root.path().join("model-aliases.json"), &aliases).unwrap();
        let display = currency::Settings::open(root.path()).display();
        let unpriced_row = |model: &ModelUsage| ModelUsage {
            cost_usd: 0.0,
            unpriced_tokens: model.tokens.total(),
            ..*model
        };
        let without_prices = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: report.day,
            tools: report
                .tools
                .iter()
                .map(|(&tool, model)| (tool, unpriced_row(model)))
                .collect(),
            models: report
                .models
                .iter()
                .map(|(&tool, rows)| {
                    let rows = rows
                        .iter()
                        .map(|(id, model)| (id.clone(), unpriced_row(model)))
                        .collect();
                    (tool, rows)
                })
                .collect(),
        };

        for (query, rank_cost, priced, order) in [
            ("", false, true, &["Daily Claude", "Daily Codex"][..]),
            ("", true, true, &["Daily Codex", "Daily Claude"][..]),
            ("", true, false, &["Daily Claude", "Daily Codex"][..]),
            ("", true, true, &["Daily Codex", "Daily Claude"][..]),
            ("daily co", false, true, &["Daily Codex"][..]),
        ] {
            let ctx = Context::default();
            let mut settings = model_settings::Settings::open(root.path(), root.path());
            settings.set_ranking(rank_cost);
            let settings = model_settings::Settings::open(root.path(), root.path());
            assert_eq!(settings.ranks_by_cost(), rank_cost);
            let report = if priced { &report } else { &without_prices };
            // Bars show the cost only when there are prices.
            assert_eq!(ranked(report, &settings).1, rank_cost && priced);
            let mut view = View::default();
            view.search.query = query.to_owned();
            let content = |ui: &mut Ui| view.show(ui, report, display, &settings);
            let (texts, _) = frame(&ctx, Vec::new(), content);
            let painted: Vec<_> = texts.iter().map(|(text, _)| text.as_str()).collect();
            let models: Vec<_> = painted
                .iter()
                .copied()
                .filter(|line| matches!(*line, "Daily Claude" | "Daily Codex"))
                .collect();
            assert_eq!(models, order, "{painted:?}");
            assert!(painted.contains(&"140"));
            // Part of the Codex tokens have no price.
            let cost = if priced { "$0.42 + ?" } else { "—" };
            assert!(painted.contains(&cost), "{painted:?}");
            assert_eq!(painted.contains(&"$0.17"), priced && order.len() == 2);
        }
    }

    #[test]
    fn usage_without_a_model_has_its_own_row_and_a_search_can_be_cleared() {
        use crate::usage::{ModelUsage, Tokens};

        let usage = |input, output| ModelUsage {
            tokens: Tokens {
                input,
                output,
                ..Tokens::default()
            },
            ..ModelUsage::default()
        };
        let priced = |usage, cost_usd| ModelUsage { cost_usd, ..usage };
        let tool = priced(usage(140, 60), 0.1 + 0.2);
        let model = priced(usage(90, 30), 0.3);
        let report = ModelReport {
            unsorted: Default::default(),
            timing: Default::default(),
            day: NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: [(Tool::Codex, tool)].into(),
            models: [(Tool::Codex, [("gpt-5.4".to_owned(), model)].into())].into(),
        };
        let root = tempfile::tempdir().unwrap();
        let settings = model_settings::Settings::open(root.path(), root.path());
        // The two sums only differ in the last digit of a float.
        assert!(tool.cost_usd > model.cost_usd);
        assert_eq!(ranked(&report, &settings).0[1].1.cost_usd, 0.0);
        let currency = currency::Settings::open(root.path()).display();
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let mut view = View::default();
        view.search.query = "sonnet".into();
        let mut draw = |events| {
            frame(&ctx, events, |ui| {
                view.show(ui, &report, currency, &settings)
            })
            .0
        };
        let has = |texts: &[(String, Rect)], text| texts.iter().any(|(shown, _)| shown == text);
        draw(Vec::new());
        let texts = draw(Vec::new());
        assert!(has(&texts, "No matching models"));
        draw(press(&texts, "Clear search"));
        let texts = draw(Vec::new());
        assert!(
            has(&texts, "Unclassified") && has(&texts, "80"),
            "{texts:?}"
        );
        draw(press(&texts, "gpt-5.4"));
        let texts = draw(Vec::new());
        assert!(has(&texts, "90") && has(&texts, "30"), "{texts:?}");
    }
}
