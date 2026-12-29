//! The contents of the subscription editor: the service picker, a saved record's summary and the
//! form. Whatever holds it draws the frame around it and carries out the [`Outcome`].

use super::appearance::Palette;
use super::billing_calendar;
use super::billing_cards as cards;
use super::billing_services::{self as services, Account, CUSTOM, SERVICES};
use super::billing_summary::Data;
use super::subscriptions::{
    Binding, BindingMode, Interval, Kind, Period, Record, RenewalMove, Terms, amount, amount_text,
    date, events,
};
use super::top_ups::{Balance, TopUp};
use super::{currency, dashboard_drawer as drawer, file_picker, limit_settings, service_icon};
use crate::desktop_locale::{self, Language, phrase};
use crate::desktop_look::icons::{self, Icon};
use crate::desktop_look::rows::{self, note};
use crate::desktop_look::{Look, bold, bold_font, font, is_sans, outlined, paint, scaled};
use chrono::{Datelike, NaiveDate};
use eframe::egui::{self, Align2, Color32, Rect, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// Closing the editor, as a way out of it. The others are named by the record they open.
pub(super) const CLOSE: &str = "";
pub(super) const DISCARD: &str = "Discard changes?";

/// How long a delete button waits for its second press.
pub(super) const DELETE_CONFIRMATION: Duration = Duration::from_secs(4);
/// The second press of a double-click comes sooner than this and does not count.
pub(super) const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// A delete button waiting for its second press.
#[derive(Default)]
pub(super) struct Armed<T>(pub Option<(T, Instant)>);

impl<T: Clone + PartialEq> Armed<T> {
    pub(super) fn is(&self, target: &T) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(held, since)| held == target && since.elapsed() < DELETE_CONFIRMATION)
    }

    /// Whether this press confirms the one before it.
    pub(super) fn press(&mut self, ctx: &egui::Context, target: &T) -> bool {
        if !self.is(target) {
            self.0 = Some((target.clone(), Instant::now()));
            // Drawn once more when the wait is over, to take the question back.
            ctx.request_repaint_after(DELETE_CONFIRMATION);
            return false;
        }
        let confirmed = self
            .0
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= DOUBLE_CLICK);
        if confirmed {
            self.0 = None;
        }
        confirmed
    }
}

/// Why something can't be saved yet, and the currency it is about, if there is one.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Problem(&'static str, String);

impl From<&'static str> for Problem {
    fn from(text: &'static str) -> Self {
        Self(text, String::new())
    }
}

impl Problem {
    pub(super) fn text(&self, language: Language) -> String {
        language.fill(self.0, &[("currency", &self.1)])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Picker,
    Summary,
    Form,
}

/// What the holder does after drawing the editor.
#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    /// Save this record. A changed appearance goes to every record of its service.
    Save {
        record: Box<Record>,
        restyled: bool,
    },
    Delete,
    /// Open another record.
    Open(String),
    /// Start a new record for this service and account.
    Add(Box<Record>),
    Close,
}

/// One plan as it is typed. The last plan renews or stops. An earlier one ends on `date`, or
/// where the next plan starts.
#[derive(Clone, PartialEq)]
struct Plan {
    period: Period,
    price: String,
    start: String,
    renewing: bool,
    /// The next charge of a renewing plan, or the day the plan ends.
    date: String,
    /// Shows the date field before anything is typed in it.
    dated: bool,
    /// The current name when it came from the account picker.
    suggested_name: Option<String>,
    /// A move that has passed. Later renewals still count from it.
    moved: Option<NaiveDate>,
    custom_cycle: bool,
    /// The schedule the plan before this one had until this one replaced it.
    replaced: Option<Box<Plan>>,
}

impl Plan {
    fn new(id: String, terms: Terms, start: NaiveDate) -> Self {
        Self {
            custom_cycle: terms.interval_count != 1,
            period: Period {
                id,
                start_date: start,
                terms,
                extra: Default::default(),
            },
            price: String::new(),
            start: start.to_string(),
            renewing: true,
            date: String::new(),
            dated: false,
            suggested_name: None,
            moved: None,
            replaced: None,
        }
    }

    fn open(period: &Period, next: Option<&Period>, today: NaiveDate) -> Self {
        let terms = &period.terms;
        let text = |day: Option<NaiveDate>| day.map_or_else(String::new, |day| day.to_string());
        let (renewing, date, moved) = match next {
            Some(next) => (
                false,
                text(period.stop().filter(|stop| *stop != next.start_date)),
                period.moved(),
            ),
            None if terms.auto_renew && terms.end_date.is_none() => {
                let ahead = terms.next_renewal_override.filter(|day| *day > today);
                (true, text(ahead), terms.next_renewal_override)
            }
            None => (false, text(terms.end_date), terms.next_renewal_override),
        };
        Self {
            price: amount_text(terms.amount_minor),
            renewing,
            date,
            moved,
            period: period.clone(),
            ..Self::new(period.id.clone(), terms.clone(), period.start_date)
        }
    }

    /// The plan these fields describe. `next` is the start of the plan after it.
    fn period(&self, next: Option<NaiveDate>, today: NaiveDate) -> Result<Period, Problem> {
        let mut period = self.period.clone();
        let terms = &mut period.terms;
        terms.plan_name = terms.plan_name.trim().into();
        terms.amount_minor = money(&self.price, &terms.currency)?;
        period.start_date = date(&self.start).ok_or("Enter the date of the first charge.")?;
        if period.start_date > today {
            return Err(FUTURE.into());
        }
        let renewing = self.renewing && next.is_none();
        let late = if renewing {
            "That date has to fall after the first charge."
        } else {
            "The end date must be after the start date."
        };
        let typed = match self.date.trim() {
            "" => None,
            text => Some(
                date(text)
                    .filter(|day| *day > period.start_date)
                    .ok_or(late)?,
            ),
        };
        let before = terms.next_renewal_override;
        terms.auto_renew = renewing;
        if renewing {
            terms.end_date = None;
            terms.next_renewal_override =
                typed.or(self.moved.filter(|day| *day > period.start_date));
        } else {
            terms.end_date = typed.or(next);
            if let (Some(end), Some(next)) = (terms.end_date, next)
                && end > next
            {
                return Err("This plan ends after the next plan began.".into());
            }
            terms.next_renewal_override = self
                .moved
                .filter(|day| terms.end_date.is_none_or(|end| *day < end));
        }
        // A move keeps the rule it was saved with until its date changes.
        if terms.next_renewal_override != before {
            terms.renewal_move = RenewalMove::default();
        }
        Ok(period)
    }

    /// The charge that stopping today would cancel. One due today has been paid.
    fn next_charge(&self, today: NaiveDate) -> Option<NaiveDate> {
        let start = date(&self.start)?;
        let mut period = self.period.clone();
        period.start_date = start;
        period.terms.end_date = None;
        period.terms.auto_renew = true;
        period.terms.next_renewal_override = date(&self.date).or(self.moved);
        period.renewal(start.max(today).succ_opt()?)
    }

    fn set_renewing(&mut self, renewing: bool, today: NaiveDate) {
        if renewing == self.renewing {
            return;
        }
        self.dated = false;
        if renewing {
            // An end typed here is not a renewal date.
            let ahead = self.moved.filter(|day| *day > today);
            self.date = ahead.map_or_else(String::new, |day| day.to_string());
        } else {
            let end = self.next_charge(today);
            self.moved = date(&self.date).or(self.moved);
            self.date = end.map_or_else(String::new, |day| day.to_string());
        }
        self.renewing = renewing;
    }

    /// Makes this plan end where the next one starts, unless it stopped before that.
    fn hand_over(&mut self, next: NaiveDate) {
        let stop = if self.renewing {
            self.moved = date(&self.date).or(self.moved);
            None
        } else {
            date(&self.date).or_else(|| {
                let mut period = self.period.clone();
                period.start_date = date(&self.start)?;
                period.terms.auto_renew = false;
                period.terms.end_date = None;
                period.stop()
            })
        };
        let kept = stop.filter(|stop| *stop < next);
        self.moved = self.moved.filter(|day| *day < kept.unwrap_or(next));
        self.date = kept.map_or_else(String::new, |day| day.to_string());
        self.renewing = false;
        self.dated = false;
    }

