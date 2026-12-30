//! The Subscriptions page: headline figures, one card for each service and the empty state.

use super::appearance::Palette;
use super::billing_services as services;
use super::billing_summary::{Cost, Data, Filter, Group, Key, Sort};
use super::dashboard_drawer as drawer;
use super::subscriptions::{Interval, Record, Status, Terms};
use super::{currency, data_card, data_card_frame, limit_settings, theme};
use crate::desktop_locale::{self, Language, Text, fill, phrase};
use crate::desktop_look::{Look, bold, bold_font, font, heavy_font, icons, rows, scaled};
use chrono::Datelike;
use eframe::egui::{
    self, Align2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use std::collections::BTreeSet;
use std::f32::consts::TAU;

/// The space between two cards.
pub(super) const GAP: f32 = 14.0;
/// The heights of a service card's parts, which place the cards in columns.
const HEAD: f32 = 63.0;
const VALUE: f32 = 37.0;
const ROW: f32 = 50.0;
/// What a row without its account has below its detail.
const LOST: f32 = 14.0;
const FOLD: f32 = 33.0;
/// Renewals this close, in days, stand out.
pub(super) const SOON: i64 = 3;
/// The narrowest a column of service cards gets.
const CARD: f32 = 320.0;

/// What a press on the page asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Add,
    Open(usize),
}

/// How the services are listed.
#[derive(Default)]
pub(super) struct View {
    filter: Filter,
    sort: Sort,
    /// Services whose ended records are unfolded.
    unfolded: BTreeSet<String>,
    /// The listed groups and each filter's count, kept until something they depend on changes.
    listed: Option<(ListKey, Counts, Vec<usize>)>,
}

type ListKey = (Key, Filter, Sort);
type Counts = [usize; Filter::EACH.len()];

impl View {
    pub(super) fn filtered(filter: Filter) -> Self {
        Self {
            filter,
            ..Self::default()
        }
    }
}

/// A total in the display currency, in whole units.
pub(super) fn money(language: Language, rates: currency::BillingRates, usd: f64) -> String {
    if usd.is_finite() {
        rates.display().whole_cost(language, usd)
    } else {
        language.phrase("Unavailable").into()
    }
}

/// What stands after a total that lacks some prices.
pub(super) fn partial(language: Language, usage: Cost) -> &'static str {
    if usage.partial {
        language.phrase("(partial)")
    } else {
        ""
    }
}

pub(super) fn days_text(language: Language, days: i64) -> String {
    match days {
        0 => language.phrase("today").into(),
        days => language.fill("{days}d left", &[("days", &days)]),
    }
}

/// A day to come and how far away it is.
pub(super) fn dated(
    language: Language,
    day: chrono::NaiveDate,
    today: chrono::NaiveDate,
) -> String {
    let left = days_text(language, (day - today).num_days());
    format!("{} · {left}", language.named_date(day, today))
}

/// When a plan starts, renews, ends or ended.
pub(super) fn plan_date(
    language: Language,
    record: &Record,
    today: chrono::NaiveDate,
) -> Option<String> {
    let (text, day) = match record.status(today) {
        Status::TopUp => return None,
        Status::Scheduled => ("Starts {date}", record.scheduled_start(today)),
        Status::Active => ("renews {date}", record.covered_until(today)),
        Status::Cancelling => ("ends {date}", record.covered_until(today)),
        Status::Ended => ("Ended {date}", record.ends()),
    };
    Some(language.fill(text, &[("date", &language.named_date(day?, today))]))
}

/// The unit a price is quoted for, such as "mo" or "3 mo".
pub(super) fn cadence(language: Language, terms: &Terms) -> String {
    let unit = language.phrase(match terms.interval {
        Interval::Month => "mo",
        Interval::Year => "yr",
    });
    match terms.interval_count {
        1 => unit.into(),
        count => language.fill("{count} {unit}", &[("count", &count), ("unit", &unit)]),
    }
}

/// The name of a record's account, with emails masked when that setting is on.
pub(super) fn account_name(ui: &Ui, record: &Record, data: Data<'_>) -> String {
    let name = if record.bound() {
        let account = services::matched(record, data.accounts);
        let binding = account
            .map(|account| &account.binding)
            .filter(|binding| record.binding.is_empty() || !binding.profile_name.is_empty())
            .unwrap_or(&record.binding);
        // The name on this computer isn't in the record.
        let shown = account.and_then(|account| account.shown.clone());
        shown.unwrap_or_else(|| services::label(desktop_locale::language(ui), binding))
    } else {
        record.custom_account_name.trim().to_owned()
    };
    limit_settings::account_label(ui.ctx(), &name).into_owned()
}

