//! The Subscriptions page: headline figures, one card for each service and the empty state.

use super::appearance::Palette;
use super::billing_services as services;
use super::billing_summary::{Cost, Data, Filter, Group, Key, Sort};
use super::subscriptions::{Interval, Record, Status, Terms};
use super::{currency, data_card, limit_settings, theme};
use crate::desktop_locale::{self, Language, Text};
use chrono::Datelike;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Ui, vec2};
use std::collections::BTreeSet;
use std::f32::consts::TAU;

/// Renewals this close, in days, stand out.
const SOON: i64 = 3;
/// The narrowest a column of service cards gets.
const CARD: f32 = 330.0;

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
        "Unavailable".into()
    }
}

fn worth(language: Language, rates: currency::BillingRates, usage: Cost) -> String {
    let partial = if usage.partial { " (partial)" } else { "" };
    format!("{}{partial}", money(language, rates, usage.usd))
}

pub(super) fn days_text(days: i64) -> String {
    match days {
        0 => "today".into(),
        days => format!("{days}d left"),
    }
}

/// The unit a price is quoted for, such as "mo" or "3 mo".
pub(super) fn cadence(terms: &Terms) -> String {
    let unit = match terms.interval {
        Interval::Month => "mo",
        Interval::Year => "yr",
    };
    match terms.interval_count {
        1 => unit.into(),
        count => format!("{count} {unit}"),
    }
}

/// The name of a record's account, with emails masked when that setting is on.
pub(super) fn account_name(ctx: &egui::Context, record: &Record, data: Data<'_>) -> String {
    let name = if record.bound() {
        let binding = services::matched(record, data.accounts)
            .map(|account| &account.binding)
            .filter(|binding| record.binding.is_empty() || !binding.profile_name.is_empty())
            .unwrap_or(&record.binding);
        services::label(binding)
    } else {
        record.custom_account_name.trim().to_owned()
    };
    limit_settings::account_label(ctx, &name).into_owned()
}

/// What a payment is listed under, and its service when that is not the title. Accounts of one
/// service are told apart by name.
pub(super) fn payment_name(
    ctx: &egui::Context,
    index: usize,
    data: Data<'_>,
) -> (String, Option<String>) {
    let record = &data.records[index];
    let group = &data.overview.groups[data.overview.group_of[index]];
    let service = services::name(record).to_owned();
    let named = !record.bound() && !record.is_custom() && !record.custom_account_name.is_empty();
    if !named && group.accounts <= 1 {
        return (service, None);
    }
    let name = match account_name(ctx, record, data) {
        name if name.is_empty() => record.note.trim().to_owned(),
        name => name,
    };
    if name.is_empty() || name == service {
        (service, None)
    } else {
        (name, Some(service))
    }
}

/// A full-width row that works as one button.
pub(super) fn row(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    label: &str,
    content: impl FnOnce(&mut Ui),
) -> bool {
    let builder = egui::UiBuilder::new().id_salt(id).sense(Sense::click());
    let response = ui
        .scope_builder(builder, |ui| {
            ui.style_mut().interaction.selectable_labels = false;
            let response = ui.response();
            let palette = Palette::workspace(ui);
            let fill = if response.hovered() || response.has_focus() {
                palette.secondary.gamma_multiply(0.12)
            } else {
                Color32::TRANSPARENT
            };
            egui::Frame::new()
                .fill(fill)
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(4, 5))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(content);
                });
        })
        .response;
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    response.clicked()
}

/// A name with its tags over one line of detail, in the space a row has left.
pub(super) fn titled<'a>(
    ui: &mut Ui,
    title: &str,
    tags: impl Iterator<Item = &'a str>,
    detail: RichText,
) {
    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        let palette = Palette::workspace(ui);
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(RichText::new(title).strong());
            for tag in tags {
                let tag = RichText::new(tag).small().color(palette.secondary);
                ui.label(tag.background_color(palette.secondary.gamma_multiply(0.14)));
            }
        });
        if !detail.is_empty() {
            ui.add(egui::Label::new(detail.small()).wrap());
        }
    });
}

