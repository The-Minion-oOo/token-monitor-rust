//! The Subscriptions page of the main window: what the records cost in the chosen range, what is
//! charged next, each service, and the last twelve months.

use super::appearance::Palette;
use super::billing_calendar::paint_payment;
use super::billing_cards::{self as cards, Press, SOON, money};
use super::billing_history::{Mode, Month, history};
use super::billing_services as services;
use super::billing_summary::{Data, Group, Key, Member};
use super::billing_upcoming as upcoming;
use super::date_control::TabBar;
use super::subscriptions::{Record, Status};
use super::{currency, dashboard_drawer as drawer, limit_settings, motion};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::{Look, bold_font, display, font, icons, rows, scaled};
use chrono::Datelike;
use eframe::egui::{
    self, Align2, Color32, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::collections::BTreeSet;

/// The space between two parts of the page.
const GAP: f32 = 8.0;
/// The payments listed below the line.
const PAYMENTS: usize = 3;
/// The services named below the total.
const NAMED: usize = 4;
const MONTHS: u32 = 12;
const HEAD: f32 = 45.0;
const ROW: f32 = 39.0;
/// The height of an upcoming payment.
const PAYMENT: f32 = 45.0;
/// What a note or a missing account adds to a row.
const LINE: f32 = 13.0;
const FOLD: f32 = 31.0;
/// The space inside a service card.
const EDGE: f32 = 12.0;

/// What the total on the page counts.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub(super) enum Scope {
    #[default]
    Month,
    Year,
    All,
}

impl Scope {
    pub(super) fn tabs(language: Language) -> TabBar<Self> {
        let tab = |scope, label: &str, title| {
            let title = language.phrase(title).to_owned();
            (scope, label.to_uppercase(), title)
        };
        TabBar::new([
            tab(Self::Month, language.text(Text::Month), "Monthly"),
            tab(Self::Year, language.phrase("Year"), "This year"),
            tab(Self::All, language.text(Text::Total), "All time"),
        ])
    }

    fn cost(self, group: &Group) -> f64 {
        match self {
            Self::Month => group.monthly,
            Self::Year => group.paid_this_year,
            Self::All => group.paid,
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    pub(super) scope: Scope,
    /// Whether the services without a record in use are unfolded.
    ended: bool,
    /// Services whose ended records are unfolded.
    unfolded: BTreeSet<String>,
    months: Option<(Key, Vec<Month>)>,
}

fn line(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

/// Gives painted text to a screen reader.
fn describe(ui: &Ui, rect: Rect, id: &str, text: &str) {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
}

/// The total of the chosen range, and which services it goes to. It stays above the page.
pub(super) fn hero(ui: &mut Ui, data: Data<'_>, scope: Scope) {
    let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(2, 0));
    frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        figure(ui, data, scope);
        // A very low window only has room for the total.
        if ui.ctx().viewport_rect().height() > 240.0 {
            shares(ui, data, scope);
        }
        ui.add_space(10.0);
    });
}

