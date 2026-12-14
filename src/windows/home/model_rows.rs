use super::{jump_mark, section_open, text_column, tool_mark};
use crate::desktop_ui::compact_tokens;
use crate::usage::{ModelReport, Tool};
use crate::windows::{
    appearance::Palette,
    model_settings::{Aliases, label as model_label},
};
use eframe::egui::{self, RichText, Ui};
use std::collections::BTreeMap;

const ROWS: usize = 5;

#[derive(Debug, PartialEq, Eq)]
struct ModelRow<'a> {
    model: &'a str,
    tokens: u128,
    share: u8,
    tool: Tool,
}

fn ranked(report: &ModelReport) -> Vec<ModelRow<'_>> {
    let total: u128 = report.tool_totals().into_iter().sum();
    if total == 0 {
        return Vec::new();
    }
    let mut models = BTreeMap::new();
    for (tool, rows) in &report.models {
        for (model, usage) in rows {
            let tokens = usage.tokens.total();
            if tokens == 0 {
                continue;
            }
            let (count, source, largest) = models
                .entry(model.as_str())
                .or_insert((0_u128, *tool, 0_u64));
            *count += u128::from(tokens);
            if tokens > *largest {
                *source = *tool;
                *largest = tokens;
            }
        }
    }
    let mut rows: Vec<_> = models.into_iter().collect();
    rows.sort_unstable_by(|(a, left), (b, right)| right.0.cmp(&left.0).then_with(|| a.cmp(b)));
    rows.into_iter()
        .take(ROWS)
        .map(|(model, (tokens, tool, _))| ModelRow {
            model,
            tokens,
            share: ((tokens * 100 + total / 2) / total).min(100) as u8,
            tool,
        })
        .collect()
}

pub(in crate::windows) fn show(
    ui: &mut Ui,
    report: Option<&ModelReport>,
    aliases: &Aliases,
    unavailable: &str,
) -> bool {
    let palette = Palette::workspace(ui);
    let font = egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size + 1.0);
    let panel = ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.small(RichText::new("MODELS").strong().monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                jump_mark(ui, palette.secondary);
            });
        });
        let Some(report) = report else {
            ui.small(RichText::new(unavailable).color(palette.secondary));
            return;
        };
        let rows = ranked(report);
        if rows.is_empty() {
            ui.small(RichText::new("No model usage recorded.").color(palette.secondary));
        }
        for row in rows {
            let height = (font.size + 5.0).max(16.0);
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), height),
                egui::Sense::hover(),
            );
            tool_mark(
                ui,
                egui::pos2(rect.left() + 5.0, rect.center().y),
                row.tool,
                palette.text,
            );
            let right = rect.right() - 8.0;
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
                &font,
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
    use crate::usage::{ModelUsage, Tokens};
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
        };
        let rows = ranked(&report);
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
                tool: Tool::Codex
            }
        );
        assert_eq!(rows.iter().map(|row| u16::from(row.share)).sum::<u16>(), 93);
    }
}
