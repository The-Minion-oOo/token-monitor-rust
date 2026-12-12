use super::{
    ACCENT, BenchmarkEvent, CARD, CLAUDE_COLOR, ChartDay, SECONDARY, TEXT, emit_benchmark,
    format_tokens, saved_tokens, snapshot_totals,
};
use crate::history::{self, DailyTotal, History};
use crate::usage::Snapshot;
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Color32, RichText, Ui};

#[derive(Default)]
pub(super) struct ActivityView {
    history: Option<History>,
    selected: Option<NaiveDate>,
    today: Option<DailyTotal>,
    loading: bool,
    warning: Option<&'static str>,
    reported: bool,
}

impl ActivityView {
    pub(super) fn load(&mut self) {
        self.loading = true;
    }

    pub(super) fn update_today(&mut self, today: Option<DailyTotal>) {
        self.today = today;
        self.reported = false;
    }

    pub(super) fn fail(&mut self, error: &'static str) {
        self.loading = false;
        self.warning = Some(error);
    }

    pub(super) fn update(&mut self, history: History, warning: Option<&'static str>) {
        self.history = Some(history);
        self.warning = warning;
        self.loading = false;
        self.reported = false;
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
        benchmark: bool,
    ) {
        let first = history::activity_start(today);
        let saved = self.history.as_ref().filter(|data| data.through == today);
        let today_tokens = self
            .today
            .filter(|row| row.day == today)
            .map(|row| [row.codex, row.claude])
            .or_else(|| saved_tokens(saved, today))
            .or_else(|| snapshot.filter(|s| s.day == today).map(snapshot_totals));
        let days: Vec<_> = first
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|date| ChartDay {
                date,
                tokens: if date == today {
                    today_tokens
                } else {
                    saved_tokens(saved, date).or_else(|| saved_tokens(recent, date))
                },
            })
            .collect();
        let [current, longest] = activity_streaks(&days);
        let active = days
            .iter()
            .filter(|day| day.total().unwrap_or(0) > 0)
            .count();
        let mut selected = self
            .selected
            .filter(|day| *day >= first && *day <= today)
            .unwrap_or(today);
        egui::ScrollArea::vertical()
            .id_salt("activity-calendar")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.heading("Activity calendar");
                ui.label(
                    RichText::new(format!(
                        "{} – {}",
                        first.format("%b %-d, %Y"),
                        today.format("%b %-d, %Y")
                    ))
                    .color(SECONDARY),
                );
                ui.add_space(9.0);
                egui::Frame::new()
                    .fill(CARD)
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.columns(3, |columns| {
                            for (column, (label, value)) in columns.iter_mut().zip([
                                ("Current streak", current),
                                ("Longest streak", longest),
                                ("Active days", active),
                            ]) {
                                column.label(RichText::new(label).size(11.0).color(SECONDARY));
                                column.label(RichText::new(value.to_string()).size(20.0).strong());
                            }
                        });
                    });
                if let Some(warning) = self.warning {
                    ui.label(RichText::new(warning).color(CLAUDE_COLOR));
                }
                if self.loading {
                    ui.label(RichText::new("Checking activity…").color(SECONDARY));
                }
                ui.add_space(9.0);
                activity_grid(ui, &days, &mut selected);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Less").small().color(SECONDARY));
                    for &color in &ACTIVITY_COLORS {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
                        ui.painter().rect_filled(rect, 2.0, color);
                    }
                    ui.label(RichText::new("More").small().color(SECONDARY));
                });
                ui.add_space(8.0);
                let index = (selected - first).num_days() as usize;
                egui::Frame::new()
                    .fill(CARD)
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            RichText::new(selected.format("%A, %b %-d, %Y").to_string()).strong(),
                        );
                        if let Some([codex, claude]) = days[index].tokens {
                            ui.label(format!(
                                "{} tokens",
                                format_tokens(u128::from(codex) + u128::from(claude))
                            ));
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("Codex {}", format_tokens(codex)))
                                        .color(ACCENT),
                                );
                                ui.label(
                                    RichText::new(format!("Claude Code {}", format_tokens(claude)))
                                        .color(CLAUDE_COLOR),
                                );
                            });
                        } else {
                            ui.label(RichText::new("No recorded usage").color(SECONDARY));
                        }
                    });
            });
        self.selected = (selected != today).then_some(selected);
        if benchmark && saved.is_some() && !self.loading && self.warning.is_none() && !self.reported
        {
            self.reported = true;
            emit_benchmark(BenchmarkEvent::Activity {
                first,
                through: today,
                current,
                longest,
                active: days
                    .into_iter()
                    .filter_map(|day| {
                        let tokens = day.tokens?;
                        (tokens != [0, 0]).then_some((day.date, tokens))
                    })
                    .collect(),
            });
        }
    }
}

