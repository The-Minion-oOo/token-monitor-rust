use super::appearance::Palette;
use super::billing_cards::{self as cards, money};
use super::billing_services as services;
use super::billing_summary::{Data, Key};
use super::subscriptions::{Event, EventKind, Record, events};
use super::{BenchmarkEvent, currency, data_card, emit_benchmark};
use crate::desktop_locale;
use chrono::{Datelike, Days, Months, NaiveDate};
use eframe::egui::{self, RichText, Ui};
use serde::Serialize;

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
    /// The shown month's payments, kept until something they depend on changes.
    shown: Option<(Key, NaiveDate, Vec<Event>)>,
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

    /// Returns the record of a pressed payment.
    pub(super) fn draw(&mut self, ui: &mut Ui, data: Data<'_>, benchmark: bool) -> Option<usize> {
        let today = data.key.today;
        data_card(ui, |ui| {
            let language = desktop_locale::language(ui);
            ui.horizontal(|ui| {
                let shown = self.start(today);
                ui.strong(format!("{} {}", language.short_month(shown), shown.year()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (label, name, control) in [
                        ("›", "Next month", Control::Later),
                        ("‹", "Previous month", Control::Earlier),
                    ] {
                        let there = adjacent(shown, matches!(control, Control::Later)).is_some();
                        let button = ui.add_enabled(there, egui::Button::new(label));
                        button.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, there, name)
                        });
                        if button.on_hover_text(name).clicked() {
                            self.apply(today, control);
                        }
                    }
                });
            });

            let start = self.start(today);
            let end = last_of_month(start);
            let entries = match self.shown.take() {
                Some((key, month, entries)) if key == *data.key && month == start => entries,
                _ => events(data.records, start, end, today),
            };
            if self
                .selected
                .is_some_and(|day| !entries.iter().any(|entry| entry.day == day))
            {
                self.selected = None;
            }
            if let Some(day) = month_grid(ui, start, end, self.selected, &entries, data) {
                self.toggle_date(day);
            }
            ui.add_space(6.0);

            let rates = data.key.frame.rates;
            let total: f64 = entries
                .iter()
                .map(|entry| entry.usd(data.records, rates))
                .sum();
            let upcoming = &data.overview.upcoming;
            ui.horizontal(|ui| match self.selected {
                Some(day) => {
                    ui.strong(language.date(day));
                }
                None => {
                    ui.strong("Upcoming renewals");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.small(format!("This month {}", money(language, rates, total)));
                    });
                }
            });
            let opened = egui::ScrollArea::vertical()
                .id_salt("billing-calendar-entries")
                .max_height(220.0)
                .show(ui, |ui| {
                    if self.selected.is_none() && upcoming.is_empty() {
                        ui.label("No upcoming renewals");
                    }
                    let list = if self.selected.is_some() {
                        &entries
                    } else {
                        upcoming
                    };
                    let mut opened = None;
                    for (index, entry) in list.iter().enumerate() {
                        if self.selected.is_none_or(|day| day == entry.day)
                            && payment_row(ui, index, entry, self.selected.is_none(), data)
                        {
                            opened = Some(entry.record);
                        }
                    }
                    opened
                })
                .inner;
            if benchmark {
                let state = Presentation {
                    month: start,
                    selected: self.selected,
                    total_usd: total,
                    entries: entries
                        .iter()
                        .map(|entry| Row::new(entry, data.records))
                        .collect(),
                    upcoming: upcoming
                        .iter()
                        .map(|entry| Row::new(entry, data.records))
                        .collect(),
                };
                if self.reported.as_ref() != Some(&state) {
                    emit_benchmark(BenchmarkEvent::DashboardCalendar {
                        presentation: state.clone(),
                    });
                    self.reported = Some(state);
                }
            }
            self.shown = Some((*data.key, start, entries));
            opened
        })
    }
}

