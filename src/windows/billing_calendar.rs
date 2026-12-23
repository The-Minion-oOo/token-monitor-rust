use super::appearance::Palette;
use super::currency::{self, BillingRates};
use super::subscriptions::Subscriptions;
use super::top_ups::Ledger;
use super::{BenchmarkEvent, data_card, emit_benchmark, limit_settings};
use crate::desktop_locale;
use crate::usage::Tool;
use chrono::{Datelike, Days, Months, NaiveDate};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Kind {
    Charge,
    TopUp,
    Ends,
}

#[derive(Clone, Copy)]
pub(super) enum Origin {
    Plan(usize),
    Record(usize),
}

pub(super) struct Entry<'a> {
    pub day: NaiveDate,
    pub kind: Kind,
    pub origin: Origin,
    pub tool: Tool,
    pub label: &'a str,
    pub currency: &'a str,
    pub amount: u64,
    pub projected: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Control {
    Earlier,
    Later,
    Pick(NaiveDate),
}

#[derive(Default)]
pub(super) struct Calendar {
    month: Option<NaiveDate>,
    selected: Option<NaiveDate>,
    reported: Option<Presentation>,
}

impl Calendar {
    fn start(&self, today: NaiveDate) -> NaiveDate {
        self.month.unwrap_or_else(|| first_of_month(today))
    }

    fn move_to(&mut self, month: NaiveDate) {
        self.month = Some(month);
        self.selected = None;
    }

    fn toggle_date(&mut self, date: NaiveDate) {
        self.selected = (self.selected != Some(date)).then_some(date);
    }

    pub(super) fn apply(&mut self, today: NaiveDate, control: Control) {
        let start = self.start(today);
        match control {
            Control::Earlier => {
                if let Some(month) = adjacent(start, false) {
                    self.move_to(month);
                }
            }
            Control::Later => {
                if let Some(month) = adjacent(start, true) {
                    self.move_to(month);
                }
            }
            Control::Pick(date) if first_of_month(date) == start => self.toggle_date(date),
            Control::Pick(_) => (),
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
    ) -> Option<Origin> {
        data_card(ui, |ui| {
            ui.strong("Payment calendar");
            let start = self.start(today);
            let language = desktop_locale::language(ui);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(adjacent(start, false).is_some(), egui::Button::new("‹"))
                    .on_hover_text("Previous month")
                    .clicked()
                {
                    self.apply(today, Control::Earlier);
                }
                let shown = self.start(today);
                ui.label(format!("{} {}", language.short_month(shown), shown.year()));
                if ui
                    .add_enabled(adjacent(start, true).is_some(), egui::Button::new("›"))
                    .on_hover_text("Next month")
                    .clicked()
                {
                    self.apply(today, Control::Later);
                }
            });

            let start = self.start(today);
            let end = last_of_month(start);
            let Some(mut entries) = plans.calendar_entries(start, end, today, false) else {
                ui.label("Payment calendar unavailable. Reload the saved subscriptions.");
                return None;
            };
            let Some(topups) = ledger.calendar_entries(start, end.min(today)) else {
                ui.label("Payment calendar unavailable. Reload the saved ledger.");
                return None;
            };
            entries.extend(topups);
            sort_entries(&mut entries);
            if self
                .selected
                .is_some_and(|day| !entries.iter().any(|entry| entry.day == day))
            {
                self.selected = None;
            }
            let upcoming_end = today.checked_add_days(Days::new(30)).unwrap_or(today);
            let mut upcoming = plans
                .calendar_entries(today, upcoming_end, today, true)
                .unwrap_or_default();
            sort_entries(&mut upcoming);
            let total_usd = total(&entries, rates);

            let grid = |ui: &mut Ui, calendar: &mut Self| {
                let selected = calendar.selected;
                if let Some(day) = month_grid(ui, start, end, today, selected, &entries) {
                    calendar.toggle_date(day);
                }
            };
            let list = |ui: &mut Ui, selected| {
                if let Some(day) = selected {
                    ui.strong(language.date(day));
                } else {
                    ui.strong("Upcoming payments");
                    ui.small(total_usd.map_or_else(
                        || "Month total unavailable".to_owned(),
                        |value| {
                            format!(
                                "Month total {}",
                                rates.display().localized_cost(language, value, 0, 0)
                            )
                        },
                    ));
                }
                let mut result = None;
                egui::ScrollArea::vertical()
                    .id_salt("billing-calendar-entries")
                    .max_height(178.0)
                    .show(ui, |ui| {
                        let list = if selected.is_some() {
                            &entries
                        } else {
                            &upcoming
                        };
                        if list.is_empty() {
                            ui.label("No payments due in the next 30 days.");
                        }
                        for entry in list
                            .iter()
                            .filter(|entry| selected.is_none_or(|day| day == entry.day))
                        {
                            if payment_row(ui, entry, selected.is_none()) {
                                result = Some(entry.origin);
                            }
                        }
                    });
                result
            };
            let opened = if ui.available_width() >= 600.0 {
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(308.0, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| grid(ui, self),
                    );
                    ui.add_space(16.0);
                    ui.vertical(|ui| list(ui, self.selected)).inner
                })
                .inner
            } else {
                grid(ui, self);
                list(ui, self.selected)
            };
            if benchmark {
                let state = Presentation {
                    month: start,
                    selected: self.selected,
                    total_usd,
                    entries: entries.iter().map(Row::from).collect(),
                    upcoming: upcoming.iter().map(Row::from).collect(),
                };
                if self.reported.as_ref() != Some(&state) {
                    emit_benchmark(BenchmarkEvent::DashboardCalendar {
                        presentation: state.clone(),
                    });
                    self.reported = Some(state);
                }
            }
            opened
        })
    }
}