/// What a payment is listed under, and its service when that is not the title. Accounts of one
/// service are told apart by name.
pub(super) fn payment_name(ui: &Ui, index: usize, data: Data<'_>) -> (String, Option<String>) {
    let record = &data.records[index];
    let group = &data.overview.groups[data.overview.group_of[index]];
    let service = services::shown(desktop_locale::language(ui), record).to_owned();
    let named = !record.bound() && !record.is_custom() && !record.custom_account_name.is_empty();
    if !named && group.accounts <= 1 {
        return (service, None);
    }
    let name = match account_name(ui, record, data) {
        name if name.is_empty() => {
            limit_settings::account_label(ui.ctx(), record.note.trim()).into_owned()
        }
        name => name,
    };
    if name.is_empty() || name == service {
        (service, None)
    } else {
        (name, Some(service))
    }
}

/// A name with its tags over one line of detail, as wide as `area`.
pub(super) fn caption(ui: &Ui, area: Rect, title: &str, tags: &[String], detail: (&str, Color32)) {
    caption_in(ui, area, title, tags, detail, [12.0, 10.5]);
}

/// The same with the name and the detail in these sizes.
pub(super) fn caption_in(
    ui: &Ui,
    area: Rect,
    title: &str,
    tags: &[String],
    detail: (&str, Color32),
    sizes: [f32; 2],
) {
    let look = Look::of(ui);
    let (small, painter) = (font(ui, 9.0), ui.painter());
    let tags: Vec<_> = tags
        .iter()
        .map(|tag| painter.layout_no_wrap(tag.clone(), small.clone(), look.muted))
        .collect();
    let taken: f32 = tags.iter().map(|tag| tag.size().x + 16.0).sum();
    let width = (area.width() - taken).max(area.width() * 0.4);
    let middle = area.center().y;
    let line = if detail.0.is_empty() {
        middle
    } else {
        middle - scaled(ui, 8.0)
    };
    let (left, at) = (area.left(), Align2::LEFT_CENTER);
    let name = pos2(left, line);
    let name = drawer::text(ui, name, at, title, font(ui, sizes[0]), look.text, width);
    let mut start = name.right() + 6.0;
    for tag in tags {
        let rect = at.anchor_size(pos2(start, line + 0.5), tag.size() + vec2(10.0, 3.0));
        if rect.right() > area.right() + 0.5 {
            break;
        }
        let outline = Stroke::new(1.0, look.line(0.16));
        painter.rect_stroke(rect, 4, outline, StrokeKind::Inside);
        let text = Align2::CENTER_CENTER.anchor_size(rect.center(), tag.size());
        painter.galley(text.min, tag, look.muted);
        start = rect.right() + 6.0;
    }
    let (detail, color) = detail;
    let below = pos2(left, middle + scaled(ui, 7.0));
    let width = area.width();
    drawer::text(ui, below, at, detail, font(ui, sizes[1]), color, width);
}

/// Text at the end of a row. Returns where it starts.
pub(super) fn ending(
    ui: &Ui,
    right: egui::Pos2,
    text: &str,
    font: egui::FontId,
    color: Color32,
) -> f32 {
    let at = Align2::RIGHT_CENTER;
    drawer::text(ui, right, at, text, font, color, f32::INFINITY).left()
}

/// A figure over a smaller note at the end of a row. Returns where it starts.
pub(super) fn reading(
    ui: &Ui,
    right: egui::Pos2,
    value: &str,
    size: f32,
    note: (&str, bool),
) -> f32 {
    let look = Look::of(ui);
    let (note, urgent) = note;
    let color = if urgent {
        Palette::workspace(ui).caution()
    } else {
        look.muted
    };
    let (value_at, note_at) = if note.is_empty() {
        (0.0, 0.0)
    } else {
        (scaled(ui, 8.0), scaled(ui, 6.5))
    };
    let value_at = right - vec2(0.0, value_at);
    let left = ending(ui, value_at, value, bold_font(ui, size), look.text);
    let note = ending(ui, right + vec2(0.0, note_at), note, font(ui, 9.0), color);
    left.min(note)
}

