use super::activity_home::HomeActivity;
use super::all_devices::AllDevices;
use super::appearance::{Palette, TextSize, muted};
use super::dashboard_trends::ExtendedRange;
use super::{BenchmarkEvent, ChartDay, data_card, emit_benchmark, saved_tokens, snapshot_totals};
use crate::desktop_locale::{self, Language, Text, phrase};
use crate::history::{self, DailyTotal, History};
use crate::usage::{ActivityReport, Snapshot, Tool};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, RichText, Ui};

#[derive(Default)]
pub(super) struct ActivityView {
    history: Option<History>,
    retained_active_dates: Option<Box<[NaiveDate]>>,
    pub(super) selected: Option<NaiveDate>,
    today: Option<DailyTotal>,
    loading: bool,
    warning: Option<&'static str>,
    reported: bool,
}

impl ActivityView {
    pub(super) fn retained_history(&self, today: NaiveDate) -> Option<&History> {
        self.history
            .as_ref()
            .filter(|history| history.through == today)
    }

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

    pub(super) fn update(&mut self, report: ActivityReport) {
        self.history = Some(report.history);
        self.retained_active_dates = report.retained_active_dates;
        self.warning = report.warning;
        self.loading = false;
        self.reported = false;
    }

    fn days(
        &self,
        first: NaiveDate,
        today: NaiveDate,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
    ) -> (bool, Vec<ChartDay>) {
        let saved = self.history.as_ref().filter(|data| data.through == today);
        let today_tokens = self
            .today
            .filter(|row| row.day == today)
            .map(|row| row.tokens)
            .or_else(|| saved_tokens(saved, today))
            .or_else(|| snapshot.filter(|s| s.day == today).map(snapshot_totals));
        let days: Vec<_> = first
            .iter_days()
            .take_while(|day| *day <= today)
            .map(|date| ChartDay {
                other_tokens: 0,
                date,
                tokens: if date == today {
                    today_tokens
                } else {
                    saved_tokens(saved, date).or_else(|| saved_tokens(recent, date))
                },
            })
            .collect();
        (saved.is_some(), days)
    }