fn month_grid(
    ui: &mut Ui,
    start: NaiveDate,
    end: NaiveDate,
    today: NaiveDate,
    selected: Option<NaiveDate>,
    entries: &[Entry<'_>],
) -> Option<NaiveDate> {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let mut providers = [0_u8; 31];
    for row in entries {
        providers[row.day.day0() as usize] |= match row.tool {
            Tool::Codex => 1,
            Tool::Claude => 2,
            _ => 4,
        };
    }
    let width = (ui.available_width().min(308.0) / 7.0 - 3.0).max(24.0);
    let height = 27.0;
    let cell = egui::vec2(width, height);
    let start_pad = start.weekday().num_days_from_monday();
    let mut picked = None;
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    egui::Grid::new("billing-calendar-month")
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for day in DAYS {
                ui.allocate_ui(cell, |ui| {
                    ui.small(day);
                });
            }
            ui.end_row();
            let cells = (start_pad + end.day()).div_ceil(7) * 7;
            for index in 0..cells {
                if let Some(offset) = index
                    .checked_sub(start_pad)
                    .filter(|&offset| offset < end.day())
                {
                    let day = start
                        .checked_add_days(Days::new(u64::from(offset)))
                        .expect("day in month");
                    let mark = providers[offset as usize];
                    let response = ui.add_enabled(
                        mark != 0,
                        egui::Button::selectable(
                            Some(day) == selected,
                            RichText::new(day.day().to_string()).small(),
                        )
                        .min_size(cell)
                        .frame_when_inactive(day == today),
                    );
                    if mark != 0 {
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                Some(day) == selected,
                                language.date(day),
                            )
                        });
                        let mut x = response.rect.center().x - 2.5 * (mark.count_ones() - 1) as f32;
                        for (flag, color) in [
                            (1, palette.tool_color(Tool::Codex)),
                            (2, palette.tool_color(Tool::Claude)),
                            (4, palette.secondary),
                        ] {
                            if mark & flag != 0 {
                                ui.painter().circle_filled(
                                    egui::pos2(x, response.rect.bottom() - 3.0),
                                    1.5,
                                    color,
                                );
                                x += 5.0;
                            }
                        }
                    }
                    if response.clicked() {
                        picked = Some(day);
                    }
                } else {
                    ui.allocate_space(cell);
                }
                if index % 7 == 6 {
                    ui.end_row();
                }
            }
        });
    picked
}