/// Gives painted text to a screen reader.
pub(super) fn describe(ui: &Ui, rect: Rect, id: &str, text: &str) -> egui::Response {
    let response = ui.interact(rect, ui.make_persistent_id(id), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    response
}

/// One of the headline figures.
struct Figure {
    label: &'static str,
    value: String,
    unit: String,
    note: String,
    good: bool,
}

impl Figure {
    /// The first figure of the page is larger than the others.
    fn paint(&self, ui: &Ui, rect: Rect, first: bool) {
        let look = Look::of(ui);
        let palette = Palette::workspace(ui);
        let window = ui.ctx().viewport_rect().width();
        let label = phrase(ui, self.label).to_uppercase();
        let (left, width, at) = (rect.left(), rect.width(), Align2::LEFT_CENTER);
        // Like in Javis, only the text around these figures follows the text size.
        let face = bold_font(ui, 0.0).family;
        let (font_, value_y, note_y) = if first {
            let size = (window * 0.026).clamp(26.0, 34.0);
            (egui::FontId::new(size, face), 34.0, 60.0)
        } else {
            let size = (window * 0.0155).clamp(16.0, 22.0);
            (egui::FontId::new(size, face), 29.0, 50.0)
        };
        let small = |ui: &Ui, y: f32, text: &str, size: f32| {
            let place = pos2(left, rect.top() + scaled(ui, y));
            drawer::text(ui, place, at, text, font(ui, size), look.muted, width);
        };
        let title = (font(ui, 10.0), scaled(ui, 0.6));
        let top = pos2(left, rect.top() + scaled(ui, 7.0));
        drawer::spaced(ui, top, at, &label, title, look.muted, width);
        small(ui, note_y, &self.note, 10.5);
        let color = if self.good {
            palette.success()
        } else {
            look.text
        };
        let place = pos2(left, rect.top() + scaled(ui, value_y));
        let value = drawer::text(ui, place, at, &self.value, font_, color, width);
        let unit = value.right_bottom() + vec2(4.0, -value.height() * 0.16);
        let at = Align2::LEFT_BOTTOM;
        let left_over = rect.right() - unit.x;
        drawer::text(
            ui,
            unit,
            at,
            &self.unit,
            font(ui, 12.0),
            look.muted,
            left_over,
        );
        let text = [&label, &self.value, &self.unit, &self.note];
        let text = text.into_iter().filter(|text| !text.is_empty());
        let text = text.map(String::as_str).collect::<Vec<_>>().join(" ");
        // A narrow window cuts the note off.
        describe(ui, rect, self.label, &text).on_hover_text(&self.note);
    }
}

fn add_button(ui: &mut Ui) -> bool {
    ui.spacing_mut().interact_size.y = 28.0;
    let font = bold_font(ui, 11.5);
    rows::outlined_button(ui, icons::PLUS, "Add subscription", font, None).clicked()
}

/// The headline figures and the Add button.
pub(super) fn kpis(ui: &mut Ui, data: Data<'_>) -> Option<Press> {
    let language = desktop_locale::language(ui);
    let rates = data.key.frame.rates;
    let overview = data.overview;
    let money = |usd| money(language, rates, usd);
    let year = data.key.today.year();
    let figure = |label, value, note| Figure {
        label,
        value,
        unit: String::new(),
        note,
        good: false,
    };
    let monthly = Figure {
        unit: format!("/ {}", language.phrase("mo")),
        ..figure("MONTHLY SPEND", money(overview.monthly), {
            let year = money(overview.monthly * 12.0);
            let year = language.fill("≈ {total} / yr", &[("total", &year)]);
            if overview.estimated {
                format!(
                    "{year} · {}",
                    language.phrase(super::billing_summary::ESTIMATED)
                )
            } else {
                year
            }
        })
    };
    let mut figures = vec![figure(
        "Paid this year",
        money(overview.paid_this_year),
        language.fill("{year} so far, top-ups included", &[("year", &year)]),
    )];
    if let Some(since) = overview.since {
        let date = language.month(since);
        figures.push(figure(
            "Paid to date",
            money(overview.paid),
            language.fill("since {date}", &[("date", &date)]),
        ));
    }
    if let Some(value) = overview.year_worth.or(overview.month_worth) {
        let (span, month) = match overview.year_worth {
            Some(_) => (
                language.fill("{year} so far at API prices", &[("year", &year)]),
                overview.month_worth.map(|month| {
                    let multiple = month.multiple_text();
                    language.fill("This month {multiple}", &[("multiple", &multiple)])
                }),
            ),
            None => (language.phrase("This month at API prices").into(), None),
        };
        figures.push(Figure {
            unit: partial(language, value.usage).into(),
            ..figure("Usage at API prices", money(value.usage.usd), span)
        });
        figures.push(Figure {
            good: value.multiple() >= 1.0,
            ..figure(
                "value multiple",
                value.multiple_text(),
                month.unwrap_or_default(),
            )
        });
    }

    let width = ui.available_width();
    let (_, first) = ui.allocate_space(vec2(width, scaled(ui, 67.0)));
    let corner = egui::UiBuilder::new().max_rect(first);
    let corner = corner.layout(egui::Layout::right_to_left(egui::Align::Min));
    let mut corner = ui.new_child(corner);
    let press = add_button(&mut corner).then_some(Press::Add);
    let mut lead = first;
    lead.set_right((corner.min_rect().left() - 16.0).max(first.left()));
    monthly.paint(ui, lead, true);
    let columns = if lead.width() < 400.0 { 2 } else { 4 };
    for row in figures.chunks(columns) {
        ui.add_space(GAP);
        let (_, area) = ui.allocate_space(vec2(width, scaled(ui, 57.0)));
        let share = lead.width() / columns as f32;
        for (index, figure) in row.iter().enumerate() {
            let left = area.left() + index as f32 * share;
            let mut cell = Rect::from_min_size(pos2(left, area.top()), vec2(share, area.height()));
            if index > 0 {
                let line = Stroke::new(1.0, drawer::line(ui));
                ui.painter().vline(left, cell.y_range(), line);
                cell.min.x += 17.0;
            }
            cell.max.x -= 16.0;
            figure.paint(ui, cell, false);
        }
    }
    press
}

/// The services with their filters, or an invitation to add the first one.
pub(super) fn list(ui: &mut Ui, data: Data<'_>, view: &mut View) -> Option<Press> {
    if data.records.is_empty() {
        return empty(ui);
    }
    let groups = &data.overview.groups;
    let (counts, order) = match view.listed.take() {
        Some((key, counts, order)) if key == (*data.key, view.filter, view.sort) => (counts, order),
        _ => {
            let counts = Filter::EACH.map(|(filter, _)| {
                groups
                    .iter()
                    .filter(|group| filter.matches(group, data.records))
                    .count()
            });
            // A filter without matches has no button, so it stops applying.
            if Filter::EACH
                .iter()
                .zip(counts)
                .any(|((filter, _), count)| *filter == view.filter && count == 0)
            {
                view.filter = Filter::All;
            }
            let order = view.sort.order(data.overview, view.filter, data.records);
            (counts, order)
        }
    };
    let listed = (*data.key, view.filter, view.sort);

    let filters: Vec<_> = Filter::EACH
        .into_iter()
        .zip(counts)
        .filter(|((filter, _), count)| *filter == Filter::All || *count > 0)
        .map(|((filter, name), count)| {
            let language = desktop_locale::language(ui);
            let name = match filter {
                Filter::All => language.text(Text::DashboardAttributionAll).to_owned(),
                _ => format!("{} {count}", language.phrase(name)),
            };
            (filter, name)
        })
        .collect();
    let filters: Vec<_> = filters
        .iter()
        .map(|(filter, name)| (*filter, name.as_str()))
        .collect();
    let sorts = [
        (Sort::Cost, "Cost"),
        (Sort::Next, "Next charge"),
        (Sort::Name, "Name"),
    ];
    let sorts = sorts.map(|(sort, name)| (sort, phrase(ui, name)));
    rows::strip_row(ui, 10.0, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        ui.add_space(2.0);
        ui.label(bold(ui, phrase(ui, "Services")).size(scaled(ui, 12.0)));
        let live = groups.iter().filter(|group| !group.ended).count();
        let count = data.records.len();
        let gaps: [(&str, &dyn std::fmt::Display); 2] = [("services", &live), ("records", &count)];
        let meta = fill(ui, "{services} services · {records} records", &gaps);
        ui.label(
            RichText::new(meta)
                .size(scaled(ui, 11.0))
                .color(Look::of(ui).muted),
        );
        let width =
            |ui: &Ui, names: &mut dyn Iterator<Item = &str>| rows::segments_width(ui, 10.0, names);
        let sizes = [
            width(ui, &mut filters.iter().map(|(_, name)| *name)),
            width(ui, &mut sorts.iter().map(|(_, name)| *name)),
        ];
        rows::push_right(ui, sizes[0] + 8.0 + sizes[1] + 2.0);
        rows::segments(ui, 10.0, &mut view.filter, &filters);
        rows::segments(ui, 10.0, &mut view.sort, &sorts);
    });
    ui.add_space(12.0);

    let columns = (((ui.available_width() + GAP) / (CARD + GAP)) as usize).clamp(1, 3);
    let heights: Vec<_> = order
        .iter()
        .map(|&index| height(data, &groups[index], view) + GAP)
        .collect();
    let starts = balance(&heights, columns);
    let mut press = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, 0.0);
        ui.columns(columns, |columns| {
            for (place, ui) in columns.iter_mut().enumerate() {
                let from = starts.get(place).copied().unwrap_or(order.len());
                let to = starts.get(place + 1).copied().unwrap_or(order.len());
                for &index in &order[from..to] {
                    let group = &groups[index];
                    press = ui
                        .push_id(&group.key, |ui| card(ui, data, group, view))
                        .inner
                        .or(press);
                    ui.add_space(GAP);
                }
            }
        });
    });
    view.listed = Some((listed, counts, order));
    press
}

