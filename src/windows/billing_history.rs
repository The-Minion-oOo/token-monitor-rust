use super::appearance::Palette;
use super::billing_calendar::first_of_month;
use super::billing_cards::money;
use super::billing_services as services;
use super::billing_summary::{Data, Key};
use super::subscriptions::{EventKind, events};
use super::{BenchmarkEvent, emit_benchmark};
use crate::desktop_locale;
use chrono::{Datelike, Months, NaiveDate};
use eframe::egui::{self, Color32, Ui};

const MIN_MONTHS: u32 = 6;
const MAX_MONTHS: u32 = 120;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Range {
    #[default]
    Six,
    Twelve,
    All,
}

impl Range {
    pub(super) fn months(self, today: NaiveDate, earliest: Option<NaiveDate>) -> u32 {
        match self {
            Self::Six => MIN_MONTHS,
            Self::Twelve => 12,
            Self::All => earliest.map_or(MIN_MONTHS, |day| {
                (distance(day, today) + 1).clamp(MIN_MONTHS as i32, MAX_MONTHS as i32) as u32
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Mode {
    #[default]
    Amortized,
    Cashflow,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Month {
    pub start: NaiveDate,
    /// What was charged, top-ups included.
    pub cashflow: f64,
    /// Each service's monthly share, in the overview's order.
    pub amortized: Vec<f64>,
    /// Plans that replaced another one this month.
    pub changes: Vec<String>,
}

impl Month {
    pub(super) fn total(&self, mode: Mode) -> f64 {
        match mode {
            Mode::Cashflow => self.cashflow,
            Mode::Amortized => self.amortized.iter().sum(),
        }
    }
}

/// The last `count` months up to today, oldest first.
pub(super) fn history(data: Data<'_>, count: u32) -> Vec<Month> {
    let (today, rates) = (data.key.today, data.key.frame.rates);
    let current = first_of_month(today);
    let earliest = NaiveDate::from_ymd_opt(1, 1, 1).expect("valid first billing month");
    let start = current
        .checked_sub_months(Months::new(count - 1))
        .unwrap_or(earliest)
        .max(earliest);
    let mut months: Vec<_> = (0..=distance(start, current) as u32)
        .map(|index| Month {
            start: start
                .checked_add_months(Months::new(index))
                .expect("month within chart range"),
            cashflow: 0.0,
            amortized: vec![0.0; data.overview.groups.len()],
            changes: Vec::new(),
        })
        .collect();
    for event in events(data.records, start, today, today) {
        let month = &mut months[distance(start, event.day) as usize];
        let paid = event.usd(data.records, rates);
        month.cashflow += paid;
        if event.kind == EventKind::TopUp {
            month.amortized[data.overview.group_of[event.record]] += paid;
        }
    }
    for (index, record) in data.records.iter().enumerate() {
        let group = data.overview.group_of[index];
        for month in &mut months {
            let last = month
                .start
                .checked_add_months(Months::new(1))
                .and_then(|next| next.pred_opt())
                .unwrap_or(today);
            // A plan that replaced another during the month stands for both.
            let plan = record.periods.iter().rev().find(|plan| {
                plan.start_date <= last.min(today)
                    && plan.stop().is_none_or(|stop| stop > month.start)
            });
            if let Some(plan) = plan {
                month.amortized[group] += plan.monthly(rates);
            }
        }
        for plan in record.periods.iter().skip(1) {
            let month = usize::try_from(distance(start, plan.start_date)).ok();
            if let Some(month) = month.and_then(|index| months.get_mut(index)) {
                let name = services::name(record);
                month.changes.push(match plan.terms.plan_name.as_str() {
                    "" => name.to_owned(),
                    plan => format!("{name} · {plan}"),
                });
            }
        }
    }
    months
}

fn distance(first: NaiveDate, later: NaiveDate) -> i32 {
    (later.year() - first.year()) * 12 + later.month() as i32 - first.month() as i32
}

#[derive(Clone, Copy)]
pub(super) enum Control {
    Range(Range),
    Mode(Mode),
}

#[derive(Default)]
pub(super) struct View {
    range: Range,
    mode: Mode,
    /// The key of the service that stands out.
    highlighted: Option<String>,
    /// The shown months, kept until something they depend on changes.
    shown: Option<(Key, u32, Vec<Month>)>,
    reported: Option<(Range, Mode, Vec<Month>)>,
}

impl View {
    pub(super) fn apply(&mut self, control: Control) {
        match control {
            Control::Range(range) => self.range = range,
            Control::Mode(mode) => {
                self.mode = mode;
                if mode == Mode::Cashflow {
                    self.highlighted = None;
                }
            }
        }
    }

    pub(super) fn draw(&mut self, ui: &mut Ui, data: Data<'_>, benchmark: bool) {
        let today = data.key.today;
        let empty = data.records.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.strong("Monthly spend history");
            if empty {
                return;
            }
            ui.separator();
            for (mode, label) in [(Mode::Amortized, "Monthly avg"), (Mode::Cashflow, "Billed")] {
                if ui.selectable_label(self.mode == mode, label).clicked() {
                    self.apply(Control::Mode(mode));
                }
            }
            ui.separator();
            for (range, label) in [
                (Range::Six, "6M"),
                (Range::Twelve, "12M"),
                (Range::All, "All"),
            ] {
                if ui.selectable_label(self.range == range, label).clicked() {
                    self.apply(Control::Range(range));
                }
            }
        });
        let count = if empty {
            12
        } else {
            self.range.months(today, data.overview.since)
        };
        let months = match self.shown.take() {
            Some((key, shown, months)) if key == *data.key && shown == count => months,
            _ => history(data, count),
        };
        let palette = Palette::workspace(ui);
        if empty {
            draw_empty(ui, &months, palette);
        } else {
            self.draw_services(ui, data, &months, palette);
        }
        if benchmark
            && self.reported.as_ref().is_none_or(|(range, mode, shown)| {
                (*range, *mode, shown) != (self.range, self.mode, &months)
            })
        {
            emit_benchmark(BenchmarkEvent::DashboardBillingHistory {
                range: self.range,
                mode: self.mode,
                months: months.clone(),
            });
            self.reported = Some((self.range, self.mode, months.clone()));
        }
        self.shown = Some((*data.key, count, months));
    }

    /// The bars, and a legend that makes one service stand out.
    fn draw_services(&mut self, ui: &mut Ui, data: Data<'_>, months: &[Month], palette: Palette) {
        let groups = &data.overview.groups;
        // Every service with a bar in the range, including one that has ended.
        let stacked: Vec<_> = (0..groups.len())
            .filter(|&index| months.iter().any(|month| month.amortized[index] > 0.0))
            .map(|index| {
                let lead = &data.records[groups[index].lead];
                (index, services::color(lead, palette))
            })
            .collect();
        let highlighted = self.highlighted.as_ref().and_then(|key| {
            stacked
                .iter()
                .map(|(index, _)| *index)
                .find(|index| groups[*index].key == *key)
        });
        draw_bars(ui, data, months, self.mode, highlighted, &stacked, palette);
        if self.mode == Mode::Cashflow {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for &(index, color) in &stacked {
                let on = highlighted == Some(index);
                let text = egui::RichText::new(&groups[index].name).color(color);
                if ui.selectable_label(on, text).clicked() {
                    self.highlighted = (!on).then(|| groups[index].key.clone());
                }
            }
        });
    }
}

fn draw_bars(
    ui: &mut Ui,
    data: Data<'_>,
    buckets: &[Month],
    mode: Mode,
    highlighted: Option<usize>,
    stacked: &[(usize, Color32)],
    palette: Palette,
) {
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 176.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(area) || buckets.is_empty() {
        return;
    }
    let language = desktop_locale::language(ui);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let money = |value| money(language, data.key.frame.rates, value);
    let peak = buckets
        .iter()
        .map(|bucket| bucket.total(mode))
        .fold(1.0_f64, f64::max);
    let painter = ui.painter_at(area);
    let axis_width = painter
        .layout_no_wrap(money(peak), font.clone(), palette.secondary)
        .size()
        .x
        + 7.0;
    let plot = egui::Rect::from_min_max(
        egui::pos2(area.left() + axis_width, area.top() + font.size * 0.75),
        egui::pos2(area.right() - 4.0, area.bottom() - month_label_band(ui)),
    );
    if !plot.is_positive() {
        return;
    }
    let ticks = 4;
    for tick in 0..=ticks {
        let fraction = tick as f32 / ticks as f32;
        let y = plot.bottom() - fraction * plot.height();
        painter.hline(
            plot.x_range(),
            y,
            egui::Stroke::new(1.0, palette.secondary.gamma_multiply(0.23)),
        );
        painter.text(
            egui::pos2(plot.left() - 5.0, y),
            egui::Align2::RIGHT_CENTER,
            money(peak * f64::from(fraction)),
            font.clone(),
            palette.secondary,
        );
    }

    draw_month_labels(ui, &painter, area, plot, buckets, palette);
    let slot = plot.width() / buckets.len() as f32;
    let width = (slot * 0.7).min(38.0);
    for (index, month) in buckets.iter().enumerate() {
        let x = plot.left() + slot * (index as f32 + 0.5);
        let bar = |bottom: &mut f32, amount: f64, color| {
            if amount > 0.0 {
                let next = (*bottom - (amount / peak) as f32 * plot.height()).max(plot.top());
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x - width / 2.0, next),
                        egui::pos2(x + width / 2.0, *bottom),
                    ),
                    1.0,
                    color,
                );
                *bottom = next;
            }
        };
        let mut bottom = plot.bottom();
        match mode {
            Mode::Cashflow => bar(&mut bottom, month.cashflow, palette.text),
            Mode::Amortized => {
                for &(index, color) in stacked {
                    let opacity = if highlighted.is_none_or(|active| active == index) {
                        1.0
                    } else {
                        0.22
                    };
                    let color = color.gamma_multiply(opacity);
                    bar(&mut bottom, month.amortized[index], color);
                }
            }
        }
        if !month.changes.is_empty() {
            let dot = egui::pos2(x, plot.bottom() + 4.0);
            painter.circle_filled(dot, 2.25, palette.accent);
        }
        let hit = egui::Rect::from_min_max(
            egui::pos2(x - slot / 2.0, plot.top()),
            egui::pos2(x + slot / 2.0, area.bottom()),
        );
        ui.interact(
            hit,
            ui.make_persistent_id(("billing-history-month", month.start)),
            egui::Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.strong(format!(
                "{} {}",
                language.short_month(month.start),
                month.start.year()
            ));
            ui.label(money(month.total(mode)));
            if mode == Mode::Amortized {
                for &(index, _) in stacked {
                    if month.amortized[index] > 0.0 {
                        let name = &data.overview.groups[index].name;
                        ui.label(format!("{name} · {}", money(month.amortized[index])));
                    }
                }
            }
            for plan in &month.changes {
                ui.small(format!("Plan change: {plan}"));
            }
        });
    }
}

