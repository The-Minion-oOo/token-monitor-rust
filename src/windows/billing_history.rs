use super::appearance::Palette;
use super::billing_calendar::first_of_month;
use super::billing_cards::money;
use super::billing_services as services;
use super::billing_summary::{Data, Key};
use super::subscriptions::{EventKind, events};
use super::{BenchmarkEvent, dashboard_drawer as drawer, emit_benchmark, limit_settings};
use crate::desktop_locale::{self, fill, phrase};
use crate::desktop_look::{Look, bold, font, rows, scaled};
use chrono::{Datelike, Months, NaiveDate};
use eframe::egui::{self, Align2, Color32, Rect, RichText, Sense, Ui, pos2, vec2};

const MIN_MONTHS: u32 = 6;
const MAX_MONTHS: u32 = 120;
const HEIGHT: f32 = 312.0;
/// The height of a line of the legend.
const LINE: f32 = 20.0;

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
    // Top-ups count in the month they are dated in, even ahead of today. Plans count once charged.
    let end = current
        .checked_add_months(Months::new(1))
        .and_then(|next| next.pred_opt())
        .unwrap_or(today);
    for event in events(data.records, start, end, today) {
        if event.kind != EventKind::TopUp && event.day > today {
            continue;
        }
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
            let plan = record.plans().iter().rev().find(|plan| {
                plan.start_date <= last.min(today)
                    && plan.stop().is_none_or(|stop| stop > month.start)
            });
            if let Some(plan) = plan {
                month.amortized[group] += plan.monthly(rates);
            }
        }
        for plan in record.plans().iter().skip(1) {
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
        rows::strip_row(ui, 11.0, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let title = RichText::new(phrase(ui, "Monthly spend history")).size(scaled(ui, 11.0));
            ui.label(title.color(Look::of(ui).muted));
            if empty {
                return;
            }
            let modes = [(Mode::Amortized, "Monthly avg"), (Mode::Cashflow, "Billed")];
            let modes = modes.map(|(mode, name)| (mode, phrase(ui, name)));
            let months = |count: u32| fill(ui, "{count}M", &[("count", &count)]);
            let (six, twelve) = (months(MIN_MONTHS), months(12));
            let ranges = [
                (Range::Six, six.as_str()),
                (Range::Twelve, &twelve),
                (Range::All, phrase(ui, "All")),
            ];
            let widths = [
                rows::segments_width(ui, 11.0, modes.iter().map(|(_, name)| *name)),
                rows::segments_width(ui, 11.0, ranges.iter().map(|(_, name)| *name)),
            ];
            rows::push_right(ui, widths[0] + 8.0 + widths[1]);
            let (mut mode, mut range) = (self.mode, self.range);
            if rows::segments(ui, 11.0, &mut mode, &modes) {
                self.apply(Control::Mode(mode));
            }
            if rows::segments(ui, 11.0, &mut range, &ranges) {
                self.apply(Control::Range(range));
            }
        });
        ui.add_space(12.0);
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
            draw_empty(ui, &months);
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
        // The service that costs the most in the range is at the bottom.
        let mut bars = stacked.clone();
        bars.sort_by(|(a, _), (b, _)| {
            let total = |index: usize| {
                months
                    .iter()
                    .map(|month| month.amortized[index])
                    .sum::<f64>()
            };
            total(*b)
                .total_cmp(&total(*a))
                .then_with(|| groups[*a].key.cmp(&groups[*b].key))
        });
        draw_bars(ui, data, months, self.mode, highlighted, &bars);
        ui.add_space(12.0);
        if self.mode == Mode::Cashflow {
            // As tall as one line of the legend, so the page stays where it is.
            ui.add_space(LINE);
            return;
        }
        if let Some(index) = legend(ui, data, &stacked, highlighted) {
            let on = highlighted == Some(index);
            self.highlighted = (!on).then(|| groups[index].key.clone());
        }
    }
}

