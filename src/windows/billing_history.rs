use super::{
    billing_calendar, currency::BillingRates, subscriptions::Subscriptions, top_ups::Ledger,
};
use crate::usage::Tool;
use chrono::{Datelike, Months, NaiveDate};
use std::collections::{BTreeMap, BTreeSet};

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

pub(super) struct PlanCost {
    pub tool: Tool,
    pub first: NaiveDate,
    pub end: Option<NaiveDate>,
    pub monthly: f64,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(super) struct Month {
    pub start: NaiveDate,
    pub cashflow: f64,
    pub top_ups: f64,
    pub amortized: BTreeMap<Tool, f64>,
}

#[derive(Default)]
struct Service {
    monthly: f64,
    live_records: usize,
}

pub(super) struct History {
    months: Vec<Month>,
    services: BTreeMap<Tool, Service>,
}

impl Month {
    pub(super) fn visible_total(&self, mode: Mode, provider: Option<Tool>) -> f64 {
        match (mode, provider) {
            (Mode::Cashflow, _) => self.cashflow,
            (Mode::Amortized, Some(tool)) => self.amortized.get(&tool).copied().unwrap_or_default(),
            (Mode::Amortized, None) => self.amortized.values().sum(),
        }
    }
}

pub(super) fn history(
    plans: &Subscriptions,
    ledger: &Ledger,
    rates: BillingRates,
    today: NaiveDate,
    count: u32,
) -> Option<History> {
    let current = billing_calendar::first_of_month(today);
    let earliest = NaiveDate::from_ymd_opt(1, 1, 1).expect("valid first billing month");
    let start = current
        .checked_sub_months(Months::new(count - 1))?
        .max(earliest);
    let mut buckets: Vec<_> = (0..=distance(start, current) as u32)
        .map(|index| {
            let start = start
                .checked_add_months(Months::new(index))
                .expect("month within chart range");
            Month {
                start,
                cashflow: 0.0,
                top_ups: 0.0,
                amortized: BTreeMap::new(),
            }
        })
        .collect();

    let mut services: BTreeMap<Tool, Service> = BTreeMap::new();
    for cost in plans.amortized_costs(rates)? {
        let plan = cost?;
        let service = services.entry(plan.tool).or_default();
        if plan.end.is_none_or(|end| end > today) {
            service.live_records += 1;
            if plan.first <= today {
                service.monthly += plan.monthly;
            }
        }
        if plan.first > today {
            continue;
        }
        let first = distance(start, plan.first).max(0);
        let last = plan
            .end
            .and_then(|end| end.pred_opt())
            .map_or(distance(start, current), |day| {
                distance(start, day).min(distance(start, current))
            });
        for index in first..=last {
            let bucket = &mut buckets[index as usize];
            *bucket.amortized.entry(plan.tool).or_default() += plan.monthly;
        }
    }

    for entry in plans.calendar_entries(start, today, today, false)? {
        buckets[distance(start, entry.day) as usize].cashflow +=
            rates.recorded_usd(entry.amount, entry.currency)?;
    }
    let mut accounts = BTreeSet::new();
    for entry in ledger.calendar_entries(earliest, today)? {
        let service = services.entry(entry.tool).or_default();
        if accounts.insert((entry.tool, entry.label, entry.currency)) {
            service.live_records += 1;
        }
        if entry.day < start {
            continue;
        }
        let usd = rates.recorded_usd(entry.amount, entry.currency)?;
        if entry.day >= current {
            service.monthly += usd;
        }
        let bucket = &mut buckets[distance(start, entry.day) as usize];
        *bucket.amortized.entry(entry.tool).or_default() += usd;
        bucket.top_ups += usd;
        bucket.cashflow += usd;
    }
    Some(History {
        months: buckets,
        services,
    })
}

fn distance(first: NaiveDate, later: NaiveDate) -> i32 {
    (later.year() - first.year()) * 12 + later.month() as i32 - first.month() as i32
}

use super::appearance::Palette;
use super::{BenchmarkEvent, data_card, emit_benchmark};
use crate::desktop_locale;
use eframe::egui::{self, Ui};

#[derive(Clone, Copy)]
pub(super) enum Control {
    Range(Range),
    Mode(Mode),
}

#[derive(Default)]
pub(super) struct View {
    range: Range,
    mode: Mode,
    highlighted: Option<Tool>,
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

    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        plans: &Subscriptions,
        ledger: &Ledger,
        rates: BillingRates,
        benchmark: bool,
    ) {
        data_card(ui, |ui| {
            ui.strong("Monthly spend history");
            let earliest = [plans.first_payment(today), ledger.first_payment(today)]
                .into_iter()
                .flatten()
                .min();
            if earliest.is_some() {
                ui.horizontal_wrapped(|ui| {
                    for (mode, label) in
                        [(Mode::Amortized, "Amortized"), (Mode::Cashflow, "Cashflow")]
                    {
                        if ui.selectable_label(self.mode == mode, label).clicked() {
                            self.apply(Control::Mode(mode));
                        }
                    }
                    ui.separator();
                    for (range, label) in [
                        (Range::Six, "6 months"),
                        (Range::Twelve, "12 months"),
                        (Range::All, "All"),
                    ] {
                        if ui.selectable_label(self.range == range, label).clicked() {
                            self.apply(Control::Range(range));
                        }
                    }
                });
            }
            let count = if earliest.is_some() {
                self.range.months(today, earliest)
            } else {
                12
            };
            let Some(History {
                months: buckets,
                services,
            }) = history(plans, ledger, rates, today, count)
            else {
                ui.small("Spend history unavailable. Reload saved billing records.");
                return;
            };
            let mut totals = BTreeMap::new();
            for month in &buckets {
                for (&tool, &cost) in &month.amortized {
                    *totals.entry(tool).or_insert(0.0_f64) += cost;
                }
            }
            let mut providers: Vec<_> = totals
                .into_iter()
                .filter(|(_, total)| *total > 0.0)
                .collect();
            providers.sort_by(|&(left, a), &(right, b)| {
                b.total_cmp(&a)
                    .then_with(|| left.scanner_id().cmp(right.scanner_id()))
            });
            if self
                .highlighted
                .is_some_and(|tool| !providers.iter().any(|&(entry, _)| entry == tool))
            {
                self.highlighted = None;
            }
            let palette = Palette::workspace(ui);
            if earliest.is_some() {
                draw_bars(
                    ui,
                    rates,
                    &buckets,
                    self.mode,
                    self.highlighted,
                    &providers,
                    palette,
                );
            } else {
                draw_empty(ui, &buckets, palette);
            }
            if self.mode == Mode::Amortized && !providers.is_empty() {
                providers.sort_by(|&(a, _), &(b, _)| {
                    let left = &services[&a];
                    let right = &services[&b];
                    (left.live_records == 0)
                        .cmp(&(right.live_records == 0))
                        .then_with(|| right.monthly.total_cmp(&left.monthly))
                        .then_with(|| right.live_records.cmp(&left.live_records))
                        .then_with(|| a.scanner_id().cmp(b.scanner_id()))
                });
                ui.horizontal_wrapped(|ui| {
                    for &(tool, _) in &providers {
                        let text = egui::RichText::new(tool.name()).color(palette.tool_color(tool));
                        if ui
                            .selectable_label(self.highlighted == Some(tool), text)
                            .clicked()
                        {
                            self.highlighted = (self.highlighted != Some(tool)).then_some(tool);
                        }
                    }
                });
            }
            if benchmark {
                let current = (self.range, self.mode, buckets);
                if self.reported.as_ref() != Some(&current) {
                    emit_benchmark(BenchmarkEvent::DashboardBillingHistory {
                        range: current.0,
                        mode: current.1,
                        months: current.2.clone(),
                    });
                    self.reported = Some(current);
                }
            }
        });
    }
}

