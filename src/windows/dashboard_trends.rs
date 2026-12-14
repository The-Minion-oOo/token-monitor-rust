use super::appearance::Palette;
use super::{BarMode, ChartDay, ModelChart, Period, TrendBreakdown, data_card, history_date};
use crate::desktop_locale::{self, Text};
use crate::desktop_ui::compact_tokens;
use crate::usage::Tool;
use eframe::egui::{self, Ui};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Graph {
    #[default]
    Bars,
    Candles,
}

#[derive(Default)]
pub(super) struct Controls {
    pub(super) long_days: Option<u64>,
    pub(super) tools: BTreeSet<Tool>,
    pub(super) models: BTreeSet<String>,
    graph: Graph,
    tool_query: String,
    model_query: String,
}

impl Controls {
    pub(super) fn dates(&mut self, ui: &mut Ui, period: &mut Period, breakdown: TrendBreakdown) {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [(Period::Last7, "7D"), (Period::Last30, "30D")] {
                if ui
                    .selectable_label(self.long_days.is_none() && *period == value, label)
                    .clicked()
                {
                    *period = value;
                    self.long_days = None;
                }
            }
            for (days, label) in [(90, "90D"), (365, "365D")] {
                let selected = self.long_days == Some(days);
                if ui
                    .add_enabled(
                        breakdown == TrendBreakdown::Tool,
                        egui::Button::selectable(selected, label),
                    )
                    .on_disabled_hover_text("Longer ranges use retained totals by tool.")
                    .clicked()
                {
                    self.long_days = Some(days);
                }
            }
            if ui
                .selectable_label(self.long_days.is_none() && *period == Period::Week, "Week")
                .clicked()
            {
                *period = Period::Week;
                self.long_days = None;
            }
        });
    }

    pub(super) fn filters(
        &mut self,
        ui: &mut Ui,
        breakdown: &mut TrendBreakdown,
        days: &[ChartDay],
        chart: Option<&ModelChart<'_>>,
        aliases: &super::Aliases,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(breakdown, TrendBreakdown::Tool, "By tool");
            ui.selectable_value(breakdown, TrendBreakdown::Model, "By model");
            match breakdown {
                TrendBreakdown::Tool => {
                    selection(
                        ui,
                        "tools",
                        &mut self.tool_query,
                        &mut self.tools,
                        |selected| {
                            Tool::ALL
                                .into_iter()
                                .filter(|tool| {
                                    selected.contains(tool)
                                        || days.iter().any(|day| {
                                            day.tokens
                                                .is_some_and(|counts| counts[tool.index()] > 0)
                                        })
                                })
                                .map(|tool| (tool.name().to_owned(), tool))
                                .collect()
                        },
                    );
                }
                TrendBreakdown::Model => {
                    selection(
                        ui,
                        "models",
                        &mut self.model_query,
                        &mut self.models,
                        |selected| {
                            chart
                                .into_iter()
                                .flat_map(|chart| {
                                    (0..days.len()).flat_map(move |i| chart.models(i))
                                })
                                .map(|(model, _)| model.to_owned())
                                .chain(selected.iter().cloned())
                                .collect::<BTreeSet<_>>()
                                .into_iter()
                                .map(|model| {
                                    (super::model_label(aliases, &model).to_owned(), model)
                                })
                                .collect()
                        },
                    );
                }
            }
            ui.separator();
            ui.selectable_value(&mut self.graph, Graph::Bars, "Bars");
            ui.selectable_value(&mut self.graph, Graph::Candles, "K-line");
        });
    }

    pub(super) fn draw(&self, ui: &mut Ui, days: &[ChartDay], mode: BarMode<'_>) {
        let values: Vec<_> = days
            .iter()
            .enumerate()
            .map(|(i, day)| mode.day_total(i, day))
            .collect();
        match self.graph {
            Graph::Bars => super::show_history(ui, days, values.iter().all(Option::is_some), mode),
            Graph::Candles => data_card(ui, |ui| candle_chart(ui, days, &values)),
        }
        data_card(ui, |ui| ledger(ui, days, &values, mode));
    }
}

pub(super) fn filter_tools(days: &mut [ChartDay], picks: &BTreeSet<Tool>) {
    if picks.is_empty() {
        return;
    }
    for day in days {
        if let Some(counts) = &mut day.tokens {
            for (tool, total) in Tool::ALL.into_iter().zip(counts) {
                if !picks.contains(&tool) {
                    *total = 0;
                }
            }
        }
    }
}

fn selection<T: Ord>(
    ui: &mut Ui,
    label: &str,
    query: &mut String,
    picks: &mut BTreeSet<T>,
    choices: impl FnOnce(&BTreeSet<T>) -> Vec<(String, T)>,
) {
    let caption = if picks.is_empty() {
        format!("All {label}")
    } else {
        format!("{} selected", picks.len())
    };
    ui.menu_button(caption, |ui| {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(query).hint_text(format!("Search {label}")));
            if ui.button("Clear").clicked() {
                picks.clear();
                query.clear();
            }
        });
        let query = query.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .max_height(210.0)
            .show(ui, |ui| {
                for (label, value) in choices(picks) {
                    if !label.to_lowercase().contains(&query) {
                        continue;
                    }
                    let mut set = picks.contains(&value);
                    if ui.checkbox(&mut set, label).changed() {
                        if set {
                            picks.insert(value);
                        } else {
                            picks.remove(&value);
                        }
                    }
                }
            });
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Candle {
    start: usize,
    end: usize,
    open: u128,
    close: u128,
    low: u128,
    high: u128,
}