    fn ui(&mut self, ui: &mut Ui, latest: bool, today: NaiveDate) {
        let terms = &mut self.period.terms;
        if field(ui, "Plan name", &mut terms.plan_name, "optional, e.g. Plus") {
            self.suggested_name = None;
        }
        money_field(ui, "Amount", &mut self.price, "0.00", &mut terms.currency);
        let mut cycle = match (self.custom_cycle, terms.interval) {
            (true, _) => None,
            (false, interval) => Some(interval),
        };
        let cycles = [
            (Some(Interval::Month), "Monthly"),
            (Some(Interval::Year), "Yearly"),
            (None, "Custom"),
        ];
        if rows::segments_row(ui, "Interval", &mut cycle, &cycles) {
            self.custom_cycle = cycle.is_none();
            if let Some(interval) = cycle {
                terms.interval = interval;
                terms.interval_count = 1;
            }
        }
        if self.custom_cycle {
            let units = [(Interval::Month, "Month"), (Interval::Year, "Year")];
            let units = units.map(|(unit, name)| (unit, phrase(ui, name)));
            let strip = rows::segments_width(ui, 10.0, units.iter().map(|(_, name)| *name));
            rows::row(ui, "Every", None, strip + 50.0, |ui, title| {
                rows::segments(ui, 10.0, &mut terms.interval, &units);
                ui.add(egui::DragValue::new(&mut terms.interval_count).range(1..=24))
                    .labelled_by(title);
            });
        }
        let start = &mut self.start;
        date_field(
            ui,
            "First charge",
            start,
            None,
            NaiveDate::MIN..=today,
            today,
        );
        if latest {
            let mut renewing = self.renewing;
            let states = [(true, "Renewing"), (false, "Cancelled")];
            if rows::segments_row(ui, "Status", &mut renewing, &states) {
                self.set_renewing(renewing, today);
            }
        }
        let renews = latest && self.renewing;
        let automatic = !latest || renews;
        let label = match (latest, renews) {
            (false, _) => "Ended on",
            (true, true) => "Next charge",
            (true, false) => "Valid until",
        };
        if automatic && !self.dated && self.date.is_empty() {
            let language = desktop_locale::language(ui);
            let value = match self.next_charge(today) {
                _ if !latest => language.phrase("Until the next plan").into(),
                Some(day) => language.fill("{date} · auto", &[("date", &language.full_date(day))]),
                None => "—".into(),
            };
            let quiet = RichText::new(value).color(Look::of(ui).muted);
            if fact(ui, label, quiet, Some((icons::CALENDAR, "Set"))) {
                self.dated = true;
            }
        } else {
            let auto = automatic.then_some((icons::UNDO, "Auto"));
            let first = date(&self.start).and_then(|start| start.succ_opt());
            let days = first.unwrap_or(NaiveDate::MIN)..=NaiveDate::MAX;
            let typed = !self.date.is_empty();
            let pressed = date_field(ui, label, &mut self.date, auto, days, today);
            if pressed {
                self.date.clear();
                self.dated = false;
            } else if typed && self.date.is_empty() {
                // Emptied by hand, so the field stays for another date.
                self.dated = true;
            }
            if typed && self.date.is_empty() && renews {
                self.moved = None;
            }
        }
    }
}

/// How a date is typed.
const FUTURE: &str = "That date is in the future. Enter the date it actually happened.";

fn money(text: &str, code: &str) -> Result<u64, Problem> {
    let digits = currency::price_digits(code).unwrap_or(2);
    amount(text, digits).ok_or_else(|| {
        if digits == 0 && amount(text, 2).is_some() {
            whole(code)
        } else {
            "Enter the amount you pay.".into()
        }
    })
}

fn whole(code: &str) -> Problem {
    Problem("Enter a whole-number amount for {currency}.", code.into())
}

/// A top-up as it is typed.
#[derive(Clone, PartialEq)]
struct Entry {
    date: String,
    paid: String,
    credit: String,
    credit_currency: String,
    /// What the account said was left on that day.
    balance: String,
}

impl Entry {
    fn new(today: NaiveDate) -> Self {
        Self {
            date: today.to_string(),
            paid: String::new(),
            credit: String::new(),
            credit_currency: "USD".into(),
            balance: String::new(),
        }
    }

    fn day(&self, today: NaiveDate) -> Result<NaiveDate, Problem> {
        let day = date(&self.date).ok_or("Pick the date of the top-up.")?;
        if day > today {
            return Err(FUTURE.into());
        }
        Ok(day)
    }

    fn top_up(&self, currency: &str, today: NaiveDate, id: String) -> Result<TopUp, Problem> {
        let day = self.day(today)?;
        let paid = |text: &str, code: &str| {
            money(text, code).and_then(|minor| match minor {
                0 => Err("Enter the amount you pay.".into()),
                minor => Ok(minor),
            })
        };
        let credited = !self.credit.trim().is_empty();
        Ok(TopUp {
            id,
            date: day,
            amount_minor: paid(&self.paid, currency)?,
            credit_amount_minor: credited
                .then(|| paid(&self.credit, &self.credit_currency))
                .transpose()?,
            credit_currency: if credited {
                self.credit_currency.clone()
            } else {
                String::new()
            },
            extra: Default::default(),
        })
    }
}

/// The first id of this form that is not in use.
fn unused<'a>(prefix: &str, used: impl Iterator<Item = &'a str> + Clone) -> String {
    (1..)
        .map(|number| format!("{prefix}_{number}"))
        .find(|id| !used.clone().any(|used| used == id))
        .expect("an unused id")
}

/// Everything a form holds that saving would keep.
type Draft = (Record, Vec<Plan>, Entry);

pub(super) struct Editor {
    /// The record as it was opened, or `None` for a new one.
    pub saved: Option<Record>,
    pub error: Option<Problem>,
    /// Waits for the Hub that saves it.
    pub busy: bool,
    /// Everything but the plans, which `plans` holds as typed, oldest first.
    record: Record,
    plans: Vec<Plan>,
    /// The plan whose fields are shown.
    open: usize,
    entry: Entry,
    step: Step,
    /// The service was chosen here, so the form can go back to the picker.
    picked: bool,
    /// The room that its first row leaves at the right, for a button of what holds it.
    pub(super) beside: f32,
    search: String,
    choosing_account: bool,
    /// The chosen file while it is read.
    icon: Option<service_icon::Reading>,
    /// Why the chosen file is no icon.
    icon_refused: Option<&'static str>,
    /// The kind it began with, until one is chosen here. An account with nothing but money
    /// makes it a ledger.
    kind: Option<Kind>,
    pub armed: Armed<String>,
    /// The draft before anything was typed.
    start: Draft,
    /// The way out that waits for a second press, as in [`Editor::may_leave`].
    pub leaving: Armed<String>,
    /// The step it was opened on. Cancelling an edit goes back to a summary.
    opened: Step,
}

impl Editor {
    /// Starts a new record. One without a service begins with the picker.
    pub(super) fn add(record: Record, today: NaiveDate) -> Self {
        let picked = record.provider.is_empty();
        let plan = Plan::new("per_1".into(), record.terms.clone(), today);
        let suggested = (record.bound() && !record.terms.plan_name.is_empty())
            .then(|| record.terms.plan_name.clone());
        let mut editor = Self {
            step: if picked { Step::Picker } else { Step::Form },
            picked,
            kind: picked.then_some(record.kind),
            beside: 0.0,
            ..Self::with(record, vec![plan], None, today)
        };
        editor.plans[0].suggested_name = suggested;
        editor
    }

    /// Opens a saved record on its summary, or on the form.
    pub(super) fn edit(record: &Record, step: Step, today: NaiveDate) -> Self {
        let periods = &record.periods;
        let plans: Vec<_> = (0..periods.len())
            .map(|index| Plan::open(&periods[index], periods.get(index + 1), today))
            .collect();
        Self {
            step,
            opened: step,
            ..Self::with(record.clone(), plans, Some(record.clone()), today)
        }
    }

    fn with(record: Record, plans: Vec<Plan>, saved: Option<Record>, today: NaiveDate) -> Self {
        let entry = Entry::new(today);
        Self {
            saved,
            error: None,
            busy: false,
            icon: None,
            icon_refused: None,
            start: (record.clone(), plans.clone(), entry.clone()),
            leaving: Armed(None),
            record,
            open: plans.len().saturating_sub(1),
            plans,
            entry,
            step: Step::Form,
            picked: false,
            beside: 0.0,
            search: String::new(),
            choosing_account: false,
            kind: None,
            armed: Armed(None),
            opened: Step::Form,
        }
    }

    pub(super) fn step(&self) -> Step {
        self.step
    }

    fn draft(&self) -> Draft {
        let mut plans = self.plans.clone();
        for plan in &mut plans {
            // Only shows an empty field.
            plan.dated = false;
            plan.suggested_name = None;
        }
        (self.record.clone(), plans, self.entry.clone())
    }

    /// Whether closing would lose something.
    pub(super) fn changed(&self) -> bool {
        self.draft() != self.start
    }

    /// Whether the editor may close, or make way for another record. With unsaved changes that
    /// takes a second press on the same way out, which [`Editor::asks`] names until then.
    pub(super) fn may_leave(&mut self, ctx: &egui::Context, way: &str) -> bool {
        if !self.changed() || self.leaving.press(ctx, &way.to_owned()) {
            return true;
        }
        // The picker has no button that could ask.
        if self.step == Step::Picker {
            self.step = Step::Form;
        }
        ctx.request_repaint();
        false
    }