fn figure(ui: &mut Ui, data: Data<'_>, scope: Scope) {
    let language = desktop_locale::language(ui);
    let look = Look::of(ui);
    let overview = data.overview;
    let money = |usd| money(language, data.key.frame.rates, usd);
    let today = data.key.today;
    let count = |text: &str, count: usize| language.fill(text, &[("count", &count)]);
    let (title, total, notes) = match scope {
        Scope::Month => {
            let year = money(overview.monthly * 12.0);
            let records = overview.groups.iter().flat_map(|group| &group.records);
            let of = |wanted: &[Status]| {
                let records = records.clone();
                records
                    .filter(|record| wanted.contains(&record.status))
                    .count()
            };
            let live = of(&[Status::Active, Status::Cancelling]);
            let ledgers = of(&[Status::TopUp]);
            let mut notes = vec![
                language.fill("≈ {total} / yr", &[("total", &year)]),
                count("{count} subscriptions", live),
            ];
            if ledgers > 0 {
                notes.push(count("{count} top-ups", ledgers));
            }
            ("MONTHLY SPEND", overview.monthly, notes)
        }
        Scope::Year => {
            let year = [("year", &today.year() as &dyn std::fmt::Display)];
            let notes = vec![
                language.fill("{year} so far, top-ups included", &year),
                count("{count} payments", overview.payments_this_year),
            ];
            ("Paid this year", overview.paid_this_year, notes)
        }
        Scope::All => {
            let since = overview.since.map(|day| language.month(day));
            let since = since.map(|month| language.fill("since {date}", &[("date", &month)]));
            let mut notes = Vec::from_iter(since);
            notes.push(count("{count} payments", overview.payments));
            ("Paid to date", overview.paid, notes)
        }
    };
    let title = language.phrase(title).to_uppercase();
    let small = font(ui, 9.0);
    let top = line(ui, small.size * 1.2);
    let left = Align2::LEFT_CENTER;
    let month = if scope == Scope::Month {
        language.month(today)
    } else {
        String::new()
    };
    let end = Align2::RIGHT_CENTER;
    let at = top.right_center();
    let month = drawer::text(ui, at, end, &month, small.clone(), look.muted, top.width());
    let width = month.left() - 8.0 - top.left();
    drawer::text(
        ui,
        top.left_center(),
        left,
        &title,
        small,
        look.muted,
        width,
    );
    ui.add_space(8.0);

    let size = (ui.ctx().viewport_rect().width() * 0.09).clamp(26.0, 32.0);
    // An amount without a known rate has nothing to count to.
    let shown = if total.is_finite() {
        motion::figure(ui, "subscriptions-total", total, motion::allowed())
    } else {
        total
    };
    let text = display(ui, money(shown)).size(size).color(look.text);
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Body,
    );
    let area = line(ui, size);
    let place = left.anchor_size(area.left_center(), galley.size());
    ui.painter().galley(place.min, galley, look.text);
    let unit = if scope == Scope::Month {
        format!("/ {}", language.phrase("mo"))
    } else {
        String::new()
    };
    let at = pos2(place.right() + 5.0, area.bottom() - 1.0);
    let room = area.right() - at.x;
    let at_bottom = Align2::LEFT_BOTTOM;
    drawer::text(ui, at, at_bottom, &unit, font(ui, 11.0), look.muted, room);
    ui.add_space(4.0);
    let notes = notes.join(" · ");
    let small = font(ui, 10.0);
    let below = line(ui, small.size * 1.3);
    drawer::text(
        ui,
        below.left_center(),
        left,
        &notes,
        small,
        look.muted,
        below.width(),
    );
    let text = format!("{title} {} {unit} {notes}", money(total));
    describe(ui, top.union(below), "subscriptions-total", &text);
}