fn draw_bars(
    ui: &mut Ui,
    rates: BillingRates,
    buckets: &[Month],
    mode: Mode,
    highlighted: Option<Tool>,
    providers: &[(Tool, f64)],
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
    let display = rates.display();
    let money = |value| display.localized_cost(language, value, 0, 0);
    let peak = buckets
        .iter()
        .map(|bucket| bucket.visible_total(mode, None))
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
                for &(tool, _) in providers {
                    if let Some(&amount) = month.amortized.get(&tool) {
                        let color = palette.tool_color(tool);
                        let opacity = if highlighted.is_none_or(|active| active == tool) {
                            1.0
                        } else {
                            0.22
                        };
                        bar(&mut bottom, amount, color.gamma_multiply(opacity));
                    }
                }
            }
        }
        let hit = egui::Rect::from_min_max(
            egui::pos2(x - slot / 2.0, plot.top()),
            egui::pos2(x + slot / 2.0, plot.bottom()),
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
            ui.label(money(month.visible_total(mode, None)));
            if mode == Mode::Amortized {
                for &(tool, _) in providers {
                    if let Some(&amount) = month.amortized.get(&tool) {
                        ui.label(format!("{} · {}", tool.name(), money(amount)));
                    }
                }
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
    ui.small("No payments recorded.");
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
                    egui::pos2(left, plot.bottom() + 5.0),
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
    use super::{Ledger, Mode, NaiveDate, Range, Subscriptions, Tool, history};
    use crate::windows::{currency, profile_json};
    use serde_json::json;

    fn day(value: &str) -> NaiveDate {
        value.parse().unwrap()
    }

    #[test]
    fn all_time_range_has_six_month_minimum_and_120_month_cap() {
        let as_of = day("2028-02-15");
        assert_eq!(Range::All.months(as_of, None), 6);
        assert_eq!(Range::All.months(as_of, Some(day("2028-01-20"))), 6);
        assert_eq!(Range::All.months(as_of, Some(day("2027-06-30"))), 9);
        assert_eq!(Range::All.months(as_of, Some(day("2010-01-01"))), 120);
    }

    #[test]
    fn february_amortizes_midmonth_coverage_and_counts_only_actual_charges() {
        let dir = tempfile::tempdir().unwrap();
        let plan = |tool, account, price, start, interval, renew, end| {
            json!({
                "tool": tool, "account": account, "name": "", "currency": "USD", "hundredths": price,
                "first_charge": start, "interval": interval, "count": 1, "auto_renew": renew, "custom_date": end,
            })
        };
        let plans = [
            plan(
                "codex",
                "monthly",
                2_000,
                "2027-12-31",
                "month",
                true,
                None::<&str>,
            ),
            plan("claude", "yearly", 12_000, "2024-02-29", "year", true, None),
            plan(
                "claude",
                "one cycle",
                3_000,
                "2028-01-20",
                "month",
                false,
                None,
            ),
            plan(
                "codex",
                "ends on day one",
                5_000,
                "2028-01-01",
                "month",
                false,
                None,
            ),
        ];
        profile_json::write(&dir.path().join("subscriptions.json"), &plans).unwrap();
        let top_up = |tool, currency, kind, amount| {
            json!({
                "tool":tool, "account":"fixture", "currency":currency, "kind":kind, "hundredths":amount, "day":"2028-02-15",
            })
        };
        let records = [
            top_up("codex", "USD", "topUp", 500),
            top_up("claude", "HKD", "topUp", 15_600),
            top_up("codex", "USD", "balance", 800_000),
        ];
        profile_json::write(&dir.path().join("top-ups.json"), &records).unwrap();
        let plans = Subscriptions::open(dir.path());
        let ledger = Ledger::open(dir.path());
        let rates = currency::Settings::open(dir.path()).billing_rates();
        let mid = history(&plans, &ledger, rates, day("2028-02-15"), 6)
            .unwrap()
            .months;
        let feb = mid.last().unwrap();
        assert_eq!(feb.cashflow, 25.0);
        assert_eq!(feb.visible_total(Mode::Amortized, None), 85.0);
        assert_eq!(feb.visible_total(Mode::Amortized, Some(Tool::Codex)), 25.0);
        assert_eq!(feb.visible_total(Mode::Amortized, Some(Tool::Claude)), 60.0);
        let later = history(&plans, &ledger, rates, day("2028-03-01"), 12)
            .unwrap()
            .months;
        let feb = later
            .iter()
            .find(|month| month.start == day("2028-02-01"))
            .unwrap();
        assert_eq!(feb.cashflow, 165.0);
    }
}