fn candles(values: &[Option<u128>], stride: usize) -> Vec<Candle> {
    let mut candles = Vec::new();
    let mut end = values.len();
    while end > 0 {
        let start = end.saturating_sub(stride);
        let mut readings = values[start..end].iter().flatten().copied();
        if let Some(open) = readings.next() {
            let (close, low, high) = readings.fold((open, open, open), |(_, low, high), count| {
                (count, low.min(count), high.max(count))
            });
            candles.push(Candle {
                start,
                end: end - 1,
                open,
                close,
                low,
                high,
            });
        }
        end = start;
    }
    candles.reverse();
    candles
}

fn candle_chart(ui: &mut Ui, days: &[ChartDay], values: &[Option<u128>]) {
    ui.heading(desktop_locale::text(ui, Text::DailyTokens));
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 196.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let plot = rect.shrink2(egui::vec2(12.0, 9.0));
    let width = plot.width().max(1.0);
    let slots = (width / 24.0).round().max(8.0);
    let stride = if days.len() <= 10 {
        2
    } else {
        (days.len() as f32 / slots).round().max(3.0) as usize
    };
    let candles = candles(values, stride);
    let scale = candles
        .iter()
        .map(|candle| candle.high)
        .max()
        .unwrap_or(1)
        .max(1);
    let paint = ui.painter_at(plot);
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let y = |value| plot.bottom() - plot.height() * value as f32 / scale as f32;
    let pitch = width / days.len().max(1) as f32;
    for candle in candles {
        let x = plot.left() + pitch * ((candle.start + candle.end + 1) as f32 * 0.5);
        let color = if candle.close >= candle.open {
            palette.accent
        } else {
            palette.claude
        };
        paint.vline(x, y(candle.high)..=y(candle.low), (1.0, color));
        let top = y(candle.open.max(candle.close));
        let bottom = y(candle.open.min(candle.close));
        let half = (pitch * stride as f32 * 0.3).max(1.0);
        paint.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x - half, top),
                egui::pos2(x + half, bottom.max(top + 2.0)),
            ),
            1.0,
            color,
        );
        let first = days[candle.start].date;
        let last = days[candle.end].date;
        let hit = egui::Rect::from_min_max(
            egui::pos2(x - half, plot.top()),
            egui::pos2(x + half, plot.bottom()),
        );
        ui.interact(
            hit,
            ui.scope_id().with(("trend-candle", first)),
            egui::Sense::hover(),
        )
        .on_hover_text(format!(
            "{} – {}\nOpen {} · High {} · Low {} · Close {}",
            history_date(language, first),
            history_date(language, last),
            language.count(candle.open),
            language.count(candle.high),
            language.count(candle.low),
            language.count(candle.close),
        ));
    }
    if let Some((first, last)) = days.first().zip(days.last()) {
        ui.small(format!(
            "{} – {}",
            history_date(language, first.date),
            history_date(language, last.date)
        ));
    }
}

fn ledger(ui: &mut Ui, days: &[ChartDay], values: &[Option<u128>], mode: BarMode<'_>) {
    ui.heading("Daily breakdown");
    let language = desktop_locale::language(ui);
    let recorded: Vec<_> = (0..days.len())
        .rev()
        .filter(|&i| values[i].is_some_and(|value| value > 0))
        .collect();
    if recorded.is_empty() {
        ui.small("No recorded usage in this range.");
        return;
    }
    let headings = match mode {
        BarMode::Tool => ["Date", "Top tool", "Tokens", "Change"],
        BarMode::Model(..) => ["Date", "Top model", "Tokens", "Change"],
    };
    ui.columns(4, |columns| {
        for (column, label) in columns.iter_mut().zip(headings) {
            column.strong(label);
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("daily-ledger")
        .max_height(220.0)
        .show_rows(
            ui,
            ui.text_style_height(&egui::TextStyle::Body),
            recorded.len(),
            |ui, rows| {
                for &i in &recorded[rows] {
                    let daily = values[i].unwrap_or(0);
                    let lead = mode.top_name(i, &days[i]).unwrap_or("—");
                    let change = previous_change(i, values)
                        .map_or_else(|| "—".to_owned(), |ratio| format!("{ratio:+.0}%"));
                    ui.columns(4, |columns| {
                        columns[0]
                            .add(egui::Label::new(history_date(language, days[i].date)).truncate());
                        columns[1]
                            .add(egui::Label::new(lead).truncate())
                            .on_hover_text(lead);
                        columns[2]
                            .label(compact_tokens(daily))
                            .on_hover_text(language.count(daily));
                        columns[3].label(change);
                    });
                }
            },
        );
}

fn previous_change(i: usize, values: &[Option<u128>]) -> Option<f64> {
    let previous = values.get(i.checked_sub(1)?)?.filter(|value| *value > 0)?;
    let current = values[i]?;
    Some((current as f64 / previous as f64 - 1.0) * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candles_end_at_newest_slot_and_ignore_unavailable_days() {
        let rows = candles(
            &[Some(7), None, Some(14), Some(3), None, Some(6), Some(8)],
            3,
        );
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0],
            Candle {
                start: 0,
                end: 0,
                open: 7,
                close: 7,
                low: 7,
                high: 7
            }
        );
        assert_eq!(
            rows[1],
            Candle {
                start: 1,
                end: 3,
                open: 14,
                close: 3,
                low: 3,
                high: 14
            }
        );
        assert_eq!(
            rows[2],
            Candle {
                start: 4,
                end: 6,
                open: 6,
                close: 8,
                low: 6,
                high: 8
            }
        );
    }

    #[test]
    fn touchups_never_compute_change_across_a_gap_or_zero() {
        let days = [Some(10), Some(20), None, Some(30), Some(0), Some(8)];
        assert_eq!(previous_change(0, &days), None);
        assert_eq!(previous_change(1, &days), Some(100.0));
        assert_eq!(previous_change(3, &days), None);
        assert_eq!(previous_change(5, &days), None);
    }
}