    /// Whether this way out waits for its second press.
    pub(super) fn asks(&self, way: &str) -> bool {
        self.leaving.is(&way.to_owned())
    }

    /// What the panel around the editor says it holds: a title and a line under it.
    pub(super) fn heading(&self, ui: &Ui, today: NaiveDate) -> (String, String) {
        let language = desktop_locale::language(ui);
        let Some(saved) = &self.saved else {
            let text =
                ["Add subscription", "Subscriptions"].map(|text| language.phrase(text).into());
            return text.into();
        };
        let plan = plan_name(ui, saved, today);
        let kind = match saved.kind {
            Kind::Subscription => "Subscription",
            Kind::TopUp => "Top-ups",
        };
        let detail = if plan.is_empty() {
            language.phrase(kind).into()
        } else {
            plan
        };
        (services::shown(language, saved).into(), detail)
    }

    /// Everything but the [`Editor::footer`].
    pub(super) fn ui(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        if self.busy {
            ui.disable();
        }
        style(ui);
        self.take_icon(ui.ctx());
        let outcome = match self.step {
            Step::Picker => {
                self.picker(ui, data);
                None
            }
            Step::Summary => self.summary(ui, data),
            Step::Form => self.form(ui, data),
        };
        if let Some(error) = &self.error {
            let color = Palette::workspace(ui).error;
            let error = error.text(desktop_locale::language(ui));
            egui::Frame::new()
                .fill(Look::of(ui).tint(color, 0.14))
                .corner_radius(8)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(error).size(scaled(ui, 11.0)).color(color));
                });
        }
        outcome
    }

    fn picker(&mut self, ui: &mut Ui, data: Data<'_>) {
        let look = Look::of(ui);
        let language = desktop_locale::language(ui);
        let hint = language.phrase("Search services");
        ui.visuals_mut().text_edit_bg_color = Some(look.tint(look.sunken, 0.48));
        let search = rows::text_edit(&mut self.search)
            .margin(egui::Margin {
                left: 25,
                right: 8,
                top: 3,
                bottom: 3,
            })
            .hint_text(hint)
            .desired_width(ui.available_width() - self.beside);
        let search = ui.add(search);
        ui.ctx()
            .accesskit_node_builder(search.id, |node| node.set_label(hint));
        let mark = search.rect.left_center() + vec2(14.0, 0.0);
        let mark = Rect::from_center_size(mark, Vec2::splat(12.0));
        paint(ui.painter(), icons::SEARCH, mark, look.muted);

        let search = self.search.trim().to_lowercase();
        let accounts = |id: &str| {
            let of = data.accounts.iter().filter(|account| account.service == id);
            of.count()
        };
        let mut found: Vec<_> = SERVICES
            .into_iter()
            .filter(|(_, name)| name.to_lowercase().contains(&search))
            .map(|(id, name)| (id, name, accounts(id)))
            .collect();
        found.sort_by_key(|(_, name, _)| name.to_lowercase());
        found.push((CUSTOM, language.phrase("Custom"), 0));
        let palette = Palette::workspace(ui);
        const GAP: f32 = 6.0;
        const HEIGHT: f32 = 64.0;
        for (heading, signed_in) in [("Signed-in accounts", true), ("All services", false)] {
            let listed: Vec<_> = found
                .iter()
                .filter(|(_, _, count)| (*count > 0) == signed_in)
                .collect();
            if listed.is_empty() {
                continue;
            }
            ui.add_space(if signed_in { 3.0 } else { 5.0 });
            let heading = language.phrase(heading).to_uppercase();
            ui.label(bold(ui, heading).size(scaled(ui, 9.0)).color(look.muted));
            ui.add_space(5.0);
            let width = ui.available_width();
            let columns = (((width + GAP) / (68.0 + GAP)) as usize).max(1);
            let tile = (width + GAP) / columns as f32 - GAP;
            let lines = listed.len().div_ceil(columns) as f32;
            let size = vec2(width, lines * (HEIGHT + GAP) - GAP);
            let (_, area) = ui.allocate_space(size);
            for (place, &&(id, name, count)) in listed.iter().enumerate() {
                let (row, column) = ((place / columns) as f32, (place % columns) as f32);
                let from = area.min + vec2(column * (tile + GAP), row * (HEIGHT + GAP));
                let rect = Rect::from_min_size(from, vec2(tile, HEIGHT));
                let response = ui.interact(rect, ui.make_persistent_id(id), Sense::click());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                let lit = response.hovered();
                let (fill, line) = if lit { (0.07, 0.08) } else { (0.03, 0.08) };
                let line = Stroke::new(1.0, look.line(line));
                crate::desktop_look::bordered(ui.painter(), rect, 9, look.overlay(fill), line);
                let (letter, color) = if id == CUSTOM {
                    ("+", palette.text)
                } else {
                    (name, services::service_color(id, palette))
                };
                let icon = rect.center_top() + vec2(0.0, 24.0);
                let icon = Rect::from_center_size(icon, Vec2::splat(28.0));
                services::paint_tile(ui, icon, id, letter, color);
                let small = |size| font(ui, size);
                let middle = rect.center_bottom() - vec2(0.0, 13.0);
                let (center, room) = (Align2::CENTER_CENTER, tile - 6.0);
                let ink = if lit { look.text } else { look.readable() };
                drawer::text(ui, middle, center, name, small(9.0), ink, room);
                if count > 0 {
                    let corner = rect.right_top() + vec2(-6.0, 5.0);
                    let count = count.to_string();
                    let at = Align2::RIGHT_TOP;
                    ui.painter().text(corner, at, count, small(8.0), look.text);
                }
                if response.clicked() {
                    self.pick(id);
                }
            }
        }
    }

    fn pick(&mut self, id: &str) {
        self.step = Step::Form;
        if self.record.provider == id {
            return;
        }
        let changed = self.changed();
        self.suggest_plan(None);
        self.record.provider = id.into();
        self.record.binding = Binding::default();
        self.record.binding_mode = Some(BindingMode::None);
        if id == CUSTOM && self.record.custom_color.is_empty() {
            self.record.custom_color = format!("#{:06x}", services::CUSTOM_COLORS[0]);
        }
        // A service alone is chosen again in one click.
        if !changed {
            self.start = self.draft();
        }
    }

    /// The service, its plan and what it has cost so far.
    fn head(&mut self, ui: &mut Ui, data: Data<'_>) {
        let language = desktop_locale::language(ui);
        let look = Look::of(ui);
        let mut name = services::shown(language, &self.record).to_owned();
        let color = services::color(&self.record, Palette::workspace(ui));
        let width = ui.available_width() - self.beside;
        let (_, rect) = ui.allocate_space(vec2(width, 36.0));
        let tile = Rect::from_min_size(rect.min, Vec2::splat(36.0));
        services::paint_record(ui, tile, &self.record, &name, color);
        if self.step == Step::Form && self.record.is_custom() {
            self.icon_button(ui, tile);
        }
        let facts = match &self.saved {
            None => language.phrase("New record").into(),
            Some(record) => {
                let plan = plan_name(ui, record, data.key.today);
                if !plan.is_empty() {
                    name = format!("{name} · {plan}");
                }
                let first = record
                    .plans()
                    .first()
                    .map(|plan| plan.start_date)
                    .or_else(|| record.payments().last().map(|entry| entry.date))
                    .filter(|day| *day <= data.key.today);
                let since = first.map(|day| {
                    language.fill("Since {date}", &[("date", &language.full_date(day))])
                });
                let (text, paid) = if record.kind == Kind::TopUp {
                    // As on the card, a top-up dated ahead counts.
                    let code = &record.terms.currency;
                    let paid = currency::spoken_price(language, code, record.topped_up());
                    ("Topped up {total}", paid)
                } else {
                    ("Paid {total}", paid_to_date(ui, record, data))
                };
                let paid = language.fill(text, &[("total", &paid)]);
                since
                    .into_iter()
                    .chain([paid])
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
        };
        let response = ui.interact(rect, ui.make_persistent_id("head"), Sense::hover());
        let label = format!("{name} {facts}");
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
        let (left, width) = (tile.right() + 10.0, rect.right() - tile.right() - 10.0);
        let (above, below) = (rect.center().y - 7.5, rect.center().y + 10.5);
        let at = Align2::LEFT_CENTER;
        let title = bold_font(ui, 14.0);
        drawer::text(ui, pos2(left, above), at, &name, title, look.text, width);
        let small = font(ui, 11.0);
        drawer::text(ui, pos2(left, below), at, &facts, small, look.muted, width);
        ui.add_space(9.0);
    }

    /// The tile of a custom service takes another icon.
    fn icon_button(&mut self, ui: &mut Ui, tile: Rect) {
        let label = if self.record.custom_icon.is_empty() {
            "Upload PNG or SVG"
        } else {
            "Change icon"
        };
        let label = phrase(ui, label);
        let button = ui.interact(tile, ui.make_persistent_id("icon"), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
        let look = Look::of(ui);
        let badge = Rect::from_center_size(tile.max - Vec2::splat(5.0), Vec2::splat(14.0));
        ui.painter().circle_filled(badge.center(), 7.0, look.text);
        let pencil = Rect::from_center_size(badge.center(), Vec2::splat(8.0));
        paint(ui.painter(), icons::EDIT, pencil, ui.visuals().panel_fill);
        if button.hovered() || button.has_focus() {
            let color = if button.has_focus() {
                look.accent
            } else {
                look.line(0.3)
            };
            let ring = Stroke::new(1.0, color);
            ui.painter()
                .rect_stroke(tile, 10, ring, egui::StrokeKind::Outside);
        }
        let button = button.on_hover_cursor(egui::CursorIcon::PointingHand);
        if !button.on_hover_text(label).clicked() {
            return;
        }
        if let Some(path) = file_picker::open(label, "PNG, SVG", "*.png;*.svg") {
            let reading = service_icon::Reading::start(path, ui.ctx());
            self.icon_refused = reading.is_err().then_some(service_icon::REFUSED);
            self.icon = reading.ok();
        }
    }

    /// Takes over the chosen icon once it is read.
    fn take_icon(&mut self, ctx: &egui::Context) {
        let Some(icon) = self.icon.as_ref().and_then(|icon| icon.poll(ctx)) else {
            return;
        };
        // An answer that comes after this one has nowhere to go.
        self.icon = None;
        self.icon_refused = icon.as_ref().err().copied();
        if let Ok(icon) = icon
            && self.record.is_custom()
        {
            self.record.custom_icon = icon;
        }
    }

    fn icon_rows(&mut self, ui: &mut Ui) {
        if let Some(text) = self.icon_refused {
            let color = Palette::workspace(ui).error;
            ui.label(
                RichText::new(phrase(ui, text))
                    .size(scaled(ui, 10.0))
                    .color(color),
            );
        }
        if self.record.custom_icon.is_empty() {
            return;
        }
        let styles = [(false, "Original"), (true, "Monochrome")];
        let flat = &mut self.record.custom_icon_monochrome;
        rows::segments_row(ui, "Icon style", flat, &styles);
        rows::row(ui, "Icon", None, 28.0, |ui, _| {
            if rows::icon_button(ui, icons::REMOVE, phrase(ui, "Remove icon")).clicked() {
                self.icon = None;
                self.record.custom_icon.clear();
                self.record.custom_icon_monochrome = false;
            }
        });
    }

    fn summary(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        self.head(ui, data);
        rows::sheet(ui, |ui| self.facts(ui, data))
    }

    fn facts(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        let language = desktop_locale::language(ui);
        let today = data.key.today;
        let record = self.saved.clone()?;
        let on = |day| cards::dated(language, day, today);
        if record.kind == Kind::TopUp {
            let count = record.payments().len();
            let entries = language.fill("{count} entries", &[("count", &count)]);
            let last = record.last_top_up().map(|entry| {
                let code = &record.terms.currency;
                let paid = currency::spoken_price(language, code, entry.amount_minor);
                format!("{} · {paid}", language.named_date(entry.date, today))
            });
            let add = Some((icons::PLUS, "Add top-up"));
            let (label, value) =
                last.map_or(("Entries", entries.clone()), |last| ("Last top-up", last));
            if fact(ui, label, value, add) {
                self.step = Step::Form;
            }
            if label != "Entries" {
                fact(ui, "Entries", entries, None);
            }
        } else if let Some(plan) = record.current(today) {
            let name = limit_settings::account_label(ui.ctx(), &plan.terms.plan_name);
            let separator = if name.is_empty() { "" } else { " · " };
            let plan = format!("{name}{separator}{}", plan_price(language, &plan.terms));
            if fact(ui, "Plan", plan, Some((icons::SWITCH, "Switch plan"))) {
                self.switch(today);
            }
            let next = record.next_renewal(today);
            match (next, record.ends()) {
                (Some(next), _) => {
                    let stop = Some((icons::PAUSE, "Stop renewing"));
                    if fact(ui, "Next charge", on(next), stop) {
                        self.set_renewing(false, today);
                    }
                }
                (None, Some(end)) if end > today => {
                    let resume = Some((icons::REFRESH, "Resume"));
                    if fact(ui, "Valid until", on(end), resume) {
                        self.set_renewing(true, today);
                    }
                }
                (None, Some(end)) => {
                    let again = Some((icons::REFRESH, "Resubscribe"));
                    if fact(ui, "Ended", language.named_date(end, today), again) {
                        self.switch(today);
                    }
                }
                (None, None) => {}
            }
        }

        let account = cards::account_name(ui, &record, data);
        let choices = services::choices(data.records, data.accounts);
        // One account can hold a plan and a top-up ledger. The other one starts from here.
        let other = match record.kind {
            Kind::Subscription => Kind::TopUp,
            Kind::TopUp => Kind::Subscription,
        };
        let held = services::matched(&record, &choices);
        let missing = held.filter(|held| taken(data, &choices, held, other, None).is_none());
        let action = missing.map(|_| match other {
            Kind::TopUp => (icons::PLUS, "Add top-up"),
            Kind::Subscription => (icons::PLUS, "Add plan"),
        });
        let mut outcome = None;
        if !record.is_custom() || !account.is_empty() {
            let label = if record.bound() || account.is_empty() {
                "Account"
            } else {
                "Account name"
            };
            let shown = if account.is_empty() {
                language.phrase("Not bound").into()
            } else {
                account
            };
            if fact(ui, label, shown, action) {
                outcome = missing.map(|held| {
                    Outcome::Add(Box::new(Record {
                        provider: record.provider.clone(),
                        kind: other,
                        binding_mode: Some(BindingMode::Account),
                        binding: held.binding.clone(),
                        terms: Terms {
                            plan_name: held.plan.clone().unwrap_or_default(),
                            ..Terms::default()
                        },
                        ..Record::default()
                    }))
                });
            }
        }
        if !record.note.is_empty() {
            let text = limit_settings::account_label(ui.ctx(), &record.note);
            fact(ui, "Note", text.as_ref(), None);
        }
        if record.periods.len() > 1 {
            rows::rule(ui);
            title(ui, "History");
            let color = services::color(&record, Palette::workspace(ui));
            for (index, period) in record.periods.iter().enumerate().rev() {
                let start = language.named_date(period.start_date, today);
                let stop = period.stop();
                let live = stop.is_none_or(|stop| stop > today);
                let dates = plan_dates(
                    language,
                    &start,
                    stop.map(|stop| language.named_date(stop, today)).as_deref(),
                    period.terms.auto_renew && stop.is_none(),
                );
                let price = plan_price(language, &period.terms);
                let name = shown_plan(ui, &period.terms.plan_name);
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), scaled(ui, PLAN)));
                paint_plan(ui, rect, &name, &dates, &price, live.then_some(color));
                let id = ui.make_persistent_id(("plan", index));
                let label = format!("{name} {dates} {price}");
                let role = egui::Role::Label;
                ui.interact(rect, id, Sense::hover())
                    .widget_info(|| egui::WidgetInfo::labeled(role, true, &label));
                if index > 0 {
                    rail(ui, rect.left(), rect.bottom() - 12.0, rect.bottom() + 15.0);
                }
            }
        }
        outcome
    }

    /// Adds a plan from today that replaces the latest one.
    fn switch(&mut self, today: NaiveDate) {
        self.step = Step::Form;
        self.error = None;
        let before = self.plans.last().cloned();
        if let Some(latest) = self.plans.last_mut() {
            latest.hand_over(today);
        }
        let plan = self.new_plan(before.as_ref(), today);
        self.plans.push(Plan {
            replaced: before.map(Box::new),
            ..plan
        });
        self.open = self.plans.len() - 1;
    }

    /// Adds a plan before the first one, one cycle earlier.
    fn add_earlier(&mut self, today: NaiveDate) {
        self.error = None;
        let first = self.plans.first();
        let start = first
            .and_then(|plan| {
                let months = chrono::Months::new(plan.period.terms.months());
                date(&plan.start)?.checked_sub_months(months)
            })
            .map_or(today, |start| start.min(today));
        let mut plan = self.new_plan(first, start);
        plan.renewing = false;
        self.plans.insert(0, plan);
        self.open = 0;
    }

    fn new_plan(&self, beside: Option<&Plan>, start: NaiveDate) -> Plan {
        let beside = beside.map(|plan| &plan.period.terms);
        let terms = beside.map_or_else(Terms::default, |terms| Terms {
            currency: terms.currency.clone(),
            interval: terms.interval,
            interval_count: terms.interval_count,
            ..Terms::default()
        });
        let used = self.plans.iter().map(|plan| plan.period.id.as_str());
        Plan::new(unused("per", used), terms, start)
    }

    fn remove_plan(&mut self) {
        if self.plans.len() < 2 {
            return;
        }
        self.error = None;
        let last = self.open == self.plans.len() - 1;
        let removed = self.plans.remove(self.open);
        if last && let Some(latest) = self.plans.last_mut() {
            match removed.replaced {
                // Taking back a switch gives the plan before it the schedule it had.
                Some(before) if before.period.id == latest.period.id => {
                    latest.renewing = before.renewing;
                    latest.date = before.date;
                    latest.moved = before.moved;
                }
                _ if latest.date.is_empty() => latest.renewing = true,
                _ => {}
            }
        }
        self.open = self.open.min(self.plans.len() - 1);
    }

    /// Puts the plans in date order. The plan that becomes the latest renews, unless it has an
    /// end of its own.
    fn sort_plans(&mut self) {
        let id = |plan: Option<&Plan>| plan.map(|plan| plan.period.id.clone());
        let (open, latest) = (id(self.plans.get(self.open)), id(self.plans.last()));
        self.plans.sort_by_key(|plan| date(&plan.start));
        self.open = self
            .plans
            .iter()
            .position(|plan| Some(&plan.period.id) == open.as_ref())
            .unwrap_or(0);
        if id(self.plans.last()) == latest {
            return;
        }
        for plan in &mut self.plans {
            if Some(&plan.period.id) == latest.as_ref() && plan.renewing {
                plan.moved = date(&plan.date).or(plan.moved);
                plan.date.clear();
                plan.renewing = false;
            }
        }
        if let Some(plan) = self.plans.last_mut() {
            plan.renewing = plan.date.is_empty();
        }
    }

    fn set_renewing(&mut self, renewing: bool, today: NaiveDate) {
        self.step = Step::Form;
        if let Some(plan) = self.plans.last_mut() {
            plan.set_renewing(renewing, today);
        }
    }

    fn form(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        if self.picked && link(ui, icons::CHEVRON_LEFT, "Services").clicked() {
            self.step = Step::Picker;
            self.error = None;
        }
        self.head(ui, data);
        if self.record.is_custom() {
            rows::sheet(ui, |ui| {
                let name = "e.g. ChatGPT Web, Midjourney";
                field(ui, "Service name", &mut self.record.custom_name, name);
                let automatic = services::color(&self.record, Palette::workspace(ui));
                rows::row(ui, "Brand color", None, f32::INFINITY, |ui, _| {
                    cards::swatches(ui, &mut self.record.custom_color, automatic);
                });
                self.icon_rows(ui);
            });
        }
        if self.saved.is_none() {
            if kinds(ui, &mut self.record.kind) {
                self.kind = None;
            }
            ui.add_space(11.0);
        }
        rows::sheet(ui, |ui| self.account(ui, data));
        let outcome = self.accounts(ui, data);
        let today = data.key.today;
        match self.record.kind {
            Kind::Subscription => self.plans_ui(ui, today),
            Kind::TopUp => self.top_ups_ui(ui, today),
        }
        ui.add_space(6.0);
        rows::sheet(ui, |ui| {
            let hint = "optional, e.g. Team seat / promo";
            field(ui, "Note", &mut self.record.note, hint);
        });
        outcome
    }

    fn kind_for(&self, account: &Account) -> Kind {
        match self.kind {
            Some(_) if account.only_money => Kind::TopUp,
            first => first.unwrap_or(self.record.kind),
        }
    }

    /// The account the record is bound to, or a name typed for it.
    fn account(&mut self, ui: &mut Ui, data: Data<'_>) {
        if !self.record.is_custom() {
            let choices = services::choices(data.records, data.accounts);
            let name = match services::matched(&self.record, &choices) {
                Some(held) => {
                    let [name, facts] = held.named(ui, &choices);
                    let facts = held.shown.is_none().then_some(facts);
                    let facts = facts.filter(|facts| !facts.is_empty());
                    [name]
                        .into_iter()
                        .chain(facts)
                        .collect::<Vec<_>>()
                        .join(" · ")
                }
                None if self.record.bound() => phrase(ui, "Account unspecified").into(),
                None => phrase(ui, "Not bound").into(),
            };
            let name = RichText::new(name).color(Look::of(ui).muted);
            let known = choices
                .iter()
                .any(|choice| choice.service == self.record.provider);
            let change = (known || self.record.bound()).then_some((icons::SWITCH, "Change"));
            if fact(ui, "Account", name, change) {
                self.choosing_account = !self.choosing_account;
            }
        }
        if !self.record.bound() {
            let hint = "Optional, e.g. Personal";
            field(
                ui,
                "Account name",
                &mut self.record.custom_account_name,
                hint,
            );
        }
    }

    /// The accounts to choose from: the free ones, those that lead to the record they already
    /// have, and none.
    fn accounts(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        if !self.choosing_account || self.record.is_custom() {
            return None;
        }
        let choices = services::choices(data.records, data.accounts);
        let held = services::matched(&self.record, &choices).cloned();
        let id = self.saved.as_ref().map(|record| record.id.as_str());
        let mine = choices
            .iter()
            .filter(|choice| choice.service == self.record.provider);
        let mut mine: Vec<_> = mine
            .map(|choice| {
                let kind = self.kind_for(choice);
                (choice, kind, taken(data, &choices, choice, kind, id))
            })
            .collect();
        mine.sort_by_key(|(_, _, holder)| holder.is_some());
        let mut outcome = None;
        for (choice, kind, holder) in mine {
            let [name, mut facts] = choice.named(ui, &choices);
            if let Some(holder) = holder {
                let asks = self.asks(&holder.id);
                let state = if asks { DISCARD } else { "Already recorded" };
                let apart = if facts.is_empty() { "" } else { " · " };
                facts = format!("{facts}{apart}{}", phrase(ui, state));
            }
            ui.add_space(1.0);
            let chosen = holder.is_none().then_some(held.as_ref() == Some(choice));
            if !account_row(ui, Some(&choice.service), [&name, &facts], chosen) {
                continue;
            }
            if let Some(holder) = holder {
                outcome = Some(Outcome::Open(holder.id.clone()));
                continue;
            }
            if chosen == Some(false) {
                self.record.kind = kind;
                self.record.binding = choice.binding.clone();
                self.record.binding_mode = Some(BindingMode::Account);
                self.suggest_plan(Some(choice));
            }
            self.choosing_account = false;
        }
        ui.add_space(1.0);
        let none = [phrase(ui, "Not bound to an account"), ""];
        if account_row(ui, None, none, Some(!self.record.bound())) {
            self.suggest_plan(None);
            self.record.binding = Binding::default();
            self.record.binding_mode = Some(BindingMode::None);
            self.choosing_account = false;
        }
        outcome
    }

    /// The plan an account reported is nearly always the one it is paid for. A name that was
    /// typed stays.
    fn suggest_plan(&mut self, account: Option<&Account>) {
        let Some(plan) = self.plans.get_mut(self.open) else {
            return;
        };
        let name = &mut plan.period.terms.plan_name;
        let suggested = plan.suggested_name.take();
        if name.trim().is_empty() || suggested.as_deref() == Some(name.as_str()) {
            let next = account.filter(|_| self.record.kind == Kind::Subscription);
            plan.suggested_name = next.and_then(|account| account.plan.clone());
            *name = plan.suggested_name.clone().unwrap_or_default();
        }
    }

    fn plans_ui(&mut self, ui: &mut Ui, today: NaiveDate) {
        let language = desktop_locale::language(ui);
        let count = self.plans.len();
        let start = self.plans[self.open].start.clone();
        ui.add_space(6.0);
        if count > 1 {
            title(ui, "History");
        }
        let color = services::color(&self.record, Palette::workspace(ui));
        let mut open = self.open;
        let mut remove = false;
        for index in (0..count).rev() {
            let next = self.plans.get(index + 1).map(|next| next.start.clone());
            let plan = &mut self.plans[index];
            let (latest, chosen) = (index + 1 == count, index == self.open);
            let line = if chosen && count > 1 { 0.34 } else { 0.14 };
            let sheet = ui.push_id(plan.period.id.clone(), |ui| {
                rows::sheet_with(ui, line, |ui| {
                    if count > 1 {
                        let renewing = latest && plan.renewing;
                        let day = |text: &str| {
                            date(text).map_or(text.into(), |day| language.named_date(day, today))
                        };
                        let end = match (plan.date.trim(), &next) {
                            ("", Some(next)) => next.trim(),
                            (end, _) => end,
                        };
                        let end = (!renewing && !end.is_empty()).then(|| day(end));
                        let dates =
                            plan_dates(language, &day(&plan.start), end.as_deref(), renewing);
                        let terms = &plan.period.terms;
                        let price = amount(&plan.price, 2).map_or_else(String::new, |minor| {
                            let price = currency::spoken_price(language, &terms.currency, minor);
                            format!("{price} / {}", cards::cadence(language, terms))
                        });
                        let name = shown_plan(ui, terms.plan_name.trim());
                        let label = format!("{name} {dates} {price}");
                        let row = drawer::click_row(ui, "plan", PLAN, &label);
                        let ended = date(&plan.date).is_some_and(|day| day <= today);
                        let live = latest && (plan.renewing || !ended);
                        let rect = row.rect.shrink2(drawer::INSET);
                        paint_plan(ui, rect, &name, &dates, &price, live.then_some(color));
                        if row.clicked() {
                            open = index;
                        }
                    }
                    if chosen {
                        if count > 1 {
                            let line = Stroke::new(1.0, Look::of(ui).line(0.08));
                            let top = ui.cursor().top();
                            ui.painter().hline(ui.max_rect().x_range(), top, line);
                            ui.add_space(1.0);
                        }
                        plan.ui(ui, latest, today);
                        if count > 1 {
                            remove = link(ui, icons::REMOVE, "Remove this plan").clicked();
                        }
                    }
                })
            });
            let rect = sheet.inner.response.rect;
            if index > 0 {
                rail(ui, rect.left() + 11.0, rect.bottom(), rect.bottom() + 9.0);
            }
        }
        let moved = self.plans[self.open].start != start;
        if open != self.open {
            self.open = open;
            self.error = None;
        }
        // Typing a date passes through others, so the order waits until it is complete.
        if moved && date(&self.plans[self.open].start).is_some() {
            self.sort_plans();
        }
        if remove {
            self.remove_plan();
        }
        if self.beside > 0.0 {
            // The two plan actions sit close to the plan on the bottom sheet.
            ui.add_space(-9.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_space(5.0);
            if link(ui, icons::SWITCH, "Switch plan").clicked() {
                self.switch(today);
            }
            if link(ui, icons::HISTORY, "Add an earlier plan").clicked() {
                self.add_earlier(today);
            }
        });
    }

    fn top_ups_ui(&mut self, ui: &mut Ui, today: NaiveDate) {
        ui.add_space(6.0);
        rows::sheet(ui, |ui| {
            let terms = &mut self.record.terms;
            field(ui, "Plan name", &mut terms.plan_name, "optional, e.g. Plus");
            currency_menu(ui, "Currency", &mut terms.currency);
        });
        title(ui, "Top-ups");
        let language = desktop_locale::language(ui);
        let code = &self.record.terms.currency;
        let top_ups = self.record.top_ups.iter().map(|entry| {
            let mut text = currency::recorded_price(code, entry.amount_minor);
            if let Some(credit) = entry.credited() {
                let credit = currency::recorded_price(entry.credited_in(code), credit);
                text = format!("{text} → {credit}");
            }
            (entry.id.clone(), entry.date, text)
        });
        let balances = self.record.balances.iter().enumerate();
        let balances = balances.map(|(index, balance)| {
            let left = currency::recorded_price(code, balance.amount_minor);
            let text = language.fill("Balance {balance}", &[("balance", &left)]);
            (format!("balance {index}"), balance.date, text)
        });
        let entries: Vec<_> = top_ups.chain(balances).collect();
        if entries.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                note(ui, "No top-ups recorded yet.");
                ui.add_space(8.0);
            });
        } else {
            let mut removed = None;
            rows::sheet(ui, |ui| {
                for (id, day, text) in &entries {
                    ui.push_id(id, |ui| {
                        rows::row(ui, &language.full_date(*day), None, 170.0, |ui, _| {
                            let button = if self.armed.is(id) {
                                let color = Palette::workspace(ui).error;
                                let sure = "Click again to remove";
                                rows::text_button(ui, icons::CLOSE, rows::Side::Left, sure, color)
                            } else {
                                rows::icon_button(ui, icons::CLOSE, "Remove")
                            };
                            if button.clicked() && self.armed.press(ui.ctx(), id) {
                                removed = Some(id.clone());
                            }
                            ui.label(text);
                        });
                    });
                }
            });
            if let Some(removed) = removed {
                match removed.strip_prefix("balance ").map(str::parse) {
                    Some(Ok(index)) => drop(self.record.balances.remove(index)),
                    _ => self.record.top_ups.retain(|entry| entry.id != removed),
                }
            }
        }
        let entry = &mut self.entry;
        rows::sheet(ui, |ui| {
            let day = &mut entry.date;
            date_field(ui, "Date", day, None, NaiveDate::MIN..=today, today);
            field(ui, "Paid", &mut entry.paid, "0.00");
            let currency = &mut entry.credit_currency;
            money_field(ui, "Credited", &mut entry.credit, "Optional", currency);
        });
        if link(ui, icons::PLUS, "Add this top-up").clicked() {
            self.error = self.add_top_up(today).err();
        }
        ui.add_space(6.0);
        rows::sheet(ui, |ui| {
            field(ui, "Balance left", &mut self.entry.balance, "Optional");
        });
        if link(ui, icons::PLUS, "Add this balance").clicked() {
            self.error = self.add_balance(today).err();
        }
    }

    fn add_top_up(&mut self, today: NaiveDate) -> Result<(), Problem> {
        let used = self.record.top_ups.iter().map(|entry| entry.id.as_str());
        let id = unused("top", used);
        let entry = self.entry.top_up(&self.record.terms.currency, today, id)?;
        self.record.top_ups.push(entry);
        self.record.settle();
        self.entry.paid.clear();
        self.entry.credit.clear();
        Ok(())
    }

    fn add_balance(&mut self, today: NaiveDate) -> Result<(), Problem> {
        self.record.balances.push(Balance {
            date: self.entry.day(today)?,
            amount_minor: money(&self.entry.balance, &self.record.terms.currency)?,
            extra: Default::default(),
        });
        self.entry.balance.clear();
        Ok(())
    }

    /// The buttons that go under the rest of the editor.
    pub(super) fn footer(&mut self, ui: &mut Ui, data: Data<'_>) -> Option<Outcome> {
        let today = data.key.today;
        let mut outcome = None;
        if self.busy {
            ui.disable();
        }
        style(ui);
        ui.spacing_mut().interact_size.y = 26.0;
        let small = font(ui, if is_sans(ui) { 11.5 } else { 10.0 });
        ui.style_mut()
            .text_styles
            .insert(egui::TextStyle::Button, small.clone());
        let asks = self.asks(CLOSE);
        let cancel = |ui: &mut Ui| {
            let mut text = RichText::new(phrase(ui, if asks { DISCARD } else { "Cancel" }));
            if asks {
                text = text.color(Palette::workspace(ui).error);
            }
            ui.add(egui::Button::new(text).frame_when_inactive(false))
                .clicked()
        };
        let accent = Look::of(ui).accent;
        let ready = self.icon.is_none();
        ui.horizontal(|ui| {
            if let Some(saved) = self.saved.as_ref().filter(|_| self.step != Step::Picker) {
                let id = saved.id.clone();
                let delete = if self.armed.is(&id) {
                    let (color, sure) = (Palette::workspace(ui).error, "Confirm deletion");
                    rows::text_button(ui, icons::REMOVE, rows::Side::Left, sure, color)
                } else {
                    rows::icon_button(ui, icons::REMOVE, "Delete")
                };
                if delete.clicked() && self.armed.press(ui.ctx(), &id) {
                    outcome = Some(Outcome::Delete);
                }
            }
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                let mut primary = |icon, label| {
                    let font = small.clone();
                    // A chosen icon that is still read would be missing from the record.
                    ui.add_enabled_ui(ready, |ui| {
                        rows::outlined_button(ui, icon, label, font, Some(accent)).clicked()
                    })
                    .inner
                };
                match self.step {
                    Step::Picker => {}
                    Step::Summary => {
                        if primary(icons::EDIT, "Edit") {
                            self.step = Step::Form;
                        }
                        return;
                    }
                    Step::Form => {
                        let save = if self.saved.is_some() {
                            "Update subscription"
                        } else {
                            "Save subscription"
                        };
                        if primary(icons::CHECK, save) {
                            outcome = self.save(data);
                        }
                    }
                }
                if cancel(ui) && self.may_leave(ui.ctx(), CLOSE) {
                    outcome = Some(Outcome::Close);
                }
            });
        });
        // Cancelling an edit goes back to the summary it was opened from.
        if outcome == Some(Outcome::Close)
            && self.step == Step::Form
            && self.opened == Step::Summary
            && let Some(saved) = &self.saved
        {
            let now = data.records.iter().find(|record| record.id == saved.id);
            if let Some(now) = now {
                *self = Self::edit(now, Step::Summary, today);
                return None;
            }
        }
        outcome
    }

    fn save(&mut self, data: Data<'_>) -> Option<Outcome> {
        match self.record(data) {
            Ok(record) => {
                self.error = None;
                let restyled = {
                    let look = |record: &Record| {
                        let icon = (record.custom_icon.clone(), record.custom_icon_monochrome);
                        (record.custom_color.clone(), icon)
                    };
                    let saved = self.saved.as_ref();
                    saved.is_some_and(|saved| look(saved) != look(&record))
                };
                Some(Outcome::Save {
                    record: Box::new(record),
                    restyled,
                })
            }
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }

    /// The record this form describes, or why it can't be saved yet.
    fn record(&mut self, data: Data<'_>) -> Result<Record, Problem> {
        let today = data.key.today;
        if self.record.provider.is_empty() {
            return Err("Choose a service first.".into());
        }
        // What is typed but not added yet is part of what saving means.
        if self.record.kind == Kind::TopUp {
            if !(self.entry.paid.trim().is_empty() && self.entry.credit.trim().is_empty()) {
                self.add_top_up(today)?;
            }
            if !self.entry.balance.trim().is_empty() {
                self.add_balance(today)?;
            }
        }
        let mut record = self.record.clone();
        for text in [
            &mut record.custom_name,
            &mut record.custom_account_name,
            &mut record.note,
            &mut record.terms.plan_name,
        ] {
            *text = text.trim().into();
        }
        if record.is_custom() && record.custom_name.is_empty() {
            return Err("Enter a service name for this custom subscription.".into());
        }
        if record.bound() {
            record.custom_account_name.clear();
        }
        match record.kind {
            Kind::TopUp => {
                if record.top_ups.is_empty() && record.balances.is_empty() {
                    return Err("Add at least one top-up.".into());
                }
                let code = &record.terms.currency;
                let digits = |code: &str| currency::price_digits(code).unwrap_or(2);
                let mut balances = record.balances.iter();
                if digits(code) == 0 && balances.any(|entry| entry.amount_minor % 100 != 0) {
                    return Err(whole(code));
                }
                for entry in &record.top_ups {
                    let credit = entry.credited_in(code);
                    if digits(code) == 0 && entry.amount_minor % 100 != 0 {
                        return Err(whole(code));
                    }
                    if digits(credit) == 0 && entry.credited().unwrap_or(0) % 100 != 0 {
                        return Err(whole(credit));
                    }
                }
                record.periods.clear();
                record.start_date = None;
                record.terms.amount_minor = 0;
            }
            Kind::Subscription => {
                self.sort_plans();
                record.periods.clear();
                record.top_ups.clear();
                record.balances.clear();
                for index in 0..self.plans.len() {
                    let next = self.plans.get(index + 1).map(|next| date(&next.start));
                    let start = date(&self.plans[index].start);
                    let checked = if start.is_some() && next == Some(start) {
                        Err("Two plans can't start on the same day.".into())
                    } else {
                        self.plans[index].period(next.flatten(), today)
                    };
                    record
                        .periods
                        .push(checked.inspect_err(|_| self.open = index)?);
                }
            }
        }
        let choices = services::choices(data.records, data.accounts);
        let id = self.saved.as_ref().map(|saved| saved.id.as_str());
        if services::matched(&record, &choices)
            .is_some_and(|held| taken(data, &choices, held, record.kind, id).is_some())
        {
            return Err("This account already has a record. Edit that one instead.".into());
        }
        record.settle();
        Ok(record)
    }
}