fn draw_empty(ui: &mut Ui, buckets: &[Month], palette: Palette) {
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 176.0),
        egui::Sense::hover(),
    );
    let plot = egui::Rect::from_min_max(
        area.min + egui::vec2(12.0, 16.0),
        area.max - egui::vec2(12.0, month_label_band(ui)),
    );
    if !ui.is_rect_visible(area) || buckets.is_empty() || !plot.is_positive() {
        return;
    }
    let painter = ui.painter_at(area);
    for tick in 0..=4 {
        let y = plot.bottom() - plot.height() * tick as f32 / 4.0;
        painter.hline(
            plot.x_range(),
            y,
            egui::Stroke::new(1.0, palette.secondary.gamma_multiply(0.18)),
        );
    }
    let slot = plot.width() / buckets.len() as f32;
    let ratios = [
        0.22, 0.34, 0.30, 0.44, 0.38, 0.52, 0.46, 0.58, 0.52, 0.62, 0.54, 0.44,
    ];
    for (index, fraction) in ratios.into_iter().take(buckets.len()).enumerate() {
        let x = plot.left() + (index as f32 + 0.5) * slot;
        let bar = egui::Rect::from_min_max(
            egui::pos2(x - slot * 0.275, plot.bottom() - plot.height() * fraction),
            egui::pos2(x + slot * 0.275, plot.bottom()),
        );
        painter.rect_filled(bar, 3.0, palette.secondary.gamma_multiply(0.16));
    }
    draw_month_labels(ui, &painter, area, plot, buckets, palette);
}