/// Each service's part of the total as a bar, and the largest ones by name.
fn shares(ui: &mut Ui, data: Data<'_>, scope: Scope) {
    let language = desktop_locale::language(ui);
    let look = Look::of(ui);
    let groups = data.overview.groups.iter();
    let mut paying: Vec<_> = groups
        .map(|group| (group, scope.cost(group)))
        .filter(|(_, cost)| *cost > 0.0)
        .collect();
    paying.sort_by(|left, right| right.1.total_cmp(&left.1));
    let total: f64 = paying.iter().map(|(_, cost)| cost).sum();
    if paying.is_empty() || !total.is_finite() {
        return;
    }
    ui.add_space(10.0);
    let bar = line(ui, 6.0);
    ui.painter().rect_filled(bar, 3, look.overlay(0.05));
    // Every part can be seen, however small it is.
    let least = 3.0;
    let gaps = 2.0 * (paying.len() - 1) as f32;
    let room = (bar.width() - gaps - least * paying.len() as f32).max(0.0);
    let mut left = bar.left();
    let last = paying.len() - 1;
    for (index, (group, cost)) in paying.iter().enumerate() {
        let width = least + room * (cost / total) as f32;
        let part = Rect::from_min_size(pos2(left, bar.top()), vec2(width, bar.height()));
        let part = part.with_max_x(part.right().min(bar.right()));
        let round = |end: bool| if end { 3 } else { 2 };
        let corners = egui::CornerRadius {
            nw: round(index == 0),
            sw: round(index == 0),
            ne: round(index == last),
            se: round(index == last),
        };
        let color = services::color(&data.records[group.lead], Palette::workspace(ui));
        let color = services::fill(ui, color);
        ui.painter().rect_filled(part, corners, color);
        left = part.right() + 2.0;
    }
    ui.add_space(7.0);
    let small = font(ui, 9.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(11.0, 5.0);
        for (group, cost) in paying.iter().take(NAMED) {
            let lead = &data.records[group.lead];
            let name = services::shown(language, lead);
            let cost = money(language, data.key.frame.rates, *cost);
            let text = ui
                .painter()
                .layout_no_wrap(cost.clone(), small.clone(), look.text);
            let size = vec2(19.0 + text.size().x, 14.0_f32.max(text.size().y));
            let (area, item) = ui.allocate_exact_size(size, Sense::hover());
            item.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name} {cost}")));
            let tile = Align2::LEFT_CENTER.anchor_size(area.left_center(), Vec2::splat(14.0));
            let color = services::color(lead, Palette::workspace(ui));
            services::paint_record(ui, tile, lead, name, color);
            let place = Align2::RIGHT_CENTER.anchor_size(area.right_center(), text.size());
            ui.painter().galley(place.min, text, look.text);
            item.on_hover_text(name);
        }
        if paying.len() > NAMED {
            let more = format!("+{}", paying.len() - NAMED);
            ui.label(egui::RichText::new(more).font(small).color(look.muted));
        }
    });
}

/// The page below the total.
pub(super) fn page(ui: &mut Ui, data: Data<'_>, view: &mut View) -> Option<Press> {
    ui.spacing_mut().item_spacing.y = 0.0;
    if data.records.is_empty() {
        let press = cards::callout(ui, 13.0);
        ui.add_space(GAP);
        ui.multiply_opacity(0.5);
        head(ui, "Services", "", false);
        ui.add_space(GAP);
        cards::ghost(ui);
        ui.add_space(GAP);
        cards::ghost(ui);
        return press;
    }
    let mut press = None;
    worth(ui, data, view.scope);
    payments(ui, data, &mut press);
    press = service_list(ui, data, view).or(press);

    ui.add_space(GAP);
    let meta = fill(ui, "{count}M", &[("count", &MONTHS)]);
    head(ui, "Monthly spend history", &meta, false);
    let months = match view.months.take() {
        Some((key, months)) if key == *data.key => months,
        _ => history(data, MONTHS),
    };
    bars(ui, data, &months);
    view.months = Some((*data.key, months));
    ui.add_space(GAP);
    press
}

/// A card for each service. The ones without a record in use are folded away.
fn service_list(ui: &mut Ui, data: Data<'_>, view: &mut View) -> Option<Press> {
    let mut press = None;
    let language = desktop_locale::language(ui);
    let groups = &data.overview.groups;
    let split = groups.partition_point(|group| !group.ended);
    let (live, ended) = groups.split_at(split);
    let records = data.records.len();
    let gaps: [(&str, &dyn std::fmt::Display); 2] =
        [("services", &live.len()), ("records", &records)];
    let meta = language.fill("{services} services · {records} records", &gaps);
    if head(ui, "Services", &meta, true) {
        press = Some(Press::Add);
    }
    for group in live {
        ui.add_space(GAP);
        press = service(ui, data, group, view).or(press);
    }
    if !ended.is_empty() {
        ui.add_space(GAP);
        ended_services(ui, data, ended, &mut view.ended);
        let open = view.ended;
        for group in ended.iter().filter(|_| open) {
            ui.add_space(GAP);
            press = service(ui, data, group, view).or(press);
        }
    }
    press
}

