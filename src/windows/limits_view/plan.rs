//! The card over the name of an account: what its saved plan or top-ups cost, how long they last
//! and what the usage of its provider was worth this month.

use super::{Account, billing_account, ends, font, line};
use crate::desktop_locale::{Language, language, phrase};
use crate::desktop_look::{Look, bold_font};
use crate::windows::billing_cards::{self as cards, dated};
use crate::windows::billing_editor::{paid_to_date, plan_price};
use crate::windows::billing_summary::{Data, Group};
use crate::windows::subscriptions::{Kind, Record, Status};
use crate::windows::{billing_services as services, currency, limit_settings};
use eframe::egui::{Rect, RichText, Stroke, Ui, vec2};

const WIDTH: f32 = 286.0;

#[derive(Debug, PartialEq)]
enum Row {
    Rule,
    /// Which of an account's records the next rows are about.
    Heading(String),
    Fact(&'static str, String),
    Note(String),
}

const API_PRICES: &str = "Equivalent API pricing for this month's tokens, not an amount you owe.";

/// The line that opens the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Line {
    /// The provider, above several accounts.
    Provider,
    /// One of them.
    Member,
    /// The only account of a provider.
    Alone,
}

/// The saved records, for the accounts of the Limits page.
#[derive(Clone, Copy)]
pub(in crate::windows) struct Plans<'a> {
    pub data: Data<'a>,
    /// The name this computer has at a Hub, which some account keys are made with.
    pub computer: &'a str,
}