/// Where each column starts when `heights` fill at most `count` of them from top to bottom, and
/// the tallest is as short as possible.
fn balance(heights: &[f32], count: usize) -> Vec<usize> {
    let mut limit = 0.0_f32;
    loop {
        let (mut starts, mut filled) = (vec![0], 0.0);
        let mut next = f32::INFINITY;
        for (index, height) in heights.iter().enumerate() {
            if index > 0 && filled + height > limit {
                next = next.min(filled + height);
                starts.push(index);
                filled = 0.0;
            }
            filled += height;
        }
        if starts.len() <= count {
            return starts;
        }
        limit = next;
    }
}

/// The records of a service that fold away because others are still in use.
pub(super) fn folded(group: &Group) -> usize {
    let ended = |member: &&super::billing_summary::Member| member.status == Status::Ended;
    if group.ended {
        0
    } else {
        group.records.iter().filter(ended).count()
    }
}

fn unfolded(group: &Group, view: &View) -> bool {
    view.filter == Filter::Ended || view.unfolded.contains(&group.key)
}

fn row_height(data: Data<'_>, index: usize) -> f32 {
    if services::needs_account(&data.records[index], data.accounts) {
        ROW + LOST
    } else {
        ROW
    }
}

fn height(data: Data<'_>, group: &Group, view: &View) -> f32 {
    let folded = folded(group);
    let hidden = if unfolded(group, view) { 0 } else { folded };
    let rows = &group.records[..group.records.len() - hidden];
    let rows: f32 = rows.iter().map(|row| row_height(data, row.record)).sum();
    let value = if group.worth().is_some() || unpriced(group) {
        VALUE
    } else {
        0.0
    };
    HEAD + value + rows + if folded > 0 { FOLD } else { 0.0 }
}