/// The name of a part of the page. Returns true to add a record.
fn head(ui: &mut Ui, title: &str, meta: &str, add: bool) -> bool {
    let look = Look::of(ui);
    ui.add_space(GAP);
    let (title_font, small) = (bold_font(ui, 10.0), font(ui, 9.0));
    let area = line(ui, if add { 20.0 } else { title_font.size * 1.3 });
    let mut right = area.right_center();
    let mut pressed = false;
    if add {
        let button = Align2::RIGHT_CENTER.anchor_size(right, Vec2::splat(20.0));
        let id = ui.make_persistent_id("add-subscription");
        let name = phrase(ui, "Add subscription");
        let response = ui.interact(button, id, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let lit = response.hovered() || response.has_focus();
        let (ink, edge) = if lit {
            (look.text, look.line(0.32))
        } else {
            (look.muted, look.line(0.14))
        };
        let edge = if response.has_focus() {
            Stroke::new(1.5, look.accent)
        } else {
            Stroke::new(1.0, edge)
        };
        let painter = ui.painter();
        painter.rect_stroke(button, 6, edge, StrokeKind::Inside);
        let sign = Rect::from_center_size(button.center(), Vec2::splat(11.0));
        icons::paint(painter, icons::PLUS, sign, ink);
        pressed = response.on_hover_text(name).clicked();
        right.x = button.left() - 8.0;
    }
    let room = right.x - area.left();
    let end = Align2::RIGHT_CENTER;
    let meta = drawer::text(ui, right, end, meta, small, look.muted, room * 0.7);
    let title = phrase(ui, title);
    let width = meta.left() - 8.0 - area.left();
    let left = Align2::LEFT_CENTER;
    let at = area.left_center();
    let shown = drawer::text(ui, at, left, title, title_font, look.text, width);
    let label = ui.interact(shown, ui.make_persistent_id(title), Sense::hover());
    label.widget_info(|| WidgetInfo::labeled(Role::Heading, true, title));
    pressed
}

/// What the usage would have cost at API prices, against what was paid.
fn worth(ui: &mut Ui, data: Data<'_>, scope: Scope) {
    let overview = data.overview;
    let value = match scope {
        Scope::Month => overview.month_worth,
        Scope::Year => overview.year_worth,
        // The usage of earlier years isn't added up by service.
        Scope::All => {
            let first = overview.since.map(|day| day.year());
            overview
                .year_worth
                .filter(|_| first == Some(data.key.today.year()))
        }
    };
    let Some(value) = value else { return };
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let small = font(ui, 9.0);
    let area = line(ui, scaled(ui, 43.0));
    let color = if value.multiple() >= 1.0 {
        Palette::workspace(ui).success()
    } else {
        look.text
    };
    let multiple = value.multiple_text();
    let (above, below) = (area.top() + scaled(ui, 10.0), area.top() + scaled(ui, 24.0));
    let end = Align2::RIGHT_CENTER;
    let at = pos2(area.right(), above - 1.0);
    let figure = bold_font(ui, 15.0);
    let strong = drawer::text(ui, at, end, &multiple, figure, color, area.width());
    let caption = language.phrase("value multiple");
    let at = pos2(area.right(), below);
    let right = drawer::text(
        ui,
        at,
        end,
        caption,
        small.clone(),
        look.muted,
        area.width(),
    );
    let width = strong.left().min(right.left()) - 10.0 - area.left();
    let start = Align2::LEFT_CENTER;
    let title = language.phrase("Usage at API prices");
    let at = pos2(area.left(), above);
    drawer::text(ui, at, start, title, small, look.muted, width);
    let usage = money(language, data.key.frame.rates, value.usage.usd);
    let partial = cards::partial(language, value.usage);
    let usage = format!("{usage} {partial}");
    let at = pos2(area.left(), below);
    let usage_font = font(ui, 11.0);
    drawer::text(
        ui,
        at,
        start,
        usage.trim_end(),
        usage_font,
        look.text,
        width,
    );
    let text = format!("{title} {} {multiple} {caption}", usage.trim_end());
    describe(ui, area, "subscriptions-worth", &text);
}

/// The next 30 days as a line, with the first payments below it.
fn payments(ui: &mut Ui, data: Data<'_>, press: &mut Option<Press>) {
    let entries = &data.overview.upcoming;
    if entries.is_empty() {
        return;
    }
    let language = desktop_locale::language(ui);
    let total = money(language, data.key.frame.rates, data.overview.upcoming_usd);
    let meta = language.fill("Next 30d: {total}", &[("total", &total)]);
    head(ui, "Upcoming renewals", &meta, false);
    ui.add_space(GAP);
    upcoming::runway(ui, entries, data);
    ui.add_space(6.0);
    for entry in entries.iter().take(PAYMENTS) {
        let edge = Stroke::new(1.0, Look::of(ui).line(0.06));
        let top = ui.cursor().top() + 0.5;
        ui.painter().hline(ui.max_rect().x_range(), top, edge);
        ui.add_space(1.0);
        let id = ("subscriptions-payment", entry.record);
        let row = drawer::click_row(ui, id, PAYMENT, "");
        let area = row.rect.shrink2(drawer::INSET);
        let name = paint_payment(ui, area, entry, true, [11.0, 9.0, 12.0], data);
        row.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
        if row.clicked() {
            *press = Some(Press::Open(entry.record));
        }
    }
    ui.add_space(4.5);
}

/// One service: what it costs, and each of its records.
fn service(ui: &mut Ui, data: Data<'_>, group: &Group, view: &mut View) -> Option<Press> {
    let look = Look::of(ui);
    let color = services::color(&data.records[group.lead], Palette::workspace(ui));
    let frame = egui::Frame::new()
        .fill(look.overlay(0.035))
        .stroke(Stroke::new(1.0, look.line(0.08)))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(EDGE as i8 - 1, 0));
    let shown = ui.push_id(&group.key, |ui| {
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            if group.ended {
                ui.multiply_opacity(0.6);
            }
            service_head(ui, data, group, color);
            let mut press = None;
            let folded = cards::folded(group);
            let (shown, ended) = group.records.split_at(group.records.len() - folded);
            for member in shown {
                if record(ui, data, group, member, color) {
                    press = Some(Press::Open(member.record));
                }
            }
            if folded > 0 {
                let open = view.unfolded.contains(&group.key);
                let title = fill(ui, "{count} ended", &[("count", &folded)]);
                let title = egui::RichText::new(title).font(font(ui, 9.0));
                let title = title.color(look.muted);
                let id = ui.make_persistent_id("ended");
                let toggle = rows::disclosure(ui, id, None, title, "", "", open, scaled(ui, 27.0));
                if toggle.clicked() && !view.unfolded.remove(&group.key) {
                    view.unfolded.insert(group.key.clone());
                }
                for member in ended.iter().filter(|_| open) {
                    if record(ui, data, group, member, color) {
                        press = Some(Press::Open(member.record));
                    }
                }
            }
            ui.add_space(4.0);
            press
        })
    });
    shown.inner.inner
}