/// The record of this kind that already holds an account.
fn taken<'a>(
    data: Data<'a>,
    choices: &[Account],
    account: &Account,
    kind: Kind,
    except: Option<&str>,
) -> Option<&'a Record> {
    data.records.iter().find(|record| {
        record.kind == kind
            && Some(record.id.as_str()) != except
            && services::matched(record, choices) == Some(account)
    })
}

/// One account to choose, or none without a `service`. One that is neither chosen nor free leads to
/// the record it already has.
fn account_row(
    ui: &mut Ui,
    service: Option<&str>,
    [name, facts]: [&str; 2],
    chosen: Option<bool>,
) -> bool {
    let look = Look::of(ui);
    let height = scaled(ui, if service.is_some() { 32.0 } else { 25.0 });
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let label = format!("{name} {facts}");
    response.widget_info(|| {
        let (label, enabled) = (label.trim_end(), ui.is_enabled());
        match chosen {
            Some(chosen) => {
                egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, chosen, label)
            }
            None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
        }
    });
    let picked = chosen == Some(true);
    let fill = match (response.hovered() || picked, chosen, service) {
        (true, ..) => 0.06,
        (_, Some(_), Some(_)) => 0.025,
        _ => 0.0,
    };
    let line = if outlined(&response) {
        look.accent
    } else {
        look.line(if picked { 0.45 } else { 0.08 })
    };
    let line = Stroke::new(1.0, line);
    crate::desktop_look::bordered(ui.painter(), rect, 8, look.overlay(fill), line);
    let (middle, mut left) = (rect.center().y, rect.left() + 8.0);
    if let Some(service) = service {
        let tile = Rect::from_center_size(pos2(left + 10.0, middle), Vec2::splat(20.0));
        let color = services::service_color(service, Palette::workspace(ui));
        services::paint_tile(ui, tile, service, name, color);
        left = tile.right() + 8.0;
    }
    let mark = Rect::from_center_size(pos2(rect.right() - 14.0, middle), Vec2::splat(12.0));
    match chosen {
        None => paint(ui.painter(), icons::CHEVRON_RIGHT, mark, look.muted),
        Some(chosen) => {
            let (radius, line) = if chosen {
                (4.0, Stroke::new(4.0, look.text))
            } else {
                (5.25, Stroke::new(1.5, look.line(0.35)))
            };
            ui.painter().circle_stroke(mark.center(), radius, line);
        }
    }
    let free = service.is_some() && chosen.is_some();
    let ink = if free { look.text } else { look.muted };
    let at = Align2::LEFT_CENTER;
    let start = pos2(left, middle);
    let room = mark.left() - 8.0 - left;
    let title = drawer::text(ui, start, at, name, font(ui, 11.0), ink, room);
    let start = pos2(title.right() + 8.0, middle);
    let room = mark.left() - 8.0 - start.x;
    if !facts.is_empty() && room > 20.0 {
        drawer::text(ui, start, at, facts, font(ui, 9.0), look.muted, room);
    }
    response.clicked()
}

