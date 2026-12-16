use super::{ChartDay, appearance::Palette};
use crate::usage::{DailyModels, ModelTrends, OTHER_MODELS, Tool};
use eframe::egui::Color32;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const UNAVAILABLE: &str = "Model unavailable";
type Counts<'a> = BTreeMap<&'a str, u128>;

pub(super) fn reconcile_tool_models(
    rows: Option<&BTreeMap<String, u64>>,
    target: u128,
) -> (Option<&BTreeMap<String, u64>>, u128) {
    let attributed: u128 = rows
        .into_iter()
        .flat_map(|rows| rows.values())
        .copied()
        .map(u128::from)
        .sum();
    if attributed <= target {
        (rows, target - attributed)
    } else {
        // A scanner update can lead the daily totals. Keep the full amount
        // visible without scaling parts from a different snapshot.
        (None, target)
    }
}

fn counts<'a>(day: &ChartDay, models: Option<&'a DailyModels>) -> Counts<'a> {
    let mut counts = Counts::new();
    let Some(totals) = day.tokens else {
        return counts;
    };
    for (tool, target) in Tool::ALL.into_iter().zip(totals) {
        let target = u128::from(target);
        let (rows, remainder) =
            reconcile_tool_models(models.and_then(|models| models.get(&tool)), target);
        for (model, tokens) in rows.into_iter().flatten() {
            *counts.entry(model).or_default() += u128::from(*tokens);
        }
        *counts.entry(UNAVAILABLE).or_default() += remainder;
    }
    counts.retain(|_, tokens| *tokens != 0);
    counts
}

pub(super) struct ModelChart<'a> {
    report: Option<&'a ModelTrends>,
    pub(super) legend: Vec<(&'a str, Color32)>,
    parts: Vec<Vec<u128>>,
    daily: Vec<Counts<'a>>,
    incomplete: Vec<bool>,
}

impl<'a> ModelChart<'a> {
    pub(super) fn new(days: &[ChartDay], report: &'a ModelTrends, palette: Palette) -> Self {
        let daily: Vec<_> = days
            .iter()
            .map(|day| counts(day, report.days.get(&day.date)))
            .collect();
        Self::from_daily(daily, Some(report), palette, Vec::new())
    }

    pub(super) fn from_series(
        daily: Vec<Counts<'a>>,
        palette: Palette,
        incomplete: Vec<bool>,
    ) -> Self {
        Self::from_daily(daily, None, palette, incomplete)
    }