fn service_head(ui: &mut Ui, data: Data<'_>, group: &Group, color: Color32) {
    let language = desktop_locale::language(ui);
    let look = Look::of(ui);
    let money = |usd| money(language, data.key.frame.rates, usd);
    let lead = &data.records[group.lead];
    let name = services::shown(language, lead);
    let area = line(ui, scaled(ui, HEAD));
    let tile = Rect::from_min_size(
        area.min + vec2(0.0, scaled(ui, HEAD) / 2.0 - 13.0),
        Vec2::splat(28.0),
    );
    services::paint_record(ui, tile, lead, name, color);
    let mut facts = Vec::new();
    if group.accounts > 1 {
        facts.push(language.fill("{count} accounts", &[("count", &group.accounts)]));
    }
    if let Some(value) = group.worth() {
        let multiple = value.multiple_text();
        let multiple = multiple.trim_end_matches('×');
        facts.push(language.fill("{multiple}× value", &[("multiple", &multiple)]));
    }
    // An unavailable total is worth showing. Nothing to pay is not.
    let monthly = group.monthly != 0.0;
    if monthly && group.paid != 0.0 {
        facts.push(language.fill("{total} to date", &[("total", &money(group.paid))]));
    }
    let (price, unit) = if monthly {
        (money(group.monthly), format!("/ {}", language.phrase("mo")))
    } else if group.paid != 0.0 {
        (money(group.paid), language.phrase("to date").to_owned())
    } else {
        (String::new(), String::new())
    };
    let facts = facts.join(" · ");
    let middle = tile.center().y;
    let right = pos2(area.right(), middle);
    let start = cards::reading(ui, right, &price, 13.0, (&unit, false));
    let left = tile.right() + 10.0;
    let width = start - 10.0 - left;
    let at = Align2::LEFT_CENTER;
    let (above, below) = if facts.is_empty() {
        (middle, middle)
    } else {
        (middle - scaled(ui, 7.0), middle + scaled(ui, 6.0))
    };
    let title = bold_font(ui, 12.0);
    drawer::text(ui, pos2(left, above), at, name, title, look.text, width);
    let small = font(ui, 9.0);
    drawer::text(ui, pos2(left, below), at, &facts, small, look.muted, width);
    let text = format!("{name} {facts} {price} {unit}");
    describe(ui, area, "head", text.trim_end());
}