/// Whether the service was used, but none of it has a price.
fn unpriced(group: &Group) -> bool {
    let usage = group.usage;
    !group.ended
        && group.monthly > 0.0
        && usage.is_some_and(|usage| usage.usd == 0.0 && usage.partial)
}

/// One service: what it costs against what its usage is worth, then each record.
fn card(ui: &mut Ui, data: Data<'_>, group: &Group, view: &mut View) -> Option<Press> {
    let color = services::color(&data.records[group.lead], Palette::workspace(ui));
    let frame = data_card_frame(ui).inner_margin(egui::Margin::symmetric(13, 0));
    let frame = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if group.ended {
            ui.multiply_opacity(0.6);
        }
        card_head(ui, data, group, color);
        card_value(ui, data, group, color);

        let mut press = None;
        let folded = folded(group);
        let (shown, ended) = group.records.split_at(group.records.len() - folded);
        let mut row = |ui: &mut Ui, member: &super::billing_summary::Member, line: bool| {
            if line {
                rule(ui);
            }
            if record_row(ui, data, group, member.record, member.status, color) {
                press = Some(Press::Open(member.record));
            }
        };
        for (index, member) in shown.iter().enumerate() {
            row(ui, member, index > 0);
        }
        if folded > 0 {
            rule(ui);
            let open = unfolded(group, view);
            let id = ui.make_persistent_id("ended");
            let title = RichText::new(fill(ui, "{count} ended", &[("count", &folded)]));
            let title = title.size(scaled(ui, 10.5)).color(Look::of(ui).muted);
            let toggle = rows::disclosure(ui, id, None, title, "", "", open, scaled(ui, FOLD));
            if toggle.clicked() && !view.unfolded.remove(&group.key) {
                view.unfolded.insert(group.key.clone());
            }
            for member in ended.iter().filter(|_| open) {
                row(ui, member, true);
            }
        }
        press
    });
    frame.inner
}

/// A line at the top of the row that follows.
fn rule(ui: &Ui) {
    let line = Stroke::new(1.0, Look::of(ui).line(0.07));
    let top = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), top, line);
}

fn card_head(ui: &mut Ui, data: Data<'_>, group: &Group, color: Color32) {
    let language = desktop_locale::language(ui);
    let rates = data.key.frame.rates;
    let look = Look::of(ui);
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, HEAD)));
    let lead = &data.records[group.lead];
    let name = services::shown(language, lead);
    let tile = Rect::from_min_size(
        rect.min + vec2(0.0, scaled(ui, HEAD) / 2.0 - 17.5),
        vec2(36.0, 36.0),
    );
    services::paint_record(ui, tile, lead, name, color);
    let middle = tile.center().y;
    let mut facts = Vec::new();
    let mut count = |text: &str, count: usize| {
        facts.push(language.fill(text, &[("count", &count)]));
    };
    if group.accounts > 1 {
        count("{count} accounts", group.accounts);
    }
    if group.records.len() > group.accounts {
        count("{count} records", group.records.len());
    }
    if group.paid != 0.0 {
        let total = money(language, rates, group.paid);
        facts.push(language.fill("{total} to date", &[("total", &total)]));
    }
    let facts = facts.join(" · ");
    // An unavailable total is worth showing. Nothing to pay is not.
    let price = if group.monthly == 0.0 {
        String::new()
    } else {
        money(language, rates, group.monthly)
    };
    let unit = if price.is_empty() {
        String::new()
    } else {
        format!("/ {}", language.phrase("mo"))
    };
    let right = pos2(rect.right(), middle);
    let start = reading(ui, right, &price, 16.0, (&unit, false));
    let left = tile.right() + 10.0;
    let width = start - 10.0 - left;
    let at = Align2::LEFT_CENTER;
    let (above, below) = (
        pos2(left, middle - scaled(ui, 7.5)),
        pos2(left, middle + scaled(ui, 9.0)),
    );
    drawer::text(ui, above, at, name, bold_font(ui, 13.0), look.text, width);
    drawer::text(ui, below, at, &facts, font(ui, 10.5), look.muted, width);
    let text = format!("{name} {facts} {price} {unit}");
    describe(ui, rect, "head", text.trim_end());
}