/// A figure at the end of a row, with a smaller line under it.
pub(super) fn reading(ui: &mut Ui, value: &str, aux: Option<(&str, bool)>) {
    let palette = Palette::workspace(ui);
    let body = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    let mut lines = vec![(value, body, palette.text)];
    lines.extend(aux.map(|(text, urgent)| {
        let color = if urgent {
            palette.warning
        } else {
            palette.secondary
        };
        (text, small, color)
    }));
    let lines: Vec<_> = lines
        .into_iter()
        .map(|(text, font, color)| {
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
            (galley, color)
        })
        .collect();
    let size = lines.iter().fold(egui::Vec2::ZERO, |size, (line, _)| {
        vec2(size.x.max(line.size().x), size.y + line.size().y)
    });
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let mut top = rect.right_top();
    for (line, color) in lines {
        let height = line.size().y;
        ui.painter()
            .galley(top - vec2(line.size().x, 0.0), line, color);
        top.y += height;
    }
    response.widget_info(|| {
        let text = aux.map_or(value.to_owned(), |(aux, _)| format!("{value} {aux}"));
        egui::WidgetInfo::labeled(egui::Role::Label, true, text)
    });
}

fn kpi(ui: &mut Ui, label: &str, value: RichText, note: &str) {
    ui.vertical(|ui| {
        let secondary = Palette::workspace(ui).secondary;
        ui.label(RichText::new(label).small().color(secondary));
        ui.label(value.strong());
        ui.label(RichText::new(note).small().color(secondary));
    });
}

/// The headline figures and the Add button.
pub(super) fn kpis(ui: &mut Ui, data: Data<'_>) -> Option<Press> {
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    let rates = data.key.frame.rates;
    let overview = data.overview;
    let money = |usd| money(language, rates, usd);
    let year = data.key.today.year();
    let mut press = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        kpi(
            ui,
            "MONTHLY SPEND",
            RichText::new(format!("{} / mo", money(overview.monthly))).size(20.0),
            &format!("≈ {} / yr", money(overview.monthly * 12.0)),
        );
        kpi(
            ui,
            "Paid this year",
            RichText::new(money(overview.paid_this_year)),
            &format!("{year} so far, top-ups included"),
        );
        if let Some(since) = overview.since {
            kpi(
                ui,
                "Paid to date",
                RichText::new(money(overview.paid)),
                &format!("since {} {}", language.short_month(since), since.year()),
            );
        }
        if let Some(value) = overview.year_worth.or(overview.month_worth) {
            let (span, month) = match overview.year_worth {
                Some(_) => (
                    format!("{year} so far at API prices"),
                    overview
                        .month_worth
                        .map(|month| format!("This month {}", month.multiple_text())),
                ),
                None => ("This month at API prices".into(), None),
            };
            kpi(
                ui,
                "Usage at API prices",
                RichText::new(worth(language, rates, value.usage)),
                &span,
            );
            let multiple = RichText::new(value.multiple_text());
            let multiple = if value.multiple() >= 1.0 {
                multiple.color(palette.accent)
            } else {
                multiple
            };
            kpi(ui, "value multiple", multiple, &month.unwrap_or_default());
        }
        if ui.button("Add subscription").clicked() {
            press = Some(Press::Add);
        }
    });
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

    ui.horizontal_wrapped(|ui| {
        ui.strong("Services");
        let live = groups.iter().filter(|group| !group.ended).count();
        ui.small(format!("{live} services · {} records", data.records.len()));
        ui.separator();
        for ((filter, name), count) in Filter::EACH.into_iter().zip(counts) {
            if filter == Filter::All {
                ui.selectable_value(&mut view.filter, filter, name);
            } else if count > 0 {
                ui.selectable_value(&mut view.filter, filter, format!("{name} {count}"));
            }
        }
        ui.separator();
        for (sort, name) in [
            (Sort::Cost, "Cost"),
            (Sort::Next, "Next charge"),
            (Sort::Name, "Name"),
        ] {
            ui.selectable_value(&mut view.sort, sort, name);
        }
    });

    let mut press = None;
    let columns = ((ui.available_width() / CARD) as usize).clamp(1, 3);
    ui.columns(columns, |columns| {
        let count = columns.len();
        for (place, &index) in order.iter().enumerate() {
            let ui = &mut columns[place % count];
            let group = &groups[index];
            press = ui
                .push_id(&group.key, |ui| card(ui, data, group, view))
                .inner
                .or(press);
            ui.add_space(8.0);
        }
    });
    view.listed = Some((listed, counts, order));
    press
}