/// The services in columns that share the free width. Returns the pressed one.
fn legend(
    ui: &mut Ui,
    data: Data<'_>,
    stacked: &[(usize, Color32)],
    highlighted: Option<usize>,
) -> Option<usize> {
    const GAP: egui::Vec2 = vec2(8.0, 3.0);
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let width = ui.available_width();
    let steps = [200.0, 320.0, 440.0, 560.0, 680.0];
    let columns = 1 + steps.iter().filter(|&&step| width >= step).count();
    let small = font(ui, 10.5);
    let names: Vec<_> = stacked
        .iter()
        .map(|&(index, _)| {
            let name = services::shown(language, &data.records[data.overview.groups[index].lead]);
            let text = ui.painter();
            (
                name,
                text.layout_no_wrap(name.to_owned(), small.clone(), look.muted),
            )
        })
        .collect();
    let mut widths = vec![0.0_f32; columns];
    for (place, (_, name)) in names.iter().enumerate() {
        let column = &mut widths[place % columns];
        *column = column.max(name.size().x + 27.0);
    }
    let spare = width - widths.iter().sum::<f32>() - GAP.x * (columns - 1) as f32;
    let rows = stacked.len().div_ceil(columns) as f32;
    let size = vec2(width, rows * (LINE + GAP.y) - GAP.y);
    let (_, area) = ui.allocate_space(size);
    let mut pressed = None;
    let mut left = area.left();
    for (place, (&(index, color), (name, _))) in stacked.iter().zip(&names).enumerate() {
        let column = place % columns;
        if column == 0 {
            left = area.left();
        }
        let item = (widths[column] + spare / columns as f32).max(27.0);
        let top = area.top() + (place / columns) as f32 * (LINE + GAP.y);
        let rect = Rect::from_min_size(pos2(left, top), vec2(item, LINE));
        left += item + GAP.x;
        let on = highlighted == Some(index);
        let id =
            ui.make_persistent_id(("billing-history-service", &data.overview.groups[index].key));
        let response = ui.interact(rect, id, Sense::click());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, *name));
        drawer::row_background(ui, &response, 6.0);
        if on {
            ui.painter().rect_filled(rect, 6, look.overlay(0.1));
        }
        let mark = Rect::from_center_size(rect.left_center() + vec2(11.0, 0.0), vec2(10.0, 10.0));
        ui.painter().rect_filled(mark, 3, services::fill(ui, color));
        let at = rect.left_center() + vec2(21.0, 0.0);
        let room = item - 27.0;
        drawer::text(
            ui,
            at,
            Align2::LEFT_CENTER,
            name,
            small.clone(),
            look.muted,
            room,
        );
        if response.clicked() {
            pressed = Some(index);
        }
    }
    pressed
}

/// The part of the chart that holds the bars.
fn plot(area: Rect) -> Rect {
    let margin = egui::Margin {
        left: 64,
        right: 4,
        top: 12,
        bottom: 30,
    };
    area - margin
}

/// How much of a month's space its bar takes.
fn bar_share(months: usize) -> f32 {
    match months {
        0..=6 => 0.45,
        7..=12 => 0.55,
        _ => 0.7,
    }
}

fn draw_bars(
    ui: &mut Ui,
    data: Data<'_>,
    buckets: &[Month],
    mode: Mode,
    highlighted: Option<usize>,
    stacked: &[(usize, Color32)],
) {
    let size = vec2(ui.available_width(), HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(area) || buckets.is_empty() {
        return;
    }
    let language = desktop_locale::language(ui);
    let look = Look::of(ui);
    let money = |value| money(language, data.key.frame.rates, value);
    let peak = buckets
        .iter()
        .map(|bucket| bucket.total(mode))
        .fold(1.0_f64, f64::max);
    let painter = ui.painter_at(area);
    let plot = plot(area);
    if !plot.is_positive() {
        return;
    }
    let (small, quiet) = (font(ui, 10.0), look.text.gamma_multiply(0.56));
    for tick in 0..=4 {
        let fraction = tick as f32 / 4.0;
        let y = plot.bottom() - fraction * plot.height();
        let line = look.line(if tick == 0 { 0.28 } else { 0.08 });
        painter.hline(plot.x_range(), y, (1.0, line));
        let value = money(peak * f64::from(fraction));
        let at = pos2(plot.left() - 8.0, y);
        painter.text(at, Align2::RIGHT_CENTER, value, small.clone(), quiet);
    }

    draw_month_labels(ui, &painter, area, plot, buckets);
    let slot = plot.width() / buckets.len() as f32;
    let width = slot * bar_share(buckets.len());
    for (index, month) in buckets.iter().enumerate() {
        let x = plot.left() + slot * (index as f32 + 0.5);
        let top = (month.total(mode) / peak) as f32 * plot.height();
        let top = (plot.bottom() - top).max(plot.top());
        let bar = |bottom: &mut f32, amount: f64, color| {
            if amount > 0.0 {
                let next = (*bottom - (amount / peak) as f32 * plot.height()).max(plot.top());
                // The highest part has round corners.
                let corner = if next < top + 0.5 { 3 } else { 0 };
                let part =
                    Rect::from_min_max(pos2(x - width / 2.0, next), pos2(x + width / 2.0, *bottom));
                let corners = egui::CornerRadius {
                    nw: corner,
                    ne: corner,
                    ..Default::default()
                };
                painter.rect_filled(part, corners, color);
                *bottom = next;
            }
        };
        let mut bottom = plot.bottom();
        match mode {
            Mode::Cashflow => bar(&mut bottom, month.cashflow, look.overlay(0.55)),
            Mode::Amortized => {
                for &(index, color) in stacked {
                    let opacity = if highlighted.is_none_or(|active| active == index) {
                        1.0
                    } else {
                        0.22
                    };
                    let color = services::fill(ui, color).gamma_multiply(opacity);
                    bar(&mut bottom, month.amortized[index], color);
                }
            }
        }
        if !month.changes.is_empty() {
            let dot = pos2(x, plot.bottom() + 7.0);
            painter.circle_filled(dot, 2.25, look.line(0.62));
        }
        let hit = Rect::from_min_max(
            pos2(x - slot / 2.0, plot.top()),
            pos2(x + slot / 2.0, area.bottom()),
        );
        ui.interact(
            hit,
            ui.make_persistent_id(("billing-history-month", month.start)),
            Sense::hover(),
        )
        .on_hover_ui(|ui| {
            let (month_name, total) = (language.month(month.start), money(month.total(mode)));
            ui.label(bold(ui, format!("{month_name} · {total}")).size(scaled(ui, 11.0)));
            if mode == Mode::Amortized {
                for &(index, color) in stacked.iter().rev() {
                    if month.amortized[index] > 0.0 {
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            let color = services::fill(ui, color);
                            ui.painter().circle_filled(dot.center(), 3.5, color);
                            let lead = &data.records[data.overview.groups[index].lead];
                            let name = services::shown(language, lead);
                            ui.label(RichText::new(name).size(scaled(ui, 11.0)).color(look.muted));
                            ui.label(
                                RichText::new(money(month.amortized[index])).size(scaled(ui, 11.0)),
                            );
                        });
                    }
                }
            }
            for plan in &month.changes {
                let plan = limit_settings::account_label(ui.ctx(), plan);
                let change = fill(ui, "Plan change: {plan}", &[("plan", &plan)]);
                ui.label(
                    RichText::new(change)
                        .size(scaled(ui, 10.5))
                        .color(look.muted),
                );
            }
        });
    }
}