/// The date of a plan that matters next, or what a balance still holds.
fn detail(language: Language, record: &Record, data: Data<'_>) -> String {
    let today = data.key.today;
    if let Some(date) = cards::plan_date(language, record, today) {
        return date;
    }
    let code = &record.terms.currency;
    let price = |code: &str, minor| currency::spoken_price(language, code, minor);
    let mut parts = Vec::new();
    if let Some(reading) = data.balance(record) {
        let left = price(&reading.currency, reading.balance);
        parts.push(language.fill("Balance {balance}", &[("balance", &left)]));
        let days = reading.runs_out.map(|day| (day - today).num_days());
        parts.extend(days.map(|days| language.fill("~{days} days left", &[("days", &days)])));
    } else if record.kind == super::subscriptions::Kind::TopUp {
        let month = price(code, record.topped_up_in_month(today));
        parts.push(language.fill("{total} this month", &[("total", &month)]));
        let last = record.payments().iter().map(|entry| entry.date).max();
        let last = last.map(|day| language.named_date(day, today));
        parts.extend(last.map(|date| language.fill("last {date}", &[("date", &date)])));
    }
    parts.join(" · ")
}

fn record(ui: &mut Ui, data: Data<'_>, group: &Group, member: &Member, color: Color32) -> bool {
    let record = &data.records[member.record];
    let caution = Palette::workspace(ui).caution();
    let muted = Look::of(ui).muted;
    let note = limit_settings::account_label(ui.ctx(), record.note.trim()).into_owned();
    let mut lines = Vec::new();
    if !note.is_empty() {
        lines.push((note.as_str(), muted));
    }
    if services::needs_account(record, data.accounts) {
        lines.push((phrase(ui, "Account not found · needs re-linking"), caution));
    }
    let height = ROW + LINE * lines.len() as f32;
    let row = drawer::click_row(ui, &record.id, height, "");
    if !drawer::row_shown(ui, &row) {
        return row.clicked();
    }
    let language = desktop_locale::language(ui);
    let text = cards::row_text(ui, data, group, member.record, member.status);
    let detail = detail(language, record, data);
    let mut label = vec![text.title.as_str()];
    label.extend(text.tags.iter().map(String::as_str));
    label.extend([&detail, &text.price, &text.unit].map(String::as_str));
    label.extend(lines.iter().map(|(line, _)| *line));
    let label = label.join(" ");
    row.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let state = ui.scope(|ui| {
        if matches!(member.status, Status::Ended | Status::Scheduled) {
            ui.multiply_opacity(0.5);
        }
        let mut area = row.rect.shrink2(drawer::INSET);
        area.set_height(scaled(ui, ROW));
        let middle = area.right_center();
        let center = middle - vec2(11.0, 0.0);
        let state = cards::ring(ui, data, record, member.status, text.days, color, center);
        let end = Align2::RIGHT_CENTER;
        let (small, width) = (font(ui, 9.0), area.width());
        let at = middle - vec2(30.0, -0.5);
        let unit = drawer::text(ui, at, end, &text.unit, small.clone(), muted, width);
        let at = pos2(unit.left() - 3.0, middle.y);
        let price = Look::of(ui).text;
        let price = drawer::text(ui, at, end, &text.price, font(ui, 11.0), price, width);
        area.max.x = price.left() - 9.0;
        let urgent = text.days.is_some_and(|days| days <= SOON);
        let quiet = if urgent { caution } else { muted };
        let sizes = [11.0, 9.0];
        cards::caption_in(ui, area, &text.title, &text.tags, (&detail, quiet), sizes);
        for (index, (line, color)) in lines.iter().enumerate() {
            let y = area.top() + scaled(ui, ROW + LINE * index as f32) + 1.0;
            let at = pos2(area.left(), y);
            let left = Align2::LEFT_CENTER;
            drawer::text(ui, at, left, line, small.clone(), *color, width);
        }
        state
    });
    row.on_hover_text(state.inner).clicked()
}