fn card_value(ui: &mut Ui, data: Data<'_>, group: &Group, color: Color32) {
    let language = desktop_locale::language(ui);
    let rates = data.key.frame.rates;
    let look = Look::of(ui);
    let value = group.worth();
    if value.is_none() && !unpriced(group) {
        return;
    }
    let text = value.map_or_else(
        || language.text(Text::NoPricing).to_owned(),
        |value| {
            let paid = money(language, rates, value.paid);
            let usage = money(language, rates, value.usage.usd);
            let partial = partial(language, value.usage);
            let usage = format!("{usage} {partial}");
            let gaps: [(&str, &dyn std::fmt::Display); 2] =
                [("paid", &paid), ("usage", &usage.trim_end())];
            language.fill("Pays {paid} · usage worth {usage}", &gaps)
        },
    );
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, VALUE)));
    let middle = rect.top() + scaled(ui, 18.0);
    let mut start = rect.right();
    let mut multiple = String::new();
    if let Some(value) = value {
        let share = (value.paid / value.usage.usd.max(value.paid)) as f32;
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), 4.0));
        let mut fill = bar;
        fill.set_width(bar.width() * share.max(0.03));
        ui.painter().rect_filled(bar, 2, look.line(0.1));
        ui.painter().rect_filled(fill, 2, services::fill(ui, color));
        multiple = value.multiple_text();
        let color = if value.multiple() >= 1.0 {
            Palette::workspace(ui).success()
        } else {
            look.text
        };
        let right = pos2(rect.right(), middle);
        start = ending(ui, right, &multiple, heavy_font(ui, 12.0), color);
    }
    let at = pos2(rect.left(), middle);
    let width = start - 8.0 - rect.left();
    let small = font(ui, 10.5);
    drawer::text(ui, at, Align2::LEFT_CENTER, &text, small, look.muted, width);
    describe(ui, rect, "value", format!("{text} {multiple}").trim_end());
}

/// What a record's row says.
#[derive(Debug, PartialEq)]
pub(super) struct RowText {
    pub title: String,
    pub tags: Vec<String>,
    pub detail: String,
    pub price: String,
    pub unit: String,
    /// Days until the next charge or the end of the plan.
    pub days: Option<i64>,
}

pub(super) fn row_text(
    ui: &Ui,
    data: Data<'_>,
    group: &Group,
    index: usize,
    status: Status,
) -> RowText {
    let language = desktop_locale::language(ui);
    let record = &data.records[index];
    let today = data.key.today;
    let price = |code: &str, minor| currency::spoken_price(language, code, minor);
    let terms = record
        .current(today)
        .map_or(&record.terms, |period| &period.terms);
    let plan = limit_settings::account_label(ui.ctx(), &terms.plan_name).into_owned();
    let mut account = account_name(ui, record, data);
    if record.bound()
        && group.accounts <= 1
        && record.binding.profile_name.is_empty()
        && record.binding.account_email.is_empty()
    {
        // The only account needs no name made from its key.
        account.clear();
    }
    let top_ups = language.phrase("Top-ups");
    let title = if !account.is_empty() {
        account
    } else if !plan.is_empty() {
        plan.clone()
    } else if record.bound() {
        group.name.clone()
    } else if status == Status::TopUp {
        top_ups.into()
    } else {
        language.phrase("Unnamed plan").into()
    };
    let mut tags = Vec::new();
    if !plan.is_empty() && title != plan {
        tags.push(plan);
    }
    if status == Status::TopUp && title != top_ups {
        tags.push(top_ups.into());
    }
    if !record.bound() && !record.is_custom() {
        tags.push(language.phrase("Not bound").into());
    }

    let mut parts = Vec::new();
    let mut days = None;
    let code = &record.terms.currency;
    let on = |text: &str, day: Option<_>| {
        day.map(|day| language.fill(text, &[("date", &language.named_date(day, today))]))
    };
    match status {
        Status::TopUp => {
            let month = price(code, record.topped_up_in_month(today));
            parts.push(language.fill("{total} this month", &[("total", &month)]));
            if let Some(reading) = data.balance(record) {
                let left = price(&reading.currency, reading.balance);
                parts.push(language.fill("Balance {balance}", &[("balance", &left)]));
                parts.extend(on("Runs out {date}", reading.runs_out));
            }
        }
        Status::Active | Status::Cancelling => {
            let until = record.covered_until(today);
            days = until.map(|day| (day - today).num_days());
            parts.extend(plan_date(language, record, today));
        }
        Status::Ended | Status::Scheduled => parts.extend(plan_date(language, record, today)),
    }
    if !record.note.trim().is_empty() {
        parts.push(limit_settings::account_label(ui.ctx(), record.note.trim()).into_owned());
    }
    let (price, unit) = if status == Status::TopUp {
        (
            price(code, record.topped_up()),
            language.phrase("topped up").into(),
        )
    } else {
        let cost = price(&terms.currency, terms.amount_minor);
        (cost, format!("/ {}", cadence(language, terms)))
    };
    RowText {
        title,
        tags,
        detail: parts.join(" · "),
        price,
        unit,
        days,
    }
}