fn draw_month_labels(
    ui: &Ui,
    painter: &egui::Painter,
    area: egui::Rect,
    plot: egui::Rect,
    buckets: &[Month],
    palette: Palette,
) {
    let language = desktop_locale::language(ui);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let slot = plot.width() / buckets.len() as f32;
    let span_years = buckets
        .first()
        .zip(buckets.last())
        .is_some_and(|(first, last)| first.start.year() != last.start.year());
    let mut occupied = Vec::new();
    for year_labels in [true, false] {
        for (index, month) in buckets.iter().enumerate() {
            let year = span_years && month.start.month() == 1;
            if year != year_labels || (!year && buckets.len() > 12 && month.start.month0() % 3 != 0)
            {
                continue;
            }
            let x = plot.left() + slot * (index as f32 + 0.5);
            let text = if year {
                month.start.year().to_string()
            } else {
                language.short_month(month.start)
            };
            let galley = painter.layout_no_wrap(text, font.clone(), palette.secondary);
            let left = x - galley.size().x / 2.0;
            let right = x + galley.size().x / 2.0;
            if left >= area.left()
                && right <= area.right()
                && occupied
                    .iter()
                    .all(|&(start, end)| right + 4.0 <= start || left >= end + 4.0)
            {
                occupied.push((left, right));
                painter.galley(
                    egui::pos2(left, plot.bottom() + 8.0),
                    galley,
                    palette.secondary,
                );
            }
        }
    }
}

