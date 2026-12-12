use super::{ACCENT, CLAUDE_COLOR, ChartDay, SECONDARY};
use crate::usage::{DailyModels, ModelTrends, OTHER_MODELS, Tool};
use eframe::egui::Color32;
use std::cmp::Reverse;
use std::collections::BTreeMap;

const UNAVAILABLE: &str = "Model unavailable";
const MODEL_COLORS: [Color32; 4] = [
    ACCENT,
    CLAUDE_COLOR,
    Color32::from_rgb(130, 190, 228),
    Color32::from_rgb(182, 157, 224),
];
const OTHER_COLOR: Color32 = Color32::from_rgb(89, 141, 147);

type Counts<'a> = BTreeMap<&'a str, u128>;

fn counts<'a>(day: &ChartDay, models: Option<&'a DailyModels>) -> Counts<'a> {
    let mut counts = Counts::new();
    let Some(totals) = day.tokens else {
        return counts;
    };
    for (tool, target) in [Tool::Codex, Tool::Claude].into_iter().zip(totals) {
        let target = u128::from(target);
        let rows = models.and_then(|models| models.get(&tool));
        let attributed: u128 = rows
            .into_iter()
            .flat_map(|rows| rows.values())
            .copied()
            .map(u128::from)
            .sum();
        if attributed <= target {
            for (model, tokens) in rows.into_iter().flatten() {
                *counts.entry(model).or_default() += u128::from(*tokens);
            }
        }
        // A newer scan can lead the regular history totals. Do not fit the
        // new rows into an older total by dropping or scaling a model.
        *counts.entry(UNAVAILABLE).or_default() += if attributed <= target {
            target - attributed
        } else {
            target
        };
    }
    counts.retain(|_, tokens| *tokens != 0);
    counts
}

pub(super) struct ModelChart<'a> {
    pub(super) legend: Vec<(&'a str, Color32)>,
    parts: Vec<Vec<u128>>,
    daily: Vec<Counts<'a>>,
}

impl<'a> ModelChart<'a> {
    pub(super) fn new(days: &[ChartDay], report: &'a ModelTrends) -> Self {
        let daily: Vec<_> = days
            .iter()
            .map(|day| counts(day, report.days.get(&day.date)))
            .collect();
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
            .take(MODEL_COLORS.len())
            .collect();
        let mut legend: Vec<_> = named.iter().copied().zip(MODEL_COLORS).collect();
        if totals
            .keys()
            .any(|model| *model != UNAVAILABLE && !named.contains(model))
        {
            legend.push((OTHER_MODELS, OTHER_COLOR));
        }
        if totals.contains_key(UNAVAILABLE) {
            legend.push((UNAVAILABLE, SECONDARY));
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
            legend,
            parts,
            daily,
        }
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
            tokens: Some([150, 90]),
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
            through: date,
            days: [(date, [(Tool::Codex, rows)].into())].into(),
        };
        let chart = ModelChart::new(
            &[ChartDay {
                date,
                tokens: Some([216, 0]),
            }],
            &report,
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