fn activity_streaks(days: &[ChartDay]) -> [usize; 2] {
    let (mut current, mut longest) = (0, 0);
    for day in days {
        if day.total().unwrap_or(0) > 0 {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    [current, longest]
}

const ACTIVITY_COLORS: [Color32; 5] = [
    Color32::from_rgb(43, 54, 62),
    Color32::from_rgb(36, 94, 77),
    Color32::from_rgb(41, 130, 96),
    Color32::from_rgb(66, 174, 125),
    ACCENT,
];

fn activity_grid(ui: &mut Ui, days: &[ChartDay], selected: &mut NaiveDate) {
    let lead = days[0].date.weekday().num_days_from_monday() as usize;
    let weeks = (days.len() + lead).div_ceil(7);
    let columns = weeks.div_ceil(2);
    let peak = days.iter().filter_map(ChartDay::total).max().unwrap_or(0);
    let label_width = 26.0;
    let pitch = (ui.available_width() - label_width) / columns as f32;
    let height = 14.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), (height * 7.0 + 17.0) * 2.0 + 4.0),
        egui::Sense::hover(),
    );
    for row in 0..2 {
        let y = rect.top() + row as f32 * (height * 7.0 + 21.0);
        for (weekday, name) in [(0, "Mon"), (2, "Wed"), (4, "Fri"), (6, "Sun")] {
            ui.painter().text(
                egui::pos2(rect.left(), y + 17.0 + (weekday as f32 + 0.5) * height),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(9.0),
                SECONDARY,
            );
        }
    }
    for (i, day) in days.iter().enumerate() {
        let week = (i + lead) / 7;
        let col = week % columns;
        let row = week / columns;
        let x = rect.left() + label_width + col as f32 * pitch;
        let y = rect.top() + row as f32 * (height * 7.0 + 21.0);
        if i == 0 || day.date.day() == 1 {
            ui.painter().text(
                egui::pos2(x.min(rect.right() - 23.0), y),
                egui::Align2::LEFT_TOP,
                day.date.format("%b"),
                egui::FontId::proportional(11.0),
                SECONDARY,
            );
        }
        let weekday = (i + lead) % 7;
        let cell = egui::Rect::from_min_size(
            egui::pos2(x, y + 17.0 + weekday as f32 * height),
            egui::vec2(pitch, height),
        );
        let response = ui.interact(
            cell,
            ui.scope_id().with(("activity-day", day.date)),
            egui::Sense::click(),
        );
        if response.clicked() {
            *selected = day.date;
        }
        let selected_day = *selected == day.date;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, selected_day, day.label())
        });
        let total = day.total().unwrap_or(0);
        let level = if total == 0 {
            0
        } else {
            (4 * total).div_ceil(peak) as usize
        };
        let tile = cell.shrink(1.0);
        ui.painter().rect_filled(tile, 2.0, ACTIVITY_COLORS[level]);
        if selected_day || response.hovered() || response.has_focus() {
            ui.painter()
                .rect_stroke(tile, 2.0, (1.25, TEXT), egui::StrokeKind::Inside);
        }
        response.on_hover_ui(|ui| {
            ui.label(day.label());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_streaks_break_on_missing_and_zero_days_and_end_today() {
        let first = NaiveDate::from_ymd_opt(2024, 2, 27).unwrap();
        let mut days: Vec<_> = [Some([1, 0]), Some([0, 1]), Some([2, 3]), None, Some([4, 0])]
            .into_iter()
            .zip(first.iter_days())
            .map(|(tokens, date)| ChartDay { date, tokens })
            .collect();
        assert_eq!(activity_streaks(&days), [1, 3]);
        days.push(ChartDay {
            date: days.last().unwrap().date.succ_opt().unwrap(),
            tokens: Some([0, 0]),
        });
        assert_eq!(activity_streaks(&days), [0, 3]);
        assert_eq!(activity_streaks(&[]), [0, 0]);
    }
}