fn record_row(
    ui: &mut Ui,
    data: Data<'_>,
    group: &Group,
    index: usize,
    status: Status,
    color: Color32,
) -> bool {
    let palette = Palette::workspace(ui);
    let look = Look::of(ui);
    let record = &data.records[index];
    let row = drawer::click_row(ui, &record.id, row_height(data, index), "");
    if !drawer::row_shown(ui, &row) {
        return row.clicked();
    }
    let text = row_text(ui, data, group, index, status);
    let urgent = text.days.is_some_and(|days| days <= SOON);
    let lost = services::needs_account(record, data.accounts);
    let lost = lost.then(|| phrase(ui, "Account not found · needs re-linking"));
    let label = format!(
        "{} {} {} {} {} {}",
        text.title,
        text.tags.join(" "),
        text.detail,
        text.price,
        text.unit,
        lost.unwrap_or_default()
    );
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.trim_end()));
    let title = ui.scope(|ui| {
        if status == Status::Ended && !group.ended {
            ui.multiply_opacity(0.5);
        }
        let mut rect = row.rect.shrink2(drawer::INSET);
        rect.set_height(scaled(ui, ROW));
        let middle = rect.right_center();
        let title = ring(
            ui,
            data,
            record,
            status,
            text.days,
            color,
            middle - vec2(11.0, 0.0),
        );
        let unit = ending(
            ui,
            middle - vec2(30.0, -0.5),
            &text.unit,
            font(ui, 9.5),
            look.muted,
        );
        let price = pos2(unit - 3.0, middle.y);
        let start = ending(ui, price, &text.price, font(ui, 12.0), look.text);
        rect.max.x = start - 10.0;
        let detail = if urgent {
            palette.caution()
        } else {
            look.muted
        };
        caption(ui, rect, &text.title, &text.tags, (&text.detail, detail));
        if let Some(lost) = lost {
            let at = rect.left_bottom() + vec2(0.0, 1.0);
            let small = font(ui, 10.0);
            let width = row.rect.right() - drawer::INSET.x - at.x;
            drawer::text(
                ui,
                at,
                Align2::LEFT_CENTER,
                lost,
                small,
                palette.caution(),
                width,
            );
        }
        title
    });
    row.on_hover_text(title.inner).clicked()
}