/// The month from Monday, with a tile for each service that has a payment that day.
fn month_grid(
    ui: &mut Ui,
    start: NaiveDate,
    end: NaiveDate,
    selected: Option<NaiveDate>,
    entries: &[Event],
    data: Data<'_>,
) -> Option<NaiveDate> {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const TILE: f32 = 11.0;
    let width = (ui.available_width() / 7.0 - 3.0).max(24.0);
    let cell = egui::vec2(width, 34.0);
    let start_pad = start.weekday().num_days_from_monday();
    let mut picked = None;
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    egui::Grid::new("billing-calendar-month")
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for day in DAYS {
                ui.allocate_ui(egui::vec2(width, 14.0), |ui| {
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
                    let due = entries.iter().filter(|entry| entry.day == day);
                    let count = due.clone().count();
                    let response = ui.add_enabled(
                        count > 0,
                        egui::Button::selectable(Some(day) == selected, "")
                            .min_size(cell)
                            .frame_when_inactive(day == data.key.today),
                    );
                    let color = if count > 0 {
                        palette.text
                    } else {
                        palette.secondary
                    };
                    ui.painter().text(
                        response.rect.center_top() + egui::vec2(0.0, 4.0),
                        egui::Align2::CENTER_TOP,
                        day.day(),
                        egui::TextStyle::Small.resolve(ui.style()),
                        color,
                    );
                    if count > 0 {
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                Some(day) == selected,
                                language.date(day),
                            )
                        });
                        let shown = count.min(((width / (TILE + 1.0)) as usize).max(1));
                        let left = response.rect.center().x - shown as f32 * (TILE + 1.0) / 2.0;
                        for (index, entry) in due.take(shown).enumerate() {
                            let record = &data.records[entry.record];
                            let tile = egui::Rect::from_min_size(
                                egui::pos2(
                                    left + index as f32 * (TILE + 1.0),
                                    response.rect.bottom() - TILE - 3.0,
                                ),
                                egui::Vec2::splat(TILE),
                            );
                            let color = services::color(record, palette);
                            services::paint_tile(ui.painter(), tile, services::name(record), color);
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

fn payment_row(ui: &mut Ui, id: usize, entry: &Event, upcoming: bool, data: Data<'_>) -> bool {
    let language = desktop_locale::language(ui);
    let state = match entry.kind {
        EventKind::TopUp => "Top-ups",
        EventKind::Ends => "Ends",
        EventKind::Charge if entry.projected => "Scheduled",
        EventKind::Charge => "Charged",
    };
    let detail = if upcoming {
        language.short_date(entry.day)
    } else {
        state.to_owned()
    };
    let price = match entry.kind {
        EventKind::Ends if upcoming => "Ends".to_owned(),
        EventKind::Ends => "—".to_owned(),
        _ => currency::spoken_price(language, entry.currency(data.records), entry.amount),
    };
    let days = (entry.day - data.key.today).num_days();
    let record = &data.records[entry.record];
    let (title, service) = cards::payment_name(ui.ctx(), entry.record, data);
    let detail = service.map_or(detail.clone(), |service| format!("{service} · {detail}"));
    let color = services::color(record, Palette::workspace(ui));
    cards::row(ui, id, &format!("{title} {detail} {price}"), |ui| {
        services::tile(ui, services::name(record), color, 22.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let left = upcoming.then(|| (cards::days_text(days), days <= 3));
            cards::reading(
                ui,
                &price,
                left.as_ref().map(|(text, urgent)| (text.as_str(), *urgent)),
            );
            let plan = entry.plan(data.records);
            let tags = [plan]
                .into_iter()
                .filter(|plan| !plan.is_empty() && *plan != title);
            cards::titled(ui, &title, tags, RichText::new(&detail));
        });
    })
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

#[derive(Clone, PartialEq, Serialize)]
struct Row {
    day: NaiveDate,
    service: String,
    kind: EventKind,
    currency: String,
    amount: u64,
    projected: bool,
}

impl Row {
    fn new(entry: &Event, records: &[Record]) -> Self {
        Self {
            day: entry.day,
            service: records[entry.record].service_key(),
            kind: entry.kind,
            currency: entry.currency(records).to_owned(),
            amount: entry.amount,
            projected: entry.projected,
        }
    }
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct Presentation {
    month: NaiveDate,
    selected: Option<NaiveDate>,
    total_usd: f64,
    entries: Vec<Row>,
    upcoming: Vec<Row>,
}