    pub(super) fn trend_status(&self, today: NaiveDate) -> Option<&'static str> {
        if let Some(warning) = self.warning {
            Some(warning)
        } else if self.loading
            || self
                .history
                .as_ref()
                .is_none_or(|history| history.through != today)
        {
            Some("Checking retained activity…")
        } else {
            None
        }
    }

    pub(super) fn dashboard_days(
        &self,
        today: NaiveDate,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
    ) -> Vec<ChartDay> {
        self.days(
            crate::calendar::activity_scan_start(today),
            today,
            recent,
            snapshot,
        )
        .1
    }

    pub(super) fn trend_days(
        &self,
        today: NaiveDate,
        range: ExtendedRange,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
    ) -> Vec<ChartDay> {
        let first = today
            .checked_sub_days(chrono::Days::new(range.days() - 1))
            .unwrap_or(NaiveDate::MIN);
        let (_, mut days) = self.days(first, today, recent, snapshot);
        if range == ExtendedRange::All {
            let first = days
                .iter()
                .position(|day| day.total().is_some_and(|tokens| tokens > 0))
                .unwrap_or(days.len());
            days.drain(..first);
        }
        days
    }

    pub(super) fn home(
        &self,
        today: NaiveDate,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
        lifetime_dates: Option<&[NaiveDate]>,
        others: Option<&AllDevices>,
    ) -> HomeActivity {
        let (ready, mut days) = self.days(
            crate::calendar::activity_scan_start(today),
            today,
            recent,
            snapshot,
        );
        let ready = ready && !self.loading && self.warning.is_none();
        let lifetime_days = lifetime_dates
            .zip(self.retained_active_dates.as_deref().filter(|_| ready))
            .map(|(live, retained)| {
                let retained_today = days
                    .last()
                    .is_some_and(|day| day.date == today && day.total().is_some_and(|n| n > 0))
                    && live.binary_search(&today).is_err();
                let known = |day: &NaiveDate| {
                    live.binary_search(day).is_ok()
                        || (*day < today && retained.contains(day))
                        || (*day == today && retained_today)
                };
                let others = others.into_iter().flat_map(AllDevices::dates);
                live.len()
                    + usize::from(retained_today)
                    + others.filter(|day| !known(day)).count()
                    + retained
                        .iter()
                        .filter(|day| **day < today && live.binary_search(day).is_err())
                        .count()
            });
        if let Some(others) = others {
            others.add_days(&mut days);
        }
        HomeActivity::new(days, ready, self.loading, self.warning, lifetime_days)
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        recent: Option<&History>,
        snapshot: Option<&Snapshot>,
        text_size: TextSize,
        benchmark: bool,
    ) {
        let palette = Palette::workspace(ui);
        let scale = text_size.factor();
        let (first, mut selected) = calendar_range(today, self.selected);
        let (saved, days) = self.days(first, today, recent, snapshot);
        let [current, longest] = activity_streaks(&days);
        let active = days
            .iter()
            .filter(|day| day.total().unwrap_or(0) > 0)
            .count();
        ui.heading(phrase(ui, "Activity calendar"));
        let [from, to] = [first, today].map(|day| match desktop_locale::language(ui) {
            Language::English => day.format("%b %-d, %Y").to_string(),
            language => language.date(day),
        });
        ui.label(RichText::new(format!("{from} – {to}")).color(muted(ui)));
        ui.add_space(9.0);
        data_card(ui, |ui| {
            ui.columns(3, |columns| {
                for (column, (label, value)) in columns.iter_mut().zip([
                    ("Current streak", current),
                    ("Longest streak", longest),
                    ("Active days", active),
                ]) {
                    let label = phrase(column, label);
                    column.label(
                        RichText::new(label)
                            .size(11.0 * scale)
                            .color(palette.secondary),
                    );
                    column.label(RichText::new(value.to_string()).size(20.0 * scale).strong());
                }
            });
        });
        // The archive withholds its active dates while a day in range is unreadable.
        let incomplete = (saved && self.retained_active_dates.is_none())
            .then_some("Some saved days could not be read. Older counts may be incomplete.");
        if let Some(warning) = self.warning.or(incomplete) {
            ui.label(RichText::new(phrase(ui, warning)).color(palette.warning));
        }
        if self.loading {
            ui.label(RichText::new(phrase(ui, "Checking activity…")).color(muted(ui)));
        }
        ui.add_space(9.0);
        activity_grid(ui, &days, &mut selected, scale);
        ui.horizontal(|ui| {
            ui.label(RichText::new(phrase(ui, "Less")).small().color(muted(ui)));
            for color in (0..5).map(|level| palette.activity(level)) {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 2.0, color);
            }
            ui.label(RichText::new(phrase(ui, "More")).small().color(muted(ui)));
        });
        ui.add_space(8.0);
        let index = (selected - first).num_days() as usize;
        let language = desktop_locale::language(ui);
        data_card(ui, |ui| {
            let date = if language == Language::English {
                selected.format("%A, %b %-d, %Y").to_string()
            } else {
                language.date(selected)
            };
            ui.label(RichText::new(date).strong());
            if let Some(tokens) = days[index].tokens {
                ui.label(format!(
                    "{} {}",
                    language.count(tokens.into_iter().map(u128::from).sum::<u128>()),
                    language.text(Text::Tokens),
                ));
                ui.horizontal_wrapped(|ui| {
                    for (tool, count) in Tool::ALL.into_iter().zip(tokens) {
                        if tool.is_core() || count > 0 {
                            ui.label(
                                RichText::new(format!("{} {}", tool.name(), language.count(count)))
                                    .color(palette.tool_color(tool)),
                            );
                        }
                    }
                });
            } else {
                ui.label(RichText::new(phrase(ui, "No recorded usage")).color(muted(ui)));
            }
        });
        self.selected = (selected != today).then_some(selected);
        if benchmark && saved && !self.loading && self.warning.is_none() && !self.reported {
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
                        (tokens.iter().any(|&count| count > 0))
                            .then_some((day.date, [tokens[0], tokens[1]]))
                    })
                    .collect(),
            });
        }
    }
}