impl Plans<'_> {
    /// Opens the card over `area` when something is saved for the accounts it names.
    pub(super) fn attach(self, ui: &Ui, area: Rect, own: &[Account], at: Line) {
        let rows = self.rows(ui, own, at);
        if rows.is_empty() {
            return;
        }
        let text = rows.iter().filter_map(|row| match row {
            Row::Rule => None,
            Row::Heading(text) | Row::Note(text) => Some(text.clone()),
            Row::Fact(label, value) => Some(format!("{} {value}", phrase(ui, label))),
        });
        let text = text.collect::<Vec<_>>().join(", ");
        let id = format!("plan {at:?} {}", own[0].place.0);
        let area = cards::describe(ui, area, &id, &text);
        area.on_hover_ui(|ui| draw(ui, &rows));
    }

    fn rows(self, ui: &Ui, own: &[Account], at: Line) -> Vec<Row> {
        let service = own[0].entry().id;
        let mut groups = self.data.overview.groups.iter();
        let Some(group) = groups.find(|group| group.key == service) else {
            return Vec::new();
        };
        let accounts = own.iter().map(|own| billing_account(own, self.computer));
        let accounts: Vec<_> = accounts.flatten().collect();
        let records = group
            .records
            .iter()
            .map(|own| &self.data.records[own.record]);
        let shown = |record: &&Record| match services::matched(record, self.data.accounts) {
            Some(known) => accounts.iter().any(|own| own.binding == known.binding),
            // It says something about the provider and nothing about one account.
            None => at == Line::Provider,
        };
        let mut held: Vec<_> = records.filter(shown).collect();
        held.sort_by_key(|record| record.kind == Kind::TopUp);
        let mut rows = Vec::new();
        match held[..] {
            [] => return rows,
            [only] => self.record(ui, only, &mut rows),
            _ if at == Line::Provider => rows.push(self.total(ui, group)),
            _ => {
                for record in held {
                    rows.extend((!rows.is_empty()).then_some(Row::Rule));
                    rows.push(Row::Heading(self.heading(ui, record)));
                    self.record(ui, record, &mut rows);
                }
            }
        }
        if at != Line::Member {
            self.worth(ui, group, &mut rows);
        }
        rows
    }

    fn heading(self, ui: &Ui, record: &Record) -> String {
        if record.kind == Kind::TopUp {
            return phrase(ui, "Top-ups").into();
        }
        let plan = record.current(self.data.key.today);
        match plan.map_or("", |plan| &plan.terms.plan_name) {
            "" => phrase(ui, "Subscription").into(),
            name => limit_settings::account_label(ui.ctx(), name).into_owned(),
        }
    }

    fn record(self, ui: &Ui, record: &Record, rows: &mut Vec<Row>) {
        if record.kind == Kind::TopUp {
            self.top_ups(language(ui), record, rows);
        } else {
            self.plan(ui, record, rows);
        }
        let note = record.note.trim();
        if !note.is_empty() {
            let note = limit_settings::account_label(ui.ctx(), note);
            rows.push(Row::Note(note.into_owned()));
        }
    }

    fn plan(self, ui: &Ui, record: &Record, rows: &mut Vec<Row>) {
        let (language, today) = (language(ui), self.data.key.today);
        let mut fact = |label, value| rows.push(Row::Fact(label, value));
        let plan = record.current(today);
        let terms = plan.map_or(&record.terms, |plan| &plan.terms);
        fact("Price", plan_price(language, terms));
        match (record.next_renewal(today), record.ends()) {
            (Some(next), _) => fact("Next charge", dated(language, next, today)),
            (None, Some(end)) if end > today => {
                fact("Valid until", dated(language, end, today));
                fact("Auto-renew", phrase(ui, "Off").into());
            }
            (None, Some(end)) => fact("Ended", language.named_date(end, today)),
            (None, None) => {}
        }
        if record.status(today) == Status::Scheduled {
            return;
        }
        let (months, days) = record.ran(today);
        let ran = if months > 0 {
            language.fill("{count} mo", &[("count", &months)])
        } else {
            language.fill("{count}d", &[("count", &days)])
        };
        let paid = paid_to_date(ui, record, self.data);
        let paid = language.fill("{total} to date", &[("total", &paid)]);
        fact("Subscribed", format!("{ran} · {paid}"));
    }

    fn top_ups(self, language: Language, record: &Record, rows: &mut Vec<Row>) {
        let today = self.data.key.today;
        let written = |code: &str, minor| currency::spoken_price(language, code, minor);
        let price = |minor| written(&record.terms.currency, minor);
        let mut fact = |label, value| rows.push(Row::Fact(label, value));
        if let Some(last) = record.last_top_up() {
            let day = language.named_date(last.date, today);
            fact(
                "Last top-up",
                format!("{day} · {}", price(last.amount_minor)),
            );
        }
        let month = record.topped_up_in_month(today);
        if month > 0 {
            fact("Added this month", price(month));
        }
        let count = record.payments().len();
        if count > 1 {
            let entries = language.fill("{count} top-ups", &[("count", &count)]);
            fact(
                "Total",
                format!("{} · {entries}", price(record.topped_up())),
            );
        }
        if let Some(reading) = self.data.balance(record) {
            fact("Balance", written(&reading.currency, reading.balance));
            if let Some(spent) = reading.per_day {
                let spent = written(&reading.currency, spent);
                let spent = language.fill("{amount}/day", &[("amount", &spent)]);
                fact("Burn rate", spent);
            }
            if let Some(day) = reading.runs_out {
                fact("Runs out", dated(language, day, today));
            }
        }
    }

    /// How many plans and ledgers a provider has now, and what they cost in a month.
    fn total(self, ui: &Ui, group: &Group) -> Row {
        let count = live(group);
        let total = cards::money(language(ui), self.data.key.frame.rates, group.monthly);
        let text = "{count} · {total} / mo";
        let total = language(ui).fill(text, &[("count", &count), ("total", &total)]);
        Row::Fact("Total", total)
    }

    /// Usage says which tool made it and not which account, so it stands beside what all
    /// accounts of the provider cost together.
    fn worth(self, ui: &Ui, group: &Group, rows: &mut Vec<Row>) {
        let Some(worth) = group.worth() else { return };
        let several = live(group) > 1;
        // A provider with several records began with it.
        let total = several && !matches!(rows[..], [Row::Fact("Total", _)]);
        rows.push(Row::Rule);
        rows.extend(total.then(|| self.total(ui, group)));
        let language = language(ui);
        let mut usage = cards::money(language, self.data.key.frame.rates, worth.usage.usd);
        let partial = cards::partial(language, worth.usage);
        let accounts = if several { "all accounts" } else { "" };
        for (part, before) in [(partial, " "), (language.phrase(accounts), " · ")] {
            if !part.is_empty() {
                usage = format!("{usage}{before}{part}");
            }
        }
        rows.push(Row::Fact("This month at API prices", format!("≈ {usage}")));
        rows.push(Row::Fact("Value", worth.multiple_text()));
        rows.push(Row::Note(language.phrase(API_PRICES).into()));
    }
}

/// How many records of a provider cost something now.
fn live(group: &Group) -> usize {
    let ended = |status| matches!(status, Status::Ended | Status::Scheduled);
    let records = group.records.iter();
    records.filter(|own| !ended(own.status)).count()
}

fn draw(ui: &mut Ui, rows: &[Row]) {
    let look = Look::of(ui);
    let body = font(ui, 11.0);
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(0.0, 3.0);
    for row in rows {
        match row {
            Row::Rule => {
                let at = line(ui, 7.0);
                let stroke = Stroke::new(1.0, look.line(0.13));
                ui.painter().hline(at.x_range(), at.center().y, stroke);
            }
            Row::Heading(text) => {
                let text = RichText::new(text).font(bold_font(ui, 11.0));
                ui.label(text.color(look.text));
            }
            Row::Fact(label, value) => {
                let row = line(ui, 15.0);
                let label = (phrase(ui, label), &body, look.muted);
                ends(ui, row, 0.0, [label, (value, &body, look.text)]);
            }
            Row::Note(text) => {
                ui.label(RichText::new(text).font(body.clone()).color(look.muted));
            }
        }
    }
}