/// The settings look, with rows as tall as Javis gives a form.
fn style(ui: &mut Ui) {
    rows::style(ui);
    // The drawer of the Dashboard has a little more room.
    ui.spacing_mut().interact_size.y = if is_sans(ui) { 31.0 } else { 29.0 };
}

fn title(ui: &mut Ui, text: &str) {
    let text = bold(ui, phrase(ui, text)).size(scaled(ui, 11.0));
    ui.label(text);
    ui.add_space(4.0);
}

fn link(ui: &mut Ui, icon: Icon, label: &str) -> egui::Response {
    let color = Look::of(ui).readable();
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 20.0;
        let small = font(ui, if is_sans(ui) { 11.5 } else { 10.0 });
        ui.style_mut()
            .text_styles
            .insert(egui::TextStyle::Body, small);
        rows::text_button(ui, icon, rows::Side::Left, label, color)
    })
    .inner
}

/// The two kinds of record as halves of one strip. Returns whether one was chosen.
fn kinds(ui: &mut Ui, kind: &mut Kind) -> bool {
    let (_, strip) = ui.allocate_space(vec2(ui.available_width(), 26.0));
    rows::segment_strip(ui, strip);
    let inside = egui::UiBuilder::new().max_rect(strip.shrink(2.0));
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut ui = ui.new_child(inside.layout(layout));
    ui.spacing_mut().item_spacing.x = 2.0;
    let half = (strip.width() - 6.0) / 2.0;
    let mut chosen = false;
    for (value, name) in [
        (Kind::Subscription, "Subscription"),
        (Kind::TopUp, "Top-ups"),
    ] {
        let name = phrase(&ui, name);
        if rows::segment_button(&mut ui, 10.0, name, *kind == value, half).clicked() {
            *kind = value;
            chosen = true;
        }
    }
    chosen
}