fn calendar_range(today: NaiveDate, selected: Option<NaiveDate>) -> (NaiveDate, NaiveDate) {
    let selected = selected
        .filter(|day| *day >= crate::calendar::activity_scan_start(today) && *day <= today)
        .unwrap_or(today);
    // A leading day in Home's first week can fall just outside the regular
    // calendar range. Keep it visible when Home opens that date.
    (history::activity_start(today).min(selected), selected)
}

pub(super) fn activity_streaks(days: &[ChartDay]) -> [usize; 2] {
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

fn activity_grid(ui: &mut Ui, days: &[ChartDay], selected: &mut NaiveDate, scale: f32) {
    let palette = Palette::workspace(ui);
    let lead = days[0].date.weekday().num_days_from_monday() as usize;
    let weeks = (days.len() + lead).div_ceil(7);
    let peak = days.iter().filter_map(ChartDay::total).max().unwrap_or(0);
    let label_width = 26.0 * scale;
    let height = 14.0 * scale;
    let available = (ui.available_width() - label_width).max(1.0);
    let rows = if available >= height * weeks as f32 {
        1
    } else {
        2
    };
    let columns = weeks.div_ceil(rows);
    let pitch = (available / columns as f32).min(height);
    let header_height = 17.0 * scale;
    let row_height = height * 7.0 + header_height;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), (row_height + 4.0) * rows as f32 - 4.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let language = desktop_locale::language(ui);
    let grid_left = rect.left() + label_width;
    for row in 0..rows {
        let y = rect.top() + row as f32 * (row_height + 4.0);
        let first = (row * columns * 7).saturating_sub(lead).min(days.len());
        let end = ((row + 1) * columns * 7)
            .saturating_sub(lead)
            .min(days.len());
        let row_days = &days[first..end];
        let boundaries = row_days
            .iter()
            .enumerate()
            .filter(|(_, day)| day.date.day() == 1);
        let opening = row_days.first().filter(|day| day.date.day() != 1);
        let mut occupied = Vec::new();
        // Keep actual month boundaries ahead of the partial month at a row's start.
        for (offset, day) in boundaries.chain(opening.map(|day| (0, day))) {
            let galley = ui.painter().layout_no_wrap(
                language.short_month(day.date),
                egui::FontId::proportional(11.0 * scale),
                palette.secondary,
            );
            let width = galley.size().x;
            let col = (first + offset + lead) / 7 % columns;
            let x = (grid_left + col as f32 * pitch).min(rect.right() - width);
            let right = x + width;
            let gap = 3.0 * scale;
            if x >= grid_left
                && occupied
                    .iter()
                    .all(|&(start, end)| right + gap <= start || x >= end + gap)
            {
                ui.painter()
                    .galley(egui::pos2(x, y), galley, palette.secondary);
                occupied.push((x, right));
            }
        }
        let names = phrase(ui, "Mon Tue Wed Thu Fri Sat Sun").split(' ');
        for (weekday, name) in names.enumerate().step_by(2) {
            ui.painter().text(
                egui::pos2(
                    rect.left(),
                    y + header_height + (weekday as f32 + 0.5) * height,
                ),
                egui::Align2::LEFT_CENTER,
                name,
                egui::FontId::proportional(9.0 * scale),
                palette.secondary,
            );
        }
    }
    for (i, day) in days.iter().enumerate() {
        let week = (i + lead) / 7;
        let col = week % columns;
        let row = week / columns;
        let x = grid_left + col as f32 * pitch;
        let y = rect.top() + row as f32 * (row_height + 4.0);
        let weekday = (i + lead) % 7;
        let cell = egui::Rect::from_min_size(
            egui::pos2(x, y + header_height + weekday as f32 * height),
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
            egui::WidgetInfo::selected(egui::Role::Button, true, selected_day, day.label(language))
        });
        let total = day.total().unwrap_or(0);
        let level = if total == 0 {
            0
        } else {
            (4 * total).div_ceil(peak) as usize
        };
        let tile = cell.shrink(1.0);
        ui.painter().rect_filled(tile, 2.0, palette.activity(level));
        if selected_day || response.hovered() || response.has_focus() {
            ui.painter()
                .rect_stroke(tile, 2.0, (1.25, palette.text), egui::StrokeKind::Inside);
        }
        response.on_hover_ui(|ui| {
            ui.label(day.label(language));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_calendar_keeps_the_month_boundaries_without_overlapping_labels() {
        let (first, today) = calendar_range(NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(), None);
        let days: Vec<_> = (0..370)
            .map(|offset| ChartDay {
                other_tokens: 0,
                date: first + chrono::Days::new(offset),
                tokens: None,
            })
            .collect();
        let viewport_scale = 2.0;
        // 330 physical pixels wide at 200% effective scaling.
        let viewport =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(330.0, 580.0) / viewport_scale);
        for (language, text_size) in [
            (Language::English, TextSize::Standard),
            (Language::Portuguese, TextSize::Largest),
        ] {
            let ctx = egui::Context::default();
            let profile = tempfile::tempdir().unwrap();
            let mut locale = desktop_locale::Settings::open(profile.path(), &ctx, true);
            assert!(locale.choose(language, &ctx));
            let mut input = egui::RawInput {
                screen_rect: Some(viewport),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(viewport_scale);
            let mut selected = today;
            let scale = text_size.factor();
            let mut output = ctx.run_ui(input, |ui| activity_grid(ui, &days, &mut selected, scale));
            let months: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.job.sections[0].format.font_id.size == 11.0 * scale =>
                    {
                        Some((text.galley.text(), text.visual_bounding_rect()))
                    }
                    _ => None,
                })
                .collect();
            for month in [1, 7] {
                let date = NaiveDate::from_ymd_opt(today.year(), month, 1).unwrap();
                let boundary = language.short_month(date);
                assert!(months.iter().any(|(name, _)| *name == boundary));
            }
            for (index, (name, bounds)) in months.iter().enumerate() {
                assert!(
                    viewport.contains_rect(*bounds),
                    "{name} goes outside the grid"
                );
                for (other, other_bounds) in &months[index + 1..] {
                    assert!(!bounds.intersects(*other_bounds), "{name} overlaps {other}");
                }
            }
            output.textures_delta.clear();
        }
    }

    #[test]
    fn home_counts_verified_retained_and_live_dates_once_and_falls_back() {
        use crate::windows::home::ActiveDaysRange::{AllTime, Last12Months};
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let retained = today - chrono::Days::new(390);
        let older_live = today - chrono::Days::new(500);
        let row = DailyTotal::new(today, crate::usage::core_counts(100, 0));
        let days = [ChartDay {
            other_tokens: 0,
            date: today,
            tokens: Some(row.tokens),
        }];
        let history = History {
            untracked: Default::default(),
            through: today,
            days: vec![row].into(),
        };
        let mut view = ActivityView::default();
        view.update(ActivityReport {
            history: history.clone(),
            warning: None,
            retained_active_dates: Some(Box::new([retained, today])),
        });
        let live = [older_live, today];
        let current = view.home(today, None, None, Some(&live), None);
        assert_eq!(current.count(&days, AllTime), Some((AllTime, 3)));
        assert_eq!(current.count(&days, Last12Months), Some((Last12Months, 1)));
        let unverified = view.home(today, None, None, None, None);
        assert_eq!(unverified.count(&days, AllTime), Some((Last12Months, 1)));
        let removed_live = view.home(today, None, None, Some(&[older_live]), None);
        assert_eq!(removed_live.count(&days, AllTime), Some((AllTime, 3)));
        view.update_today(Some(DailyTotal::new(
            today,
            crate::usage::core_counts(0, 0),
        )));
        let removed_today = view.home(today, None, None, Some(&[older_live]), None);
        assert_eq!(removed_today.count(&days, AllTime), Some((AllTime, 2)));
        let stale = view.home(today.succ_opt().unwrap(), None, None, None, None);
        assert_eq!(stale.count(&days, AllTime), None);
        view.update(ActivityReport {
            history: history.clone(),
            warning: None,
            retained_active_dates: None,
        });
        assert_eq!(
            view.home(today, None, None, Some(&live), None)
                .count(&days, AllTime),
            Some((Last12Months, 1))
        );
        view.update(ActivityReport {
            history,
            warning: Some("Some retained activity days could not be read."),
            retained_active_dates: None,
        });
        assert_eq!(
            view.home(today, None, None, Some(&live), None)
                .count(&days, AllTime),
            None
        );
    }

    #[test]
    fn all_trend_history_starts_at_first_record_inside_the_370_day_window() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        let leap_day = today.pred_opt().unwrap();
        let excluded = crate::calendar::activity_start(today).pred_opt().unwrap();
        let mut view = ActivityView::default();
        view.update(ActivityReport {
            history: History {
                untracked: Default::default(),
                through: today,
                days: vec![
                    DailyTotal::new(excluded, crate::usage::core_counts(900, 0)),
                    DailyTotal::new(leap_day, crate::usage::core_counts(140, 210)),
                ]
                .into(),
            },
            warning: None,
            retained_active_dates: None,
        });
        let all = view.trend_days(today, ExtendedRange::All, None, None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].date, leap_day);
        assert_eq!(all[0].total(), Some(350));
        assert_eq!(all[1].date, today);
        assert_eq!(all[1].total(), None);
        let year = view.trend_days(today, ExtendedRange::Last365, None, None);
        assert_eq!(year.len(), 365);
        assert_eq!(
            year.into_iter().filter_map(|day| day.total()).sum::<u128>(),
            350
        );
        assert!(
            ActivityView::default()
                .trend_days(today, ExtendedRange::All, None, None)
                .is_empty()
        );
    }

    #[test]
    fn calendar_opens_the_leading_home_day_outside_its_regular_range() {
        let today = NaiveDate::from_ymd_opt(2024, 8, 31).unwrap();
        let leading_day = NaiveDate::from_ymd_opt(2023, 8, 27).unwrap();
        let regular_start = history::activity_start(today);
        assert!(leading_day < regular_start);
        assert_eq!(calendar_range(today, None), (regular_start, today));
        assert_eq!(
            calendar_range(today, Some(leading_day)),
            (leading_day, leading_day)
        );
        assert_eq!(
            calendar_range(today, leading_day.pred_opt()),
            (regular_start, today),
        );
    }

    #[test]
    fn activity_streaks_break_on_missing_and_zero_days_and_end_today() {
        let first = NaiveDate::from_ymd_opt(2024, 2, 27).unwrap();
        let mut days: Vec<_> = [
            Some(crate::usage::core_counts(1, 0)),
            Some(crate::usage::core_counts(0, 1)),
            Some(crate::usage::core_counts(2, 3)),
            None,
            Some(crate::usage::core_counts(4, 0)),
        ]
        .into_iter()
        .zip(first.iter_days())
        .map(|(tokens, date)| ChartDay {
            date,
            tokens,
            other_tokens: 0,
        })
        .collect();
        assert_eq!(activity_streaks(&days), [1, 3]);
        days.push(ChartDay {
            other_tokens: 0,
            date: days.last().unwrap().date.succ_opt().unwrap(),
            tokens: Some([0; Tool::ALL.len()]),
        });
        assert_eq!(activity_streaks(&days), [0, 3]);
        assert_eq!(activity_streaks(&[]), [0, 0]);
    }
}