    pub(super) fn from_tool_series(
        daily: Vec<Counts<'a>>,
        palette: Palette,
        incomplete: Vec<bool>,
    ) -> Self {
        let labels: BTreeSet<_> = daily.iter().flat_map(|day| day.keys().copied()).collect();
        let legend: Vec<_> = labels
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let color = Tool::ALL
                    .into_iter()
                    .find(|tool| tool.name() == name)
                    .map_or_else(
                        || palette.model_colors[index % palette.model_colors.len()],
                        |tool| palette.tool_color(tool),
                    );
                (name, color)
            })
            .collect();
        let parts = daily
            .iter()
            .map(|day| {
                legend
                    .iter()
                    .map(|(name, _)| day.get(name).copied().unwrap_or_default())
                    .collect()
            })
            .collect();
        Self {
            report: None,
            legend,
            parts,
            daily,
            incomplete,
        }
    }

    pub(super) fn filtered(&self, models: &BTreeSet<String>, palette: Palette) -> Self {
        let daily = self
            .daily
            .iter()
            .map(|day| {
                day.iter()
                    .filter(|&(&name, _)| models.contains(name))
                    .map(|(&name, &tokens)| (name, tokens))
                    .collect()
            })
            .collect();
        let incomplete = self
            .daily
            .iter()
            .map(|day| day.contains_key(UNAVAILABLE) && !models.contains(UNAVAILABLE))
            .collect();
        Self::from_daily(daily, self.report, palette, incomplete)
    }

    fn from_daily(
        daily: Vec<Counts<'a>>,
        report: Option<&'a ModelTrends>,
        palette: Palette,
        incomplete: Vec<bool>,
    ) -> Self {
        let mut totals = Counts::new();
        for day in &daily {
            for (&model, &tokens) in day {
                *totals.entry(model).or_default() += tokens;
            }
        }
        let mut ranked: Vec<_> = totals
            .iter()
            .filter(|&(&model, _)| model != UNAVAILABLE && model != OTHER_MODELS)
            .map(|(&model, &tokens)| (Reverse(tokens), model))
            .collect();
        ranked.sort_unstable();
        let named: Vec<_> = ranked
            .into_iter()
            .map(|(_, name)| name)
            .take(palette.model_colors.len())
            .collect();
        let mut variants = BTreeMap::<Tool, i32>::new();
        let mut legend: Vec<_> = named
            .iter()
            .copied()
            .zip(palette.model_colors)
            .map(|(name, fallback)| {
                let source = report
                    .into_iter()
                    .flat_map(|report| report.days.values())
                    .find_map(|day| {
                        day.iter()
                            .find(|(_, models)| models.contains_key(name))
                            .map(|(tool, _)| *tool)
                    });
                let color = source.map_or(fallback, |tool| {
                    let count = variants.entry(tool).or_default();
                    let color = palette
                        .tool_color(tool)
                        .gamma_multiply(0.78_f32.powi(*count));
                    *count += 1;
                    color
                });
                (name, color)
            })
            .collect();
        if totals
            .keys()
            .any(|model| *model != UNAVAILABLE && !named.contains(model))
        {
            legend.push((OTHER_MODELS, palette.extra_model));
        }
        if totals.contains_key(UNAVAILABLE) {
            legend.push((UNAVAILABLE, palette.secondary));
        }
        let parts = daily
            .iter()
            .map(|day| {
                legend
                    .iter()
                    .map(|(model, _)| {
                        if *model == OTHER_MODELS {
                            day.iter()
                                .filter(|&(&name, _)| name != UNAVAILABLE && !named.contains(&name))
                                .map(|(_, &tokens)| tokens)
                                .sum()
                        } else {
                            day.get(model).copied().unwrap_or(0)
                        }
                    })
                    .collect()
            })
            .collect();
        Self {
            report,
            legend,
            parts,
            daily,
            incomplete,
        }
    }

    pub(super) fn incomplete_on_day(&self, day: usize) -> bool {
        self.incomplete.get(day).copied().unwrap_or(false)
    }

    pub(super) fn segments(&self, day: usize) -> impl Iterator<Item = (&str, Color32, u128)> {
        self.legend
            .iter()
            .zip(&self.parts[day])
            .filter_map(|(&(label, color), &tokens)| {
                (tokens != 0).then_some((label, color, tokens))
            })
    }

    pub(super) fn models(&self, day: usize) -> impl Iterator<Item = (&str, u128)> {
        self.daily[day]
            .iter()
            .map(|(&label, &tokens)| (label, tokens))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retained_and_out_of_sync_totals_do_not_get_model_labels() {
        let date = "2026-12-12".parse().unwrap();
        let day = ChartDay {
            date,
            tokens: Some(crate::usage::core_counts(150, 90)),
        };
        let rows = [
            (Tool::Codex, [("gpt-5.4".into(), 100)].into()),
            (Tool::Claude, [("sonnet".into(), 91)].into()),
        ]
        .into();
        assert_eq!(
            counts(&day, Some(&rows)),
            [("gpt-5.4", 100), (UNAVAILABLE, 140)].into()
        );
        assert!(counts(&ChartDay { date, tokens: None }, Some(&rows)).is_empty());
    }

    #[test]
    fn filtering_a_partially_unattributed_day_marks_a_gap() {
        let date = "2026-12-12".parse().unwrap();
        let report = ModelTrends {
            first: date,
            through: date,
            pricing: None,
            days: [(date, [(Tool::Codex, [("gpt".into(), 30)].into())].into())].into(),
            pricing_error: None,
        };
        let chart = ModelChart::new(
            &[ChartDay {
                date,
                tokens: Some(crate::usage::core_counts(40, 0)),
            }],
            &report,
            Palette::DARK,
        );
        assert!(!chart.incomplete_on_day(0));
        let filtered = chart.filtered(&["gpt".to_owned()].into(), Palette::DARK);
        assert!(filtered.incomplete_on_day(0));
        let both = chart.filtered(
            &["gpt".to_owned(), UNAVAILABLE.to_owned()].into(),
            Palette::DARK,
        );
        assert!(!both.incomplete_on_day(0));
    }

    #[test]
    fn ranks_models_and_preserves_the_total_in_each_stack() {
        let date = "2026-12-12".parse().unwrap();
        let rows = [
            ("a", 60),
            ("b", 50),
            ("c", 40),
            ("d", 30),
            ("e", 20),
            ("f", 6),
        ]
        .into_iter()
        .map(|(model, count)| (model.to_owned(), count))
        .collect();
        let report = ModelTrends {
            first: date,
            through: date,
            pricing: None,
            days: [(date, [(Tool::Codex, rows)].into())].into(),
            pricing_error: None,
        };
        let chart = ModelChart::new(
            &[ChartDay {
                date,
                tokens: Some(crate::usage::core_counts(216, 0)),
            }],
            &report,
            Palette::DARK,
        );
        let stack: Vec<_> = chart
            .segments(0)
            .map(|(model, _, tokens)| (model, tokens))
            .collect();
        assert_eq!(
            stack,
            [
                ("a", 60),
                ("b", 50),
                ("c", 40),
                ("d", 30),
                (OTHER_MODELS, 26),
                (UNAVAILABLE, 10)
            ]
        );
        assert_eq!(
            chart.models(0).find(|(model, _)| *model == "f"),
            Some(("f", 6))
        );
    }
}