/// The plan a record is on, or was last on.
fn plan_name(ui: &Ui, record: &Record, today: NaiveDate) -> String {
    let terms = record
        .current(today)
        .map_or(&record.terms, |plan| &plan.terms);
    limit_settings::account_label(ui.ctx(), &terms.plan_name).into_owned()
}

fn shown_plan(ui: &Ui, name: &str) -> String {
    if name.is_empty() {
        phrase(ui, "Unnamed plan").into()
    } else {
        limit_settings::account_label(ui.ctx(), name).into_owned()
    }
}

/// When a plan ran, as in "Since Aug 10 · renewing" or "Mar 10 → Aug 10".
fn plan_dates(language: Language, start: &str, end: Option<&str>, renewing: bool) -> String {
    if let Some(end) = end {
        return format!("{start} → {end}");
    }
    let text = if renewing {
        "Since {date} · renewing"
    } else {
        "Since {date}"
    };
    language.fill(text, &[("date", &start)])
}

/// The height of a plan in the history.
const PLAN: f32 = 42.0;

/// A plan of the history. The one that runs now has a dot in its service's color.
fn paint_plan(ui: &Ui, rect: Rect, name: &str, dates: &str, price: &str, live: Option<Color32>) {
    let look = Look::of(ui);
    let dot = rect.left_center() + vec2(4.0, 0.0);
    match live {
        Some(color) => {
            let color = services::fill(ui, color);
            ui.painter().circle_filled(dot, 4.0, color);
        }
        None => {
            let line = Stroke::new(1.25, look.muted);
            ui.painter().circle_stroke(dot, 3.5, line);
        }
    }
    let color = if live.is_some() {
        look.text
    } else {
        look.muted
    };
    let (end, size) = (rect.right_center(), font(ui, 12.0));
    let price = drawer::text(
        ui,
        end,
        Align2::RIGHT_CENTER,
        price,
        size,
        color,
        f32::INFINITY,
    );
    let (left, at) = (rect.left() + 18.0, Align2::LEFT_CENTER);
    let width = price.left() - 8.0 - left;
    let (above, below) = (rect.center().y - 7.5, rect.center().y + 8.5);
    let strong = bold_font(ui, 12.0);
    drawer::text(ui, pos2(left, above), at, name, strong, look.text, width);
    let small = font(ui, 10.0);
    drawer::text(ui, pos2(left, below), at, dates, small, look.muted, width);
}

