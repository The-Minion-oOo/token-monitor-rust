use super::{jump_mark, section_open, text_column};
use crate::desktop_locale::phrase;
use crate::desktop_look::{
    bold, icons,
    marks::{self, Mark},
};
use crate::desktop_ui::compact_tokens;
use crate::usage::{ModelReport, Tokens, Tool};
use crate::windows::{
    appearance::Palette,
    model_settings::{Aliases, label as model_label},
    theme::model_vendor,
};
use eframe::egui::{self, RichText, Ui};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
struct ModelRow<'a> {
    model: &'a str,
    tokens: u128,
    share: u8,
    codex_only: bool,
}

pub(in crate::windows) struct ModelTotals {
    pub(in crate::windows) tokens: u128,
    pub(in crate::windows) cost_usd: f64,
    pub(in crate::windows) unpriced: u128,
    pub(in crate::windows) parts: Tokens,
    /// The tokens that Codex reported.
    pub(in crate::windows) codex: u128,
}

impl ModelTotals {
    pub(in crate::windows) fn codex_only(&self) -> bool {
        self.tokens > 0 && self.codex == self.tokens
    }
}

pub(in crate::windows) fn combine_models(report: &ModelReport) -> BTreeMap<&str, ModelTotals> {
    let mut models = BTreeMap::new();
    for (tool, rows) in &report.models {
        for (model, usage) in rows {
            let tokens = usage.tokens.total();
            if tokens == 0 && usage.cost_usd == 0.0 {
                continue;
            }
            let combined = models.entry(model.as_str()).or_insert(ModelTotals {
                tokens: 0,
                cost_usd: 0.0,
                unpriced: 0,
                parts: Tokens::default(),
                codex: 0,
            });
            // The reports already keep every total within range.
            let _ = combined.parts.add(usage.tokens);
            combined.tokens += u128::from(tokens);
            combined.cost_usd += usage.cost_usd;
            combined.unpriced += u128::from(usage.unpriced_tokens);
            if *tool == Tool::Codex {
                combined.codex += u128::from(tokens);
            }
        }
    }
    models
}

/// The logo of the model's vendor. Codex reports some of its work under an unknown model,
/// which gets its logo when no other tool has a part in it.
pub(in crate::windows) fn model_mark(model: &str, codex_only: bool) -> Mark<'_> {
    if model == "unknown" && codex_only {
        Mark::Tool(Tool::Codex)
    } else {
        Mark::Vendor(model_vendor(model))
    }
}

fn ranked(report: &ModelReport, limit: usize) -> Vec<ModelRow<'_>> {
    let total: u128 = report.tool_totals().into_iter().sum();
    if total == 0 {
        return Vec::new();
    }
    let mut rows: Vec<_> = combine_models(report)
        .into_iter()
        .filter(|(_, row)| row.tokens > 0)
        .collect();
    rows.sort_unstable_by(|(a, left), (b, right)| {
        right.tokens.cmp(&left.tokens).then_with(|| a.cmp(b))
    });
    rows.into_iter()
        .take(limit)
        .map(|(model, row)| ModelRow {
            model,
            tokens: row.tokens,
            share: ((row.tokens * 100 + total / 2) / total).min(100) as u8,
            codex_only: row.codex_only(),
        })
        .collect()
}