fn draw_empty(ui: &mut Ui, buckets: &[Month]) {
    let size = vec2(ui.available_width(), HEIGHT);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let plot = plot(area);
    if !ui.is_rect_visible(area) || buckets.is_empty() || !plot.is_positive() {
        return;
    }
    let look = Look::of(ui);
    let painter = ui.painter_at(area);
    for tick in 0..=4 {
        let y = plot.bottom() - plot.height() * tick as f32 / 4.0;
        painter.hline(plot.x_range(), y, (1.0, look.line(0.08)));
    }
    let slot = plot.width() / buckets.len() as f32;
    let ratios = [
        0.22, 0.34, 0.30, 0.44, 0.38, 0.52, 0.46, 0.58, 0.52, 0.62, 0.54, 0.44,
    ];
    for (index, fraction) in ratios.into_iter().take(buckets.len()).enumerate() {
        let x = plot.left() + (index as f32 + 0.5) * slot;
        let bar = Rect::from_min_max(
            pos2(x - slot * 0.275, plot.bottom() - plot.height() * fraction),
            pos2(x + slot * 0.275, plot.bottom()),
        );
        painter.rect_filled(bar, 3.0, look.overlay(0.07));
    }
    draw_month_labels(ui, &painter, area, plot, buckets);
}

fn draw_month_labels(
    ui: &Ui,
    painter: &egui::Painter,
    area: egui::Rect,
    plot: egui::Rect,
    buckets: &[Month],
) {
    let language = desktop_locale::language(ui);
    let (small, color) = (font(ui, 10.0), Look::of(ui).text.gamma_multiply(0.56));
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
            let galley = painter.layout_no_wrap(text, small.clone(), color);
            let left = x - galley.size().x / 2.0;
            let right = x + galley.size().x / 2.0;
            if left >= area.left()
                && right <= area.right()
                && occupied
                    .iter()
                    .all(|&(start, end)| right + 4.0 <= start || left >= end + 4.0)
            {
                occupied.push((left, right));
                let top = plot.bottom() + 22.0 - galley.size().y / 2.0;
                painter.galley(pos2(left, top), galley, color);
            }
        }
    }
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
            "creditAmountMinor": null, "creditCurrency": ""},
            {"id": "t2", "date": "2026-02-27", "amountMinor": 400},
            {"id": "t3", "date": "2026-03-01", "amountMinor": 900}]);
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
        // February's switch counts once, as the plan it ended on. The top-up dated later that
        // month counts too, and the one in March doesn't.
        assert_eq!(shares, [0.0, 0.0, 0.0, 20.0, 27.0, 24.0]);
        let billed: Vec<_> = months.iter().map(|m| m.total(Mode::Cashflow)).collect();
        assert_eq!(billed, [0.0, 0.0, 0.0, 240.0, 7.0, 24.0]);
        let changes: Vec<_> = months.iter().flat_map(|m| &m.changes).collect();
        assert_eq!(changes, ["Codex · Plus"]);
        assert_eq!(months[5].changes.len(), 1);
    }
}
