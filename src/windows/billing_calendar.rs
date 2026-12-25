use super::appearance::Palette;
use super::billing_cards::{self as cards, money};
use super::billing_services as services;
use super::billing_summary::{Data, Key};
use super::currency::BillingRates;
use super::subscriptions::{Event, EventKind, Record, events};
use super::{
    BenchmarkEvent, currency, dashboard_drawer as drawer, data_card, emit_benchmark, limit_settings,
};
use crate::desktop_locale::{self, phrase};
use crate::desktop_look::{Look, bold, font, heavy_font, icons, rows, scaled};
use chrono::{Datelike, Days, Months, NaiveDate};
use eframe::egui::{self, Align2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use serde::Serialize;
use std::ops::RangeInclusive;

const ROW: f32 = 47.0;

#[derive(Clone, Copy)]
pub(super) enum Control {
    Earlier,
    Later,
    Pick(NaiveDate),
}

/// What the payments add up to. The day a plan ends is not one, so it needs no rate.
pub(super) fn payments_usd(events: &[Event], records: &[Record], rates: BillingRates) -> f64 {
    let payments = events.iter().filter(|event| event.kind != EventKind::Ends);
    payments.map(|event| event.usd(records, rates)).sum()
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

    /// Draws a card that is `height` tall, or as tall as a few payments need. Returns the record
    /// of a pressed one.
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        data: Data<'_>,
        height: Option<f32>,
        benchmark: bool,
    ) -> Option<usize> {
        let today = data.key.today;
        data_card(ui, |ui| {
            let language = desktop_locale::language(ui);
            let look = Look::of(ui);
            let points = scaled(ui, 9.0);
            let muted = |text: String| RichText::new(text).size(points).color(look.muted);
            // The frame has a margin of 15 and an outline above and below.
            let bottom = height.map(|height| ui.cursor().top() + height - 32.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                let shown = self.start(today);
                ui.label(bold(ui, language.month(shown)).size(scaled(ui, 13.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(month) = month_buttons(ui, shown) {
                        self.move_to(month);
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
            ui.add_space(14.0);
            let line = Stroke::new(1.0, drawer::line(ui));
            let across = ui.max_rect().x_range();
            ui.painter().hline(across, ui.cursor().top(), line);
            ui.add_space(10.0);
            ui.spacing_mut().interact_size.y = 15.0;

            let title = |ui: &Ui, text: &str| {
                let size = scaled(ui, 10.0);
                bold(ui, text).size(size).extra_letter_spacing(0.04 * size)
            };
            let rates = data.key.frame.rates;
            let total = payments_usd(&entries, data.records, rates);
            let upcoming = &data.overview.upcoming;
            ui.horizontal(|ui| match self.selected {
                Some(day) => {
                    ui.label(title(ui, &language.date(day)));
                }
                None => {
                    ui.label(title(ui, phrase(ui, "Upcoming renewals")));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let total = money(language, rates, total);
                        let total = language.fill("This month {total}", &[("total", &total)]);
                        ui.label(muted(total));
                    });
                }
            });
            ui.add_space(11.0);
            let left = bottom.map_or(5.0 * scaled(ui, ROW), |bottom| bottom - ui.cursor().top());
            let opened = egui::ScrollArea::vertical()
                .id_salt("billing-calendar-entries")
                .max_height(left.max(scaled(ui, ROW)))
                .show(ui, |ui| {
                    if self.selected.is_none() && upcoming.is_empty() {
                        ui.label(muted(phrase(ui, "No upcoming renewals").into()));
                    }
                    let list = if self.selected.is_some() {
                        &entries
                    } else {
                        upcoming
                    };
                    let mut opened = None;
                    let day = self.selected;
                    let list = list
                        .iter()
                        .filter(|entry| day.is_none_or(|day| day == entry.day));
                    for (index, entry) in list.enumerate() {
                        if index > 0 {
                            let top = ui.cursor().top();
                            let line = Stroke::new(1.0, look.line(0.07));
                            ui.painter().hline(across, top, line);
                        }
                        if payment_row(ui, index, entry, day.is_none(), data) {
                            opened = Some(entry.record);
                        }
                    }
                    opened
                })
                .inner;
            if let Some(bottom) = bottom {
                ui.add_space((bottom - ui.cursor().top()).max(0.0));
            }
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
    const GAP: f32 = 3.0;
    const CELL: f32 = 40.0;
    const TILE: f32 = 16.0;
    let look = Look::of(ui);
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let width = (ui.available_width() - 6.0 * GAP) / 7.0;
    let start_pad = start.weekday().num_days_from_monday();
    let weeks = (start_pad + end.day()).div_ceil(7);
    let below = 24.0;
    let size = vec2(
        ui.available_width(),
        below + weeks as f32 * (CELL + GAP) - GAP,
    );
    let (_, area) = ui.allocate_space(size);
    let place = |index: u32| {
        let (row, column) = ((index / 7) as f32, (index % 7) as f32);
        let from = vec2(column * (width + GAP), below + row * (CELL + GAP));
        Rect::from_min_size(area.min + from, vec2(width, CELL))
    };
    for (index, name) in language.phrase("M T W T F S S").split(' ').enumerate() {
        let at = pos2(place(index as u32).center().x, area.top() + 15.0);
        let small = font(ui, 9.0);
        ui.painter()
            .text(at, Align2::CENTER_CENTER, name, small, look.muted);
    }
    let mut picked = None;
    for offset in 0..end.day() {
        let day = start
            .checked_add_days(Days::new(u64::from(offset)))
            .expect("day in month");
        let cell = place(start_pad + offset);
        let chosen = Some(day) == selected;
        let due: Vec<_> = entries.iter().filter(|entry| entry.day == day).collect();
        let past = if day < data.key.today { 0.45 } else { 1.0 };
        ui.painter().rect_filled(cell, 6, look.overlay(0.025));
        if chosen {
            ui.painter().rect_filled(cell, 6, look.overlay(0.08));
        }
        let mut outline = (day == data.key.today).then(|| Stroke::new(1.0, look.line(0.5)));
        if !due.is_empty() {
            let id = ui.make_persistent_id(("billing-calendar-day", offset));
            let response = ui.interact(cell, id, Sense::click());
            let name = language.date(day);
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &name)
            });
            if response.has_focus() {
                outline = Some(Stroke::new(1.5, look.accent));
            } else if response.hovered() {
                ui.painter().rect_filled(cell, 6, look.overlay(0.05));
            }
            if response.clicked() {
                picked = Some(day);
            }
            response.on_hover_cursor(egui::CursorIcon::PointingHand);
        }
        if let Some(line) = outline {
            ui.painter().rect_stroke(cell, 6, line, StrokeKind::Inside);
        }
        ui.scope(|ui| {
            ui.multiply_opacity(past);
            let at = cell.min + vec2(5.0, 8.5);
            let (small, color) = if day == data.key.today {
                (heavy_font(ui, 9.0), look.text)
            } else {
                (font(ui, 9.0), look.readable())
            };
            ui.painter()
                .text(at, Align2::LEFT_CENTER, day.day(), small, color);
            let fits = ((width - 4.0) / (TILE + 2.0)) as usize;
            for (index, entry) in due.iter().take(fits.max(1)).enumerate() {
                let record = &data.records[entry.record];
                let left = cell.left() + 4.0 + index as f32 * (TILE + 2.0);
                let at = pos2(left, cell.bottom() - TILE - 4.0);
                let tile = Rect::from_min_size(at, Vec2::splat(TILE));
                let color = services::color(record, palette);
                let name = services::name(record);
                services::paint_tile(ui, tile, &record.provider, name, color);
            }
        });
    }
    picked
}

/// A button that opens a month to pick one of `days` from. Returns the picked one.
pub(super) fn pick(
    ui: &mut Ui,
    chosen: Option<NaiveDate>,
    days: RangeInclusive<NaiveDate>,
    today: NaiveDate,
) -> Option<NaiveDate> {
    const CELL: f32 = 26.0;
    let button = rows::icon_button(ui, icons::CALENDAR, "Pick a date");
    let id = button.id.with("month");
    if button.clicked() {
        let month = first_of_month(chosen.unwrap_or(today));
        ui.data_mut(|data| data.insert_temp(id, month));
    }
    let popup = egui::Popup::menu(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(7.0 * CELL);
    let shown = popup.show(|ui| {
        let language = desktop_locale::language(ui);
        let look = Look::of(ui);
        let mut month = ui
            .data(|data| data.get_temp(id))
            .unwrap_or_else(|| first_of_month(today));
        ui.set_width(7.0 * CELL);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.add_space(6.0);
            ui.label(bold(ui, language.month(month)).size(scaled(ui, 12.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(next) = month_buttons(ui, month) {
                    month = next;
                    ui.data_mut(|data| data.insert_temp(id, next));
                }
            });
        });
        let start_pad = month.weekday().num_days_from_monday();
        let (_, area) = ui.allocate_space(vec2(7.0 * CELL, 7.0 * CELL));
        let place = |row: u32, column: u32| {
            let from = area.min + CELL * vec2(column as f32, row as f32);
            Rect::from_min_size(from, Vec2::splat(CELL))
        };
        let text = |ui: &Ui, rect: Rect, text: &str, color| {
            let (at, small) = (Align2::CENTER_CENTER, font(ui, 11.0));
            ui.painter().text(rect.center(), at, text, small, color);
        };
        for (column, name) in language.phrase("M T W T F S S").split(' ').enumerate() {
            text(ui, place(0, column as u32), name, look.muted);
        }
        let mut picked = None;
        for (offset, day) in month.iter_days().enumerate() {
            if day.month() != month.month() {
                break;
            }
            let index = start_pad + offset as u32;
            let cell = place(1 + index / 7, index % 7).shrink(1.0);
            let open = days.contains(&day);
            let sense = if open { Sense::click() } else { Sense::hover() };
            let response = ui.interact(cell, id.with(offset), sense);
            let selected = Some(day) == chosen;
            response.widget_info(|| {
                let role = egui::Role::Button;
                egui::WidgetInfo::selected(role, open, selected, language.date(day))
            });
            if selected {
                ui.painter().rect_filled(cell, 6, look.overlay(0.14));
            }
            drawer::row_background(ui, &response, 6.0);
            if day == today {
                let line = Stroke::new(1.0, look.line(0.5));
                ui.painter().rect_stroke(cell, 6, line, StrokeKind::Inside);
            }
            let color = if open { look.text } else { look.line(0.3) };
            text(ui, cell, &day.day().to_string(), color);
            if response.clicked() {
                picked = Some(day);
                ui.close();
            }
        }
        picked
    });
    shown.and_then(|shown| shown.inner)
}

/// The buttons to the months beside `shown`, from right to left. Returns the pressed one.
fn month_buttons(ui: &mut Ui, shown: NaiveDate) -> Option<NaiveDate> {
    let mut pressed = None;
    for (icon, name, later) in [
        (icons::CHEVRON_RIGHT, "Next month", true),
        (icons::CHEVRON_LEFT, "Previous month", false),
    ] {
        let month = adjacent(shown, later);
        let button = ui.add_enabled_ui(month.is_some(), |ui| rows::icon_button(ui, icon, name));
        if button.inner.clicked() {
            pressed = month;
        }
    }
    pressed
}

fn payment_row(ui: &mut Ui, id: usize, entry: &Event, upcoming: bool, data: Data<'_>) -> bool {
    let row = drawer::click_row(ui, id, ROW, "");
    if !drawer::row_shown(ui, &row) {
        return row.clicked();
    }
    let mut rect = row.rect.shrink2(drawer::INSET);
    rect.min.x += 2.0;
    let name = paint_payment(ui, rect, entry, upcoming, [12.0, 10.5, 12.5], data);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    row.clicked()
}

/// Draws a payment with its name and detail and price in these sizes, and returns what
/// it says.
pub(super) fn paint_payment(
    ui: &Ui,
    mut rect: Rect,
    entry: &Event,
    upcoming: bool,
    [title_size, detail_size, price_size]: [f32; 3],
    data: Data<'_>,
) -> String {
    let language = desktop_locale::language(ui);
    let state = match entry.kind {
        EventKind::TopUp => "Top-ups",
        EventKind::Ends => "Ends",
        EventKind::Charge if entry.projected => "Scheduled",
        EventKind::Charge => "Charged",
    };
    let detail = if upcoming {
        language.weekday_date(entry.day)
    } else {
        language.phrase(state).to_owned()
    };
    let price = match entry.kind {
        EventKind::Ends if upcoming => language.phrase("Ends").to_owned(),
        EventKind::Ends => "—".to_owned(),
        _ => currency::spoken_price(language, entry.currency(data.records), entry.amount),
    };
    let days = (entry.day - data.key.today).num_days();
    let left = if upcoming {
        cards::days_text(language, days)
    } else {
        String::new()
    };
    let record = &data.records[entry.record];
    let (title, service) = cards::payment_name(ui, entry.record, data);
    let detail = service.map_or(detail.clone(), |service| format!("{service} · {detail}"));
    let plan = limit_settings::account_label(ui.ctx(), entry.plan(data.records));
    let tags = (!plan.is_empty() && *plan != title).then(|| plan.into_owned());
    let name = [
        &title,
        tags.as_deref().unwrap_or_default(),
        &detail,
        &price,
        &left,
    ];
    let name = name.into_iter().filter(|part| !part.is_empty());
    let name = name.collect::<Vec<_>>().join(" ");
    let color = services::color(record, Palette::workspace(ui));
    let tile = Align2::LEFT_CENTER.anchor_size(rect.left_center(), Vec2::splat(20.0));
    let service = services::shown(language, record);
    services::paint_tile(ui, tile, &record.provider, service, color);
    let end = rect.right_center();
    let start = cards::reading(
        ui,
        end,
        &price,
        price_size,
        (&left, upcoming && days <= cards::SOON),
    );
    rect.min.x = tile.right() + 9.0;
    rect.max.x = start - 8.0;
    let quiet = Look::of(ui).muted;
    cards::caption_in(
        ui,
        rect,
        &title,
        tags.as_slice(),
        (&detail, quiet),
        [title_size, detail_size],
    );
    name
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