/// The line from a plan to the one before it. `left` is where their dots start.
fn rail(ui: &Ui, left: f32, top: f32, bottom: f32) {
    let line = Stroke::new(1.0, Look::of(ui).line(0.2));
    ui.painter().vline(left + 4.0, top..=bottom, line);
}

pub(super) fn plan_price(language: Language, terms: &Terms) -> String {
    let price = currency::spoken_price(language, &terms.currency, terms.amount_minor);
    format!("{price} / {}", cards::cadence(language, terms))
}

/// Every payment so far, exact in the record's currency when it only ever used one.
pub(super) fn paid_to_date(ui: &Ui, record: &Record, data: Data<'_>) -> String {
    let language = desktop_locale::language(ui);
    let records = std::slice::from_ref(record);
    let today = data.key.today;
    let paid = events(records, NaiveDate::MIN, today, today);
    let code = &record.terms.currency;
    if paid.iter().all(|event| event.currency(records) == code) {
        let amounts = paid.iter().map(|event| event.amount);
        let total = amounts.fold(0, u64::saturating_add);
        currency::spoken_price(language, code, total)
    } else {
        let rates = data.key.frame.rates;
        cards::money(
            language,
            rates,
            paid.iter().map(|event| event.usd(records, rates)).sum(),
        )
    }
}