/// Folds the services without a record in use away under their logos.
fn ended_services(ui: &mut Ui, data: Data<'_>, ended: &[Group], open: &mut bool) {
    const TILE: f32 = 14.0;
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let title = language.fill("{count} ended", &[("count", &ended.len())]);
    let id = ui.make_persistent_id("ended-services");
    let (_, area) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, FOLD)));
    let response = ui.interact(area, id, Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    response.widget_info(|| WidgetInfo::labeled(Role::DisclosureTriangle, true, &title));
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_expanded(*open));
    let edge = if response.has_focus() {
        Stroke::new(1.5, look.accent)
    } else {
        Stroke::new(1.0, look.line(0.1))
    };
    ui.painter().rect_stroke(area, 12, edge, StrokeKind::Inside);
    let at = pos2(area.left() + EDGE, area.center().y);
    let mut tile = Align2::LEFT_CENTER.anchor_size(at, Vec2::splat(TILE));
    for (index, group) in ended.iter().take(NAMED).enumerate() {
        if index > 0 {
            // A gap in the window's colour keeps the tiles apart.
            let gap = ui.visuals().panel_fill;
            ui.painter()
                .rect_filled(tile.expand(1.5), TILE * 0.28 + 1.5, gap);
        }
        let lead = &data.records[group.lead];
        let color = services::color(lead, Palette::workspace(ui));
        let name = services::shown(language, lead);
        services::paint_record(ui, tile, lead, name, color);
        tile = tile.translate(vec2(TILE * 0.7, 0.0));
    }
    let mut left = tile.left() + TILE * 0.3;
    let start = Align2::LEFT_CENTER;
    let middle = area.center().y;
    if ended.len() > NAMED {
        let more = format!("+{}", ended.len() - NAMED);
        let at = pos2(left + 3.0, middle);
        let small = font(ui, 9.0);
        left = drawer::text(ui, at, start, &more, small, look.muted, area.width()).right();
    }
    let ink = if response.hovered() {
        look.text
    } else {
        look.muted
    };
    let at = pos2(left + 8.0, middle);
    let room = area.right() - EDGE - 20.0 - at.x;
    drawer::text(ui, at, start, &title, font(ui, 10.0), ink, room);
    let arrow = if *open {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    let at = pos2(area.right() - EDGE - 6.0, middle);
    let at = Rect::from_center_size(at, Vec2::splat(12.0));
    icons::paint(ui.painter(), arrow, at, look.muted);
}