/// One service: what it costs against what its usage is worth, then each record.
fn card(ui: &mut Ui, data: Data<'_>, group: &Group, view: &mut View) -> Option<Press> {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let rates = data.key.frame.rates;
    let color = services::color(&data.records[group.lead], palette);
    data_card(ui, |ui| {
        ui.horizontal(|ui| {
            services::tile(ui, &group.name, color, 32.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // An unavailable total is worth showing. Nothing to pay is not.
                if group.monthly != 0.0 {
                    let price = money(language, rates, group.monthly);
                    reading(ui, &price, Some(("/ mo", false)));
                }
                let mut facts = Vec::new();
                if group.accounts > 1 {
                    facts.push(format!("{} accounts", group.accounts));
                }
                if group.records.len() > group.accounts {
                    facts.push(format!("{} records", group.records.len()));
                }
                if group.paid != 0.0 {
                    facts.push(format!("{} to date", money(language, rates, group.paid)));
                }
                let facts = RichText::new(facts.join(" · ")).color(palette.secondary);
                titled(ui, &group.name, std::iter::empty(), facts);
            });
        });
        if let Some(value) = group.worth() {
            let share = (value.paid / value.usage.usd.max(value.paid)) as f32;
            let size = vec2(ui.available_width(), 5.0);
            let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
            let mut fill = bar;
            fill.set_width(bar.width() * share.max(0.03));
            let track = palette.secondary.gamma_multiply(0.18);
            ui.painter().rect_filled(bar, 2.5, track);
            ui.painter().rect_filled(fill, 2.5, color);
            ui.horizontal(|ui| {
                ui.small(format!(
                    "Pays {} · usage worth {}",
                    money(language, rates, value.paid),
                    worth(language, rates, value.usage),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let multiple = RichText::new(value.multiple_text()).strong();
                    ui.label(if value.multiple() >= 1.0 {
                        multiple.color(palette.accent)
                    } else {
                        multiple
                    });
                });
            });
        } else if !group.ended
            && group.monthly > 0.0
            && group
                .usage
                .is_some_and(|usage| usage.usd == 0.0 && usage.partial)
        {
            ui.small(format!(
                "Pays {} · usage: {}",
                money(language, rates, group.monthly),
                language.text(Text::NoPricing),
            ));
        }

        let mut press = None;
        // Ended records of a service still in use fold away under their count.
        let ended = if group.ended {
            0
        } else {
            let members = group.records.iter();
            members
                .filter(|member| member.status == Status::Ended)
                .count()
        };
        let (shown, folded) = group.records.split_at(group.records.len() - ended);
        for member in shown {
            if record_row(ui, data, group, member.record, member.status, color) {
                press = Some(Press::Open(member.record));
            }
        }
        if !folded.is_empty() {
            let filtered = view.filter == Filter::Ended;
            let open = filtered || view.unfolded.contains(&group.key);
            let arrow = if open { "⏷" } else { "⏵" };
            let label = format!("{arrow} {} ended", folded.len());
            let toggle = ui.add_enabled(!filtered, egui::Button::new(label).frame(false));
            if toggle.clicked() && !view.unfolded.remove(&group.key) {
                view.unfolded.insert(group.key.clone());
            }
            for member in folded.iter().filter(|_| open) {
                if record_row(ui, data, group, member.record, member.status, color) {
                    press = Some(Press::Open(member.record));
                }
            }
        }
        press
    })
}