pub(in crate::windows) fn show(
    ui: &mut Ui,
    report: Option<&ModelReport>,
    aliases: &Aliases,
    unavailable: &str,
    limit: usize,
) -> bool {
    let palette = Palette::workspace(ui);
    let font = egui::FontId::monospace(egui::TextStyle::Body.resolve(ui.style()).size);
    let small = egui::FontId::monospace(font.size * 10.0 / 11.0);
    let panel = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(bold(ui, "MODELS").color(ui.visuals().strong_text_color()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                jump_mark(ui, icons::MODELS, palette.secondary);
            });
        });
        let Some(report) = report else {
            ui.small(RichText::new(unavailable).color(palette.secondary));
            return;
        };
        let rows = ranked(report, limit);
        if rows.is_empty() {
            let text = phrase(ui, "No model usage in this period");
            ui.small(RichText::new(text).color(palette.secondary));
        }
        for row in rows {
            let height = (font.size + 5.0).max(16.0);
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), height),
                egui::Sense::hover(),
            );
            let center = egui::pos2(rect.left() + 5.0, rect.center().y);
            let mark = egui::Rect::from_center_size(center, egui::Vec2::splat(10.0));
            marks::paint(
                ui,
                model_mark(row.model, row.codex_only),
                mark,
                palette.text,
            );
            let right = rect.right();
            let share_left = right - font.size * 3.1;
            let count_left = share_left - font.size * 5.7;
            text_column(
                ui,
                rect,
                rect.left() + 17.0..count_left - 6.0,
                model_label(aliases, row.model),
                &font,
                palette.text,
                egui::Align::Min,
            );
            text_column(
                ui,
                rect,
                count_left..share_left - 7.0,
                &compact_tokens(row.tokens),
                &font,
                palette.text,
                egui::Align::Max,
            );
            text_column(
                ui,
                rect,
                share_left..right,
                &format!("{}%", row.share),
                &small,
                palette.secondary,
                egui::Align::Max,
            );
        }
    });
    section_open(
        ui,
        panel.response.rect,
        "home-model-rows",
        "Open model usage",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::ModelUsage;
    use chrono::NaiveDate;

    fn usage(input: u64) -> ModelUsage {
        ModelUsage {
            tokens: Tokens {
                input,
                ..Tokens::default()
            },
            ..ModelUsage::default()
        }
    }

    #[test]
    fn model_shares_use_all_tokens_and_merge_a_model_across_tools() {
        let report = ModelReport {
            day: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            tools: BTreeMap::from([(Tool::Claude, usage(200)), (Tool::Codex, usage(400))]),
            models: BTreeMap::from([
                (
                    Tool::Claude,
                    BTreeMap::from([
                        ("shared".into(), usage(140)),
                        ("zero".into(), usage(0)),
                        ("d".into(), usage(60)),
                    ]),
                ),
                (
                    Tool::Codex,
                    BTreeMap::from([
                        ("shared".into(), usage(160)),
                        ("a".into(), usage(80)),
                        ("b".into(), usage(60)),
                        ("c".into(), usage(60)),
                        ("tail".into(), usage(40)),
                    ]),
                ),
            ]),
            timing: None,
        };
        let rows = ranked(&report, 5);
        assert_eq!(
            rows.iter().map(|row| row.model).collect::<Vec<_>>(),
            ["shared", "a", "b", "c", "d"]
        );
        assert_eq!(
            rows[0],
            ModelRow {
                model: "shared",
                tokens: 300,
                share: 50,
                codex_only: false
            }
        );
        assert!(rows[1].codex_only && !rows[4].codex_only);
        assert_eq!(rows.iter().map(|row| u16::from(row.share)).sum::<u16>(), 93);
        assert_eq!(ranked(&report, 1)[0].share, 50);
        assert_eq!(ranked(&report, 50).len(), 6);
    }

    #[test]
    fn an_unknown_model_has_the_codex_logo_only_when_all_of_it_is_from_codex() {
        let codex = |claude: Option<ModelUsage>| {
            let unknown = |usage| BTreeMap::from([("unknown".to_owned(), usage)]);
            let mut models = BTreeMap::from([(Tool::Codex, unknown(usage(90)))]);
            models.extend(claude.map(|usage| (Tool::Claude, unknown(usage))));
            let report = ModelReport {
                timing: Default::default(),
                day: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                tools: BTreeMap::new(),
                models,
            };
            let only = combine_models(&report)["unknown"].codex_only();
            matches!(model_mark("unknown", only), Mark::Tool(Tool::Codex))
        };
        assert!(codex(None));
        let cost = ModelUsage {
            cost_usd: 0.1,
            ..usage(0)
        };
        assert!(codex(Some(cost)));
        assert!(!codex(Some(usage(10))));
        assert!(matches!(model_mark("gpt-5.4", true), Mark::Vendor(_)));
    }

    #[test]
    fn home_model_limit_caps_the_ranked_list_at_fifty() {
        let report = ModelReport {
            day: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            tools: BTreeMap::from([(Tool::Codex, usage((1..=55).sum()))]),
            models: BTreeMap::from([(
                Tool::Codex,
                (1..=55)
                    .map(|n| (format!("model-{n:02}"), usage(n)))
                    .collect(),
            )]),
            timing: None,
        };
        let rows = ranked(&report, 50);
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].model, "model-55");
        assert_eq!(rows[49].model, "model-06");
    }
}