/// Each month's share of what was running, by service.
fn bars(ui: &mut Ui, data: Data<'_>, months: &[Month]) {
    const HEIGHT: f32 = 104.0;
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    ui.add_space(4.0);
    let area = line(ui, HEIGHT);
    let peak = months.iter().map(|month| month.total(Mode::Amortized));
    let peak = peak.fold(0.0, f64::max);
    let small = font(ui, 8.0);
    let slot = (area.width() + 4.0) / months.len() as f32;
    let track = Rect::from_min_max(
        area.min + vec2(0.0, scaled(ui, 17.0)),
        area.max - vec2(0.0, small.size * 1.2 + 6.0),
    );
    let columns = months.iter().enumerate().map(|(index, month)| {
        let left = area.left() + slot * index as f32;
        let column = Rect::from_x_y_ranges(left..=left + slot - 4.0, area.y_range());
        let id = ui.make_persistent_id(("subscriptions-month", month.start));
        let response = ui.interact(column, id, Sense::hover());
        let total = month.total(Mode::Amortized);
        let value = if total == 0.0 {
            String::new()
        } else {
            money(language, data.key.frame.rates, total)
        };
        let name = format!("{} {value}", language.month(month.start));
        response.widget_info(|| WidgetInfo::labeled(Role::Label, true, name.trim_end()));
        (column, response.hovered(), value)
    });
    let columns: Vec<_> = columns.collect();
    let hovered = columns.iter().position(|(_, hovered, _)| *hovered);
    let last = months.len() - 1;
    let palette = Palette::workspace(ui);
    for (index, (month, (column, _, value))) in months.iter().zip(&columns).enumerate() {
        let painter = ui.painter();
        let current = index == last;
        let ink = if current { look.text } else { look.muted };
        let number = month.start.month().to_string();
        let at = column.center_bottom();
        painter.text(at, Align2::CENTER_BOTTOM, number, small.clone(), ink);
        if index == hovered.unwrap_or(last) {
            // The first and the last value stay inside the chart.
            let text = painter.layout_no_wrap(value.clone(), small.clone(), look.text);
            let left = column.center().x - text.size().x / 2.0;
            let left = left.min(area.right() - text.size().x).max(area.left());
            painter.galley(pos2(left, area.top()), text, look.text);
        }
        let lit = current || hovered == Some(index);
        let width = column.width().min(22.0);
        let mut parts: Vec<_> = data
            .overview
            .groups
            .iter()
            .zip(&month.amortized)
            .filter(|(_, cost)| cost.is_finite() && **cost > 0.0)
            .collect();
        // The service that was recorded first is at the bottom, as in Javis.
        parts.sort_by_key(|(group, _)| group.records.iter().map(|member| member.record).min());
        let mut bottom = track.bottom();
        for (place, (group, cost)) in parts.iter().enumerate() {
            let height = (*cost / peak) as f32 * track.height();
            let gap = if place > 0 { 1.0 } else { 0.0 };
            let part = Rect::from_center_size(
                pos2(column.center().x, bottom - height / 2.0),
                vec2(width, height),
            );
            let part = part.with_max_y((part.bottom() - gap).max(part.top() + 0.5));
            let round = |end: bool| if end { 3 } else { 0 };
            let (first, top) = (place == 0, place == parts.len() - 1);
            let corners = egui::CornerRadius {
                nw: round(top),
                ne: round(top),
                sw: round(first),
                se: round(first),
            };
            let color = services::color(&data.records[group.lead], palette);
            let color = services::fill(ui, color).gamma_multiply(if lit { 1.0 } else { 0.72 });
            ui.painter().rect_filled(part, corners, color);
            bottom -= height;
        }
    }
}

#[cfg(test)]
#[path = "billing_widget/tests.rs"]
mod tests;