/// Where a record stands: days left in its cycle, the share of a balance that is left, days until
/// a plan starts, or a stop mark once it has ended. Returns that in words.
pub(super) fn ring(
    ui: &Ui,
    data: Data<'_>,
    record: &Record,
    status: Status,
    days: Option<i64>,
    color: Color32,
    center: egui::Pos2,
) -> String {
    let look = Look::of(ui);
    let language = desktop_locale::language(ui);
    let today = data.key.today;
    let (fraction, label, urgent, title) = match status {
        Status::Active | Status::Cancelling => {
            let (Some((elapsed, total)), Some(days)) = (record.cycle(today), days) else {
                return String::new();
            };
            let fraction = elapsed as f32 / total as f32;
            let title = days_text(language, days);
            (fraction, days.to_string(), days <= SOON, title)
        }
        Status::TopUp => match data.balance(record).and_then(|now| now.share) {
            Some(share) => {
                let label = format!("{:.0}%", share * 100.0);
                let title = language.fill("{percent} left", &[("percent", &label)]);
                (share as f32, label, share < 0.2, title)
            }
            None => (0.0, "—".into(), false, language.phrase("Top-ups").into()),
        },
        Status::Scheduled => {
            let days = record
                .scheduled_start(today)
                .map_or(0, |start| (start - today).num_days());
            let title = language.fill("Starts in {days}d", &[("days", &days)]);
            (0.0, days.to_string(), false, title)
        }
        Status::Ended => (0.0, String::new(), false, language.phrase("Ended").into()),
    };
    let painter = ui.painter();
    const RADIUS: f32 = 9.5;
    let arc = |from: f32, share: f32| -> Vec<egui::Pos2> {
        let steps = ((share * 40.0).ceil() as usize).max(1);
        (0..=steps)
            .map(|step| {
                let turn = from + share * step as f32 / steps as f32;
                center + RADIUS * egui::Vec2::angled(turn * TAU - TAU / 4.0)
            })
            .collect()
    };
    let track = Stroke::new(2.25, look.line(0.14));
    if status == Status::Scheduled {
        for dash in 0..10 {
            painter.line(arc(dash as f32 / 10.0, 0.05), track);
        }
    } else {
        painter.circle_stroke(center, RADIUS, track);
    }
    let caution = Palette::workspace(ui).caution();
    let (color, text) = if urgent {
        (caution, caution)
    } else {
        (color, look.text)
    };
    if fraction > 0.0 {
        painter.line(arc(0.0, fraction.min(1.0)), Stroke::new(2.25, color));
    }
    if status == Status::Ended {
        let stop = Rect::from_center_size(center, vec2(6.0, 6.0));
        painter.rect_filled(stop, 1.5, look.muted);
    }
    // Three characters need a smaller size to stay inside.
    let size = if label.chars().count() > 2 { 7.0 } else { 9.0 };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        label,
        bold_font(ui, size),
        text,
    );
    title
}

/// What this page is for, with the button that starts it.
pub(super) fn callout(ui: &mut Ui, size: f32) -> Option<Press> {
    let mut press = None;
    data_card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            ui.label(bold(ui, phrase(ui, "Track your AI subscriptions")).size(size));
            let about = "Record recurring plans, plan history, top-ups and custom services, \
                         with optional Limits account binding and value tracking.";
            let about = RichText::new(phrase(ui, about)).size(scaled(ui, 11.0));
            let about = about
                .color(Look::of(ui).muted)
                .line_height(Some(scaled(ui, 16.0)));
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(290.0));
                ui.add(egui::Label::new(about).wrap());
            });
            ui.add_space(10.0);
            if add_button(ui) {
                press = Some(Press::Add);
            }
            ui.add_space(8.0);
        });
    });
    press
}

fn empty(ui: &mut Ui) -> Option<Press> {
    let mut press = None;
    let narrow = ui.available_width() < CARD * 2.0;
    let mut callout = |ui: &mut Ui| press = callout(ui, 14.0);
    if narrow {
        callout(ui);
    } else {
        ui.spacing_mut().item_spacing.x = GAP;
        ui.columns(3, |columns| {
            ghost(&mut columns[0]);
            callout(&mut columns[1]);
            ghost(&mut columns[2]);
        });
    }
    press
}

/// The outline of a service card.
pub(super) fn ghost(ui: &mut Ui) {
    let color = Look::of(ui).overlay(0.07);
    data_card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let width = ui.available_width();
        for (size, share) in [(32.0, 0.6), (22.0, 0.75), (22.0, 0.5)] {
            let (rect, _) = ui.allocate_exact_size(vec2(width, size), Sense::hover());
            let tile = Rect::from_min_size(rect.min, egui::Vec2::splat(size));
            let line = Rect::from_min_size(
                pos2(tile.right() + 10.0, rect.center().y - 4.0),
                vec2((width - size - 10.0).max(0.0) * share, 8.0),
            );
            ui.painter().rect_filled(tile, 6, color);
            ui.painter().rect_filled(line, 4, color);
        }
    });
}

/// The colours offered for a custom service.
pub(super) fn swatches(ui: &mut Ui, value: &mut String, automatic: Color32) {
    ui.horizontal_wrapped(|ui| {
        let current = theme::parse_hex(value).unwrap_or(automatic);
        for rgb in services::CUSTOM_COLORS {
            let color = theme::hex(rgb);
            let (rect, response) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            let name = format!("{} #{rgb:06x}", phrase(ui, "Brand color"));
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, color == current, &name)
            });
            ui.painter().circle_filled(rect.center(), 7.0, color);
            if color == current || response.has_focus() {
                let ring = Stroke::new(1.5, Look::of(ui).text);
                ui.painter().circle_stroke(rect.center(), 9.0, ring);
            }
            if response.clicked() {
                *value = format!("#{rgb:06x}");
            }
        }
        if let Some(color) = super::color_picker::swatch(ui, "Custom color", current) {
            *value = format!("#{}", theme::digits(color));
        }
    });
}

#[cfg(test)]
#[path = "billing_cards/tests.rs"]
mod tests;