/// A value with a link beside it. Returns true when the link is pressed.
fn fact(
    ui: &mut Ui,
    label: &str,
    value: impl Into<RichText>,
    action: Option<(Icon, &str)>,
) -> bool {
    let value = value.into();
    let width = |ui: &Ui, text| rows::text_width(ui, phrase(ui, text));
    let link_width = action.map_or(0.0, |(_, name)| width(ui, name) + 34.0);
    let width = rows::text_width(ui, value.text()) + link_width;
    let mut pressed = false;
    rows::row(ui, label, None, width, |ui, _| {
        pressed = action.is_some_and(|(icon, name)| link(ui, icon, name).clicked());
        ui.label(value);
    });
    pressed
}

/// A field without an outline until it is used, with its text at the right.
fn edit(
    ui: &mut Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    title: egui::Id,
) -> egui::Response {
    ui.scope(|ui| {
        let idle = &mut ui.visuals_mut().widgets.inactive;
        idle.bg_stroke = Stroke::NONE;
        let field = rows::text_edit(value)
            .background_color(Color32::TRANSPARENT)
            .align(Align2::RIGHT_CENTER)
            .char_limit(200)
            .desired_width(width)
            .hint_text(phrase(ui, hint));
        ui.add(field).labelled_by(title)
    })
    .inner
}

fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> bool {
    let taken = rows::text_width(ui, phrase(ui, label)) + 34.0;
    let width = (ui.available_width() - taken).max(150.0);
    let mut changed = false;
    rows::row(ui, label, None, width, |ui, title| {
        changed = edit(ui, value, hint, width, title).changed();
    });
    changed
}

/// A row with a date that is typed or picked from a month, and maybe a link. Returns true when
/// the link is pressed.
fn date_field(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    action: Option<(Icon, &str)>,
    days: RangeInclusive<NaiveDate>,
    today: NaiveDate,
) -> bool {
    let link_width = action.map_or(0.0, |(_, name)| {
        rows::text_width(ui, phrase(ui, name)) + 34.0
    });
    let taken = rows::text_width(ui, phrase(ui, label)) + 34.0;
    let width = (ui.available_width() - taken).max(150.0);
    let mut pressed = false;
    rows::row(ui, label, None, width, |ui, title| {
        pressed = action.is_some_and(|(icon, name)| link(ui, icon, name).clicked());
        let chosen = date(value);
        if let Some(day) = billing_calendar::pick(ui, chosen, days, today) {
            *value = day.to_string();
        }
        let gap = ui.spacing().item_spacing.x;
        date_edit(ui, value, width - link_width - 20.0 - gap, title);
    });
    pressed
}

fn typed_day(text: &str, format: &str) -> Option<NaiveDate> {
    // A final dot may be missing, and the first figures of a year aren't one yet.
    let plain = |text: &str| text.trim().trim_end_matches('.').to_owned();
    let day = NaiveDate::parse_from_str(&plain(text), &plain(format)).ok();
    day.filter(|day| day.year() >= 1000)
}

/// A field for a date, which is typed in the way of the language. `value` is always the year, the month and the day, or what was typed when it isn't a date.
fn date_edit(ui: &mut Ui, value: &mut String, width: f32, title: egui::Id) {
    let language = desktop_locale::language(ui);
    let format = language.typed_date();
    // What is being typed stays as it is until the field is left.
    let kept = title.with("typed");
    let typed = ui.data(|data| data.get_temp::<(String, String)>(kept));
    let mut text = match (typed, date(value)) {
        (Some((text, of)), _) if of == *value => text,
        (None, Some(day)) => language.full_date(day),
        (_, Some(day)) => day.format(format).to_string(),
        (_, None) => value.clone(),
    };
    let hint = format
        .replace("%Y", "YYYY")
        .replace("%m", "MM")
        .replace("%d", "DD");
    let field = edit(ui, &mut text, &hint, width, title);
    if field.changed() {
        *value = typed_day(&text, format).map_or_else(|| text.clone(), |day| day.to_string());
    } else if field.gained_focus()
        && let Some(day) = date(value)
    {
        text = day.format(format).to_string();
    }
    let focused = field.has_focus();
    ui.data_mut(|data| {
        if focused {
            data.insert_temp(kept, (text, value.clone()));
        } else {
            data.remove::<(String, String)>(kept);
        }
    });
}

/// A row with a field for an amount and a menu for its currency.
fn money_field(ui: &mut Ui, label: &str, value: &mut String, hint: &str, code: &mut String) {
    let menu = rows::menu_width(ui, code);
    let field = 96.0;
    rows::row(ui, label, None, menu + field + 8.0, |ui, title| {
        ui.scope(|ui| {
            let idle = &mut ui.visuals_mut().widgets.inactive;
            idle.bg_stroke = Stroke::NONE;
            idle.weak_bg_fill = Color32::TRANSPARENT;
            let combo = rows::combo("currency", code.as_str()).width(menu);
            let response = combo.show_ui(ui, |ui| {
                for option in currency::codes() {
                    if ui.selectable_label(option == code, option).clicked() {
                        *code = option.into();
                    }
                }
            });
            let name = phrase(ui, "Currency");
            ui.ctx()
                .accesskit_node_builder(response.response.id, |node| node.set_label(name));
        });
        edit(ui, value, hint, field, title);
    });
}

fn currency_menu(ui: &mut Ui, label: &str, value: &mut String) {
    let chosen = rows::menu(ui, label, value, currency::codes());
    if let Some(code) = chosen.and_then(|index| currency::codes().nth(index)) {
        *value = code.into();
    }
}

#[cfg(test)]
#[path = "billing_editor/tests.rs"]
mod tests;