/// What a record's row says.
#[derive(Debug, PartialEq)]
struct RowText {
    title: String,
    tags: Vec<String>,
    detail: String,
    price: String,
    unit: String,
    /// Days until the next charge or the end of the plan.
    days: Option<i64>,
}

fn row_text(ui: &Ui, data: Data<'_>, group: &Group, index: usize, status: Status) -> RowText {
    let language = desktop_locale::language(ui);
    let record = &data.records[index];
    let today = data.key.today;
    let price = |code: &str, minor| currency::spoken_price(language, code, minor);
    let terms = record
        .current(today)
        .map_or(&record.terms, |period| &period.terms);
    let plan = limit_settings::account_label(ui.ctx(), &terms.plan_name).into_owned();
    let mut account = account_name(ui.ctx(), record, data);
    if record.bound()
        && group.accounts <= 1
        && record.binding.profile_name.is_empty()
        && record.binding.account_email.is_empty()
    {
        // The only account needs no name made from its key.
        account.clear();
    }
    let title = if !account.is_empty() {
        account
    } else if !plan.is_empty() {
        plan.clone()
    } else if record.bound() {
        group.name.clone()
    } else if status == Status::TopUp {
        "Top-ups".into()
    } else {
        "Unnamed plan".into()
    };
    let mut tags = Vec::new();
    if !plan.is_empty() && title != plan {
        tags.push(plan);
    }
    if status == Status::TopUp && title != "Top-ups" {
        tags.push("Top-ups".into());
    }
    if !record.bound() && !record.is_custom() {
        tags.push("Not bound".into());
    }

    let mut parts = Vec::new();
    let mut days = None;
    let code = &record.terms.currency;
    let on = |word: &str, day: Option<_>| day.map(|day| format!("{word} {}", language.date(day)));
    match status {
        Status::TopUp => {
            let month = record.topped_up_in_month(today);
            parts.push(format!("{} this month", price(code, month)));
            if let Some(reading) = record.balance(data.key.frame.rates) {
                parts.push(format!("Balance {}", price(code, reading.balance)));
                parts.extend(on("Runs out", reading.runs_out));
            }
        }
        Status::Ended => parts.extend(on("Ended", record.ends())),
        Status::Scheduled => parts.extend(on("Starts", record.scheduled_start(today))),
        Status::Active | Status::Cancelling => {
            let until = record.covered_until(today);
            days = until.map(|day| (day - today).num_days());
            let word = if status == Status::Active {
                "renews"
            } else {
                "ends"
            };
            parts.extend(on(word, until));
        }
    }
    if !record.note.trim().is_empty() {
        parts.push(limit_settings::account_label(ui.ctx(), record.note.trim()).into_owned());
    }
    let (price, unit) = if status == Status::TopUp {
        (price(code, record.topped_up()), "topped up".into())
    } else {
        let cost = price(&terms.currency, terms.amount_minor);
        (cost, format!("/ {}", cadence(terms)))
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
    let record = &data.records[index];
    let text = row_text(ui, data, group, index, status);
    let urgent = text.days.is_some_and(|days| days <= SOON);
    let lost = services::needs_account(record, data.accounts);
    let label = format!(
        "{} {} {} {}",
        text.title, text.detail, text.price, text.unit
    );
    let pressed = row(ui, &record.id, &label, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ring(ui, data, record, status, text.days, color);
            reading(ui, &text.price, Some((&text.unit, false)));
            let detail = RichText::new(&text.detail).color(if urgent {
                palette.warning
            } else {
                palette.secondary
            });
            titled(
                ui,
                &text.title,
                text.tags.iter().map(String::as_str),
                detail,
            );
        });
    });
    if lost {
        let warning = RichText::new("Account not found · needs re-linking").small();
        ui.label(warning.color(palette.warning));
    }
    pressed
}

