use super::{
    section_open,
    usage_lines::{Line, empty, heading, percent},
};
use crate::desktop_locale::{Text, phrase, text};
use crate::desktop_look::{icons, marks::Mark};
use crate::usage::{ModelReport, Tokens, Tool};
use crate::windows::display_options::home_mark;
use crate::windows::{
    model_settings::{Aliases, label as model_label},
    theme::model_vendor,
};
use eframe::egui::Ui;
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
struct ModelRow<'a> {
    model: &'a str,
    label: &'a str,
    tokens: u128,
    share: u8,
    codex_only: bool,
}

pub(in crate::windows) struct ModelTotals<'a> {
    pub(in crate::windows) model: &'a str,
    pub(in crate::windows) tokens: u128,
    pub(in crate::windows) cost_usd: f64,
    pub(in crate::windows) unpriced: u128,
    pub(in crate::windows) parts: Tokens,
    /// The tokens that Codex reported.
    pub(in crate::windows) codex: u128,
}

impl ModelTotals<'_> {
    pub(in crate::windows) fn codex_only(&self) -> bool {
        self.tokens > 0 && self.codex == self.tokens
    }
}

pub(in crate::windows) fn combine_models<'a>(
    report: &'a ModelReport,
    aliases: &'a Aliases,
) -> BTreeMap<&'a str, ModelTotals<'a>> {
    let mut models = BTreeMap::new();
    let tools = report.models.iter().map(|(tool, rows)| (Some(*tool), rows));
    for (tool, rows) in tools.chain([(None, &report.unsorted.models)]) {
        for (model, usage) in rows {
            let tokens = usage.tokens.total();
            if tokens == 0 && usage.cost_usd == 0.0 {
                continue;
            }
            let label = model_label(aliases, model);
            let combined = models.entry(label).or_insert(ModelTotals {
                model,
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
            if tool == Some(Tool::Codex) {
                combined.codex += u128::from(tokens);
            }
        }
    }
    models
}

/// The logo of the model's vendor. Codex reports some of its work under an unknown model,
/// which gets its logo when no other tool has a part in it.
pub(in crate::windows) fn model_mark(model: &str, codex_only: bool) -> Mark<'static> {
    if model == "unknown" && codex_only {
        Mark::Tool(Tool::Codex)
    } else {
        Mark::Vendor(model_vendor(model))
    }
}

fn ranked<'a>(report: &'a ModelReport, aliases: &'a Aliases, limit: usize) -> Vec<ModelRow<'a>> {
    let total = report.total_tokens();
    if total == 0 {
        return Vec::new();
    }
    let mut rows: Vec<_> = combine_models(report, aliases)
        .into_iter()
        .filter(|(_, row)| row.tokens > 0)
        .collect();
    rows.sort_unstable_by(|(a, left), (b, right)| {
        right.tokens.cmp(&left.tokens).then_with(|| a.cmp(b))
    });
    rows.into_iter()
        .take(limit)
        .map(|(label, row)| ModelRow {
            model: row.model,
            label,
            tokens: row.tokens,
            share: percent(row.tokens, total),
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
    let panel = ui.vertical(|ui| {
        let rows = report.map(|report| ranked(report, aliases, limit));
        let none = rows.as_ref().is_some_and(Vec::is_empty);
        let none = none.then(|| phrase(ui, "No model usage in this period"));
        heading(ui, text(ui, Text::Models), none, icons::MODELS);
        let Some(rows) = rows else {
            return empty(ui, unavailable);
        };
        if none.is_some() {
            crate::windows::ghosts::home_usage(ui);
        }
        for row in rows {
            let line = Line {
                name: row.label,
                badge: None,
                tokens: Some(row.tokens),
                share: Some(Some(row.share)),
                quiet: false,
            };
            let mark = model_mark(row.model, row.codex_only);
            let color = crate::windows::Palette::workspace(ui).model_color(row.model);
            line.show(ui, |ui, center, ink| {
                home_mark(ui, mark, center, ink, color)
            });
        }
    });
    let label = phrase(ui, "Open model usage");
    section_open(ui, panel.response.rect, "home-model-rows", label)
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
            unsorted: Default::default(),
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
        let aliases = Aliases::new();
        let rows = ranked(&report, &aliases, 5);
        assert_eq!(
            rows.iter().map(|row| row.model).collect::<Vec<_>>(),
            ["shared", "a", "b", "c", "d"]
        );
        assert_eq!(
            rows[0],
            ModelRow {
                model: "shared",
                label: "shared",
                tokens: 300,
                share: 50,
                codex_only: false
            }
        );
        assert!(rows[1].codex_only && !rows[4].codex_only);
        assert_eq!(rows.iter().map(|row| u16::from(row.share)).sum::<u16>(), 93);
        assert_eq!(ranked(&report, &aliases, 1)[0].share, 50);
        assert_eq!(ranked(&report, &aliases, 50).len(), 6);

        let grouped = Aliases::from([
            ("shared".into(), "Daily".into()),
            ("a".into(), "Daily".into()),
        ]);
        let rows = ranked(&report, &grouped, 50);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].label, "Daily");
        assert_eq!(rows[0].tokens, 380);
        assert_eq!(rows[0].share, 63);
        assert_eq!(report.models[&Tool::Codex]["a"].tokens.input, 80);
    }

    #[test]
    fn an_unknown_model_has_the_codex_logo_only_when_all_of_it_is_from_codex() {
        let codex = |claude: Option<ModelUsage>| {
            let unknown = |usage| BTreeMap::from([("unknown".to_owned(), usage)]);
            let mut models = BTreeMap::from([(Tool::Codex, unknown(usage(90)))]);
            models.extend(claude.map(|usage| (Tool::Claude, unknown(usage))));
            let report = ModelReport {
                unsorted: Default::default(),
                timing: Default::default(),
                day: NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
                tools: BTreeMap::new(),
                models,
            };
            let only = combine_models(&report, &Aliases::new())["unknown"].codex_only();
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
            unsorted: Default::default(),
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
        let aliases = Aliases::new();
        let rows = ranked(&report, &aliases, 50);
        assert_eq!(rows.len(), 50);
        assert_eq!(rows[0].model, "model-55");
        assert_eq!(rows[49].model, "model-06");
    }
}