fn payment_row(ui: &mut Ui, entry: &Entry<'_>, show_date: bool) -> bool {
    let state = match (entry.kind, entry.projected) {
        (Kind::TopUp, _) => "Top-up",
        (Kind::Ends, _) => "Coverage ends",
        (Kind::Charge, true) => "Projected charge",
        (Kind::Charge, false) => "Charged",
    };
    let price = if entry.kind == Kind::Ends {
        String::new()
    } else {
        currency::recorded_price(entry.currency, entry.amount)
    };
    let label = limit_settings::account_label(ui.ctx(), entry.label);
    let caption = if show_date {
        format!(
            "{} · {} · {state} {price}",
            desktop_locale::language(ui).short_date(entry.day),
            label
        )
    } else {
        format!("{label} · {state} {price}")
    };
    ui.button(caption.trim_end()).clicked()
}

pub(super) fn first_of_month(day: NaiveDate) -> NaiveDate {
    day.with_day(1).expect("every valid month has a first day")
}

fn last_of_month(start: NaiveDate) -> NaiveDate {
    start
        .checked_add_months(Months::new(1))
        .and_then(|next| next.pred_opt())
        .unwrap_or(start)
}

fn adjacent(start: NaiveDate, later: bool) -> Option<NaiveDate> {
    let shifted = if later {
        start.checked_add_months(Months::new(1))
    } else {
        start.checked_sub_months(Months::new(1))
    };
    shifted.filter(|day| (1..=9999).contains(&day.year()))
}

fn sort_entries(entries: &mut [Entry<'_>]) {
    entries.sort_by(|left, right| {
        left.day
            .cmp(&right.day)
            .then_with(|| left.tool.name().cmp(right.tool.name()))
    });
}

fn total(entries: &[Entry<'_>], rates: BillingRates) -> Option<f64> {
    entries
        .iter()
        .filter(|entry| entry.kind != Kind::Ends)
        .try_fold(0.0, |sum, entry| {
            let next = sum + rates.recorded_usd(entry.amount, entry.currency)?;
            next.is_finite().then_some(next)
        })
}

#[derive(Clone, PartialEq, Serialize)]
struct Row {
    day: NaiveDate,
    tool: Tool,
    kind: Kind,
    currency: String,
    amount: u64,
    projected: bool,
}

impl From<&Entry<'_>> for Row {
    fn from(entry: &Entry<'_>) -> Self {
        Self {
            day: entry.day,
            tool: entry.tool,
            kind: entry.kind,
            currency: entry.currency.to_owned(),
            amount: entry.amount,
            projected: entry.projected,
        }
    }
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Presentation {
    month: NaiveDate,
    selected: Option<NaiveDate>,
    total_usd: Option<f64>,
    entries: Vec<Row>,
    upcoming: Vec<Row>,
}

#[cfg(test)]
mod tests {
    use super::{Entry, Kind, NaiveDate, Origin, Tool, sort_entries};

    #[test]
    fn same_day_payments_for_the_same_provider_keep_their_saved_order() {
        let day = NaiveDate::from_ymd_opt(2028, 2, 15).unwrap();
        let row = |index, tool, label: &'static str| Entry {
            day,
            kind: Kind::TopUp,
            origin: Origin::Record(index),
            tool,
            label,
            currency: "USD",
            amount: 100,
            projected: false,
        };
        let mut items = [
            row(0, Tool::Codex, "Z"),
            row(1, Tool::Codex, "A"),
            row(2, Tool::Claude, "M"),
        ];
        sort_entries(&mut items);
        assert_eq!(items.map(|entry| entry.label), ["M", "Z", "A"]);
    }
}