fn month_label_band(ui: &Ui) -> f32 {
    (egui::TextStyle::Small.resolve(ui.style()).size + 12.0).max(27.0)
}

#[cfg(test)]
mod tests {
    use super::super::billing_summary::{Frame, Overview};
    use super::super::currency;
    use super::super::subscriptions::tests::day;
    use super::super::subscriptions::tests::{period, records, shared, top_ups};
    use super::*;
    use serde_json::json;

    #[test]
    fn all_time_range_has_six_month_minimum_and_120_month_cap() {
        let as_of = day("2028-02-15");
        assert_eq!(Range::All.months(as_of, None), 6);
        assert_eq!(Range::All.months(as_of, Some(day("2028-01-20"))), 6);
        assert_eq!(Range::All.months(as_of, Some(day("2027-06-30"))), 9);
        assert_eq!(Range::All.months(as_of, Some(day("2010-01-01"))), 120);
    }

    #[test]
    fn months_show_shares_charges_and_plan_changes() {
        let root = tempfile::tempdir().unwrap();
        let mut yearly = period("per_1", "2025-12-15", 24_000);
        yearly["interval"] = json!("year");
        let mut monthly = period("per_2", "2026-02-20", 2000);
        monthly["planName"] = json!("Plus");
        let entry = json!([{"id": "t1", "date": "2026-01-05", "amountMinor": 700,
            "creditAmountMinor": null, "creditCurrency": ""}]);
        let records = records(json!([
            shared("a", "codex", json!([yearly, monthly])),
            top_ups("b", "claude", entry),
        ]));
        let today = day("2026-02-25");
        let key = Key {
            revision: 0,
            today,
            frame: Frame {
                day: today,
                rates: currency::Settings::open(root.path()).billing_rates(),
                month: None,
                year: None,
            },
        };
        let overview = Overview::new(&records, &key);
        let data = Data {
            records: &records,
            accounts: &[],
            overview: &overview,
            key: &key,
        };
        let months = history(data, 6);
        assert_eq!(months[0].start, day("2025-09-01"));
        let shares: Vec<_> = months.iter().map(|m| m.total(Mode::Amortized)).collect();
        // February's switch counts once, as the plan it ended on.
        assert_eq!(shares, [0.0, 0.0, 0.0, 20.0, 27.0, 20.0]);
        let billed: Vec<_> = months.iter().map(|m| m.total(Mode::Cashflow)).collect();
        assert_eq!(billed, [0.0, 0.0, 0.0, 240.0, 7.0, 20.0]);
        let changes: Vec<_> = months.iter().flat_map(|m| &m.changes).collect();
        assert_eq!(changes, ["Codex · Plus"]);
        assert_eq!(months[5].changes.len(), 1);
    }
}