/// Where a record stands: days left in its cycle, the share of a balance that is left, days until
/// a plan starts, or a stop mark once it has ended.
fn ring(
    ui: &mut Ui,
    data: Data<'_>,
    record: &Record,
    status: Status,
    days: Option<i64>,
    color: Color32,
) {
    const SIZE: f32 = 30.0;
    let palette = Palette::workspace(ui);
    let today = data.key.today;
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(SIZE), Sense::hover());
    let (fraction, label, urgent, title) = match status {
        Status::Active | Status::Cancelling => {
            let (Some((elapsed, total)), Some(days)) = (record.cycle(today), days) else {
                return;
            };
            let fraction = elapsed as f32 / total as f32;
            (fraction, days.to_string(), days <= SOON, days_text(days))
        }
        Status::TopUp => match record
            .balance(data.key.frame.rates)
            .and_then(|now| now.share)
        {
            Some(share) => {
                let label = format!("{:.0}%", share * 100.0);
                let title = format!("{label} left");
                (share as f32, label, share < 0.2, title)
            }
            None => (0.0, "—".into(), false, "Top-ups".into()),
        },
        Status::Scheduled => {
            let days = record
                .scheduled_start(today)
                .map_or(0, |start| (start - today).num_days());
            (0.0, days.to_string(), false, format!("Starts in {days}d"))
        }
        Status::Ended => (0.0, String::new(), false, "Ended".into()),
    };
    let painter = ui.painter();
    let (center, radius) = (rect.center(), SIZE / 2.0 - 2.0);
    let arc = |from: f32, share: f32| -> Vec<egui::Pos2> {
        let steps = ((share * 40.0).ceil() as usize).max(1);
        (0..=steps)
            .map(|step| {
                let turn = from + share * step as f32 / steps as f32;
                center + radius * egui::Vec2::angled(turn * TAU - TAU / 4.0)
            })
            .collect()
    };
    let track = Stroke::new(2.5, palette.secondary.gamma_multiply(0.22));
    if status == Status::Scheduled {
        for dash in 0..10 {
            painter.line(arc(dash as f32 / 10.0, 0.05), track);
        }
    } else {
        painter.circle_stroke(center, radius, track);
    }
    let color = if urgent { palette.warning } else { color };
    if fraction > 0.0 {
        painter.line(arc(0.0, fraction.min(1.0)), Stroke::new(2.5, color));
    }
    if status == Status::Ended {
        let stop = egui::Rect::from_center_size(center, vec2(8.0, 8.0));
        painter.rect_filled(stop, 1.5, palette.secondary);
    }
    let text = if urgent {
        palette.warning
    } else {
        palette.text
    };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(10.0),
        text,
    );
    response.on_hover_text(title);
}

fn empty(ui: &mut Ui) -> Option<Press> {
    let mut press = None;
    let narrow = ui.available_width() < CARD * 2.0;
    let mut callout = |ui: &mut Ui| {
        data_card(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.strong("Track your AI subscriptions");
                ui.small(
                    "Record recurring plans, plan history, top-ups and custom services, with \
                     optional Limits account binding and value tracking.",
                );
                ui.add_space(6.0);
                if ui.button("Add subscription").clicked() {
                    press = Some(Press::Add);
                }
            });
        });
    };
    if narrow {
        callout(ui);
    } else {
        ui.columns(3, |columns| {
            ghost(&mut columns[0]);
            callout(&mut columns[1]);
            ghost(&mut columns[2]);
        });
    }
    press
}

/// The outline of a service card.
fn ghost(ui: &mut Ui) {
    let color = Palette::workspace(ui).secondary.gamma_multiply(0.14);
    data_card(ui, |ui| {
        let width = ui.available_width();
        for (size, share) in [(32.0, 0.6), (22.0, 0.75), (22.0, 0.5)] {
            let (rect, _) = ui.allocate_exact_size(vec2(width, size), Sense::hover());
            let tile = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(size));
            let line = egui::Rect::from_min_size(
                egui::pos2(tile.right() + 10.0, rect.center().y - 4.0),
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
            let name = format!("Brand color #{rgb:06x}");
            response.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::Button, true, color == current, &name)
            });
            ui.painter().circle_filled(rect.center(), 7.0, color);
            if color == current || response.has_focus() {
                let ring = Stroke::new(1.5, Palette::workspace(ui).text);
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
