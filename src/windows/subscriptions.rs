use super::{
    BenchmarkEvent,
    billing_calendar::{Entry, Kind, Origin},
    currency, emit_benchmark, limit_settings, profile_json,
};
use crate::desktop_locale::{self, Language, fill, phrase};
use crate::desktop_look::rows::{frame, menu_with, note, switch_row, text_edit};
use crate::usage::Tool;
use chrono::{Datelike, Local, Months, NaiveDate};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod schedule;
use schedule::{RenewalMove, Schedule};

const MAX_PLANS: usize = 64;
pub(super) const MAX_PRICE: u64 = 999_999_999;
const DELETE_CONFIRMATION: Duration = Duration::from_secs(4);
/// A second click this soon belongs to a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Interval {
    Month,
    Year,
}

impl Interval {
    fn name(self, count: u32) -> &'static str {
        match (self, count) {
            (Self::Month, 1) => "month",
            (Self::Month, _) => "months",
            (Self::Year, 1) => "year",
            (Self::Year, _) => "years",
        }
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    tool: Tool,
    account: String,
    name: String,
    currency: String,
    hundredths: u64,
    interval: Interval,
    count: u32,
    first_charge: NaiveDate,
    auto_renew: bool,
    custom_date: Option<NaiveDate>,
    #[serde(default, skip_serializing_if = "RenewalMove::is_one_off")]
    renewal_move: RenewalMove,
}

impl Plan {
    fn valid(&self) -> bool {
        valid_label(&self.account, false)
            && valid_label(&self.name, true)
            && (1..=MAX_PRICE).contains(&self.hundredths)
            && currency::price_digits(&self.currency)
                .is_some_and(|digits| digits != 0 || self.hundredths.is_multiple_of(100))
            && (1..=24).contains(&self.count)
            && (1..=9999).contains(&self.first_charge.year())
            && self
                .custom_date
                .is_none_or(|date| date > self.first_charge && date.year() <= 9999)
    }

    fn months(&self) -> u32 {
        match self.interval {
            Interval::Month => self.count,
            Interval::Year => self.count * 12,
        }
    }

    fn anchored(&self, elapsed_months: u32) -> Option<NaiveDate> {
        self.first_charge
            .checked_add_months(Months::new(elapsed_months))
            .filter(|date| date.year() <= 9999)
    }

    fn renewal(&self, today: NaiveDate) -> Option<NaiveDate> {
        if !self.auto_renew {
            return None;
        }
        self.schedule().first_on_or_after(today)
    }

    fn schedule(&self) -> Schedule {
        Schedule::new(
            self.first_charge,
            self.months(),
            self.coverage_end(),
            self.custom_date.filter(|_| self.auto_renew),
            self.renewal_move,
        )
    }

    fn coverage_end(&self) -> Option<NaiveDate> {
        if self.auto_renew {
            None
        } else {
            self.custom_date.or_else(|| self.anchored(self.months()))
        }
    }

    fn active(&self, today: NaiveDate) -> bool {
        self.first_charge <= today && self.coverage_end().is_none_or(|end| end > today)
    }

    fn title(&self, ctx: &egui::Context) -> String {
        let account = limit_settings::account_label(ctx, &self.account);
        format!("{} · {account}", self.tool.name())
    }

    fn label(&self, ctx: &egui::Context) -> String {
        let title = self.title(ctx);
        if self.name.is_empty() {
            title
        } else {
            let name = limit_settings::account_label(ctx, &self.name);
            format!("{title} · {name}")
        }
    }

    /// The plan, its price and the next date, as in "Plus · $20.00 USD / mo · renews 2026-03-31".
    fn details(&self, ctx: &egui::Context, language: Language, today: NaiveDate) -> String {
        let price = currency::recorded_price(&self.currency, self.hundredths);
        let unit = match self.interval {
            Interval::Month => language.phrase("mo"),
            Interval::Year => language.phrase("yr"),
        };
        let every = match &self.count {
            1 => unit.to_owned(),
            count => language.fill("{count} {unit}", &[("count", count), ("unit", &unit)]),
        };
        let mut parts = Vec::new();
        if !self.name.is_empty() {
            parts.push(limit_settings::account_label(ctx, &self.name).into_owned());
        }
        parts.push(format!("{price} / {every}"));
        if let Some(renewal) = self.renewal(today) {
            parts.push(language.fill("renews {date}", &[("date", &renewal)]));
        } else if let Some(end) = self.coverage_end() {
            parts.push(language.fill("ends {date}", &[("date", &end)]));
        }
        parts.join(" · ")
    }
}

pub(super) fn valid_label(label: &str, optional: bool) -> bool {
    (optional || !label.trim().is_empty())
        && label.chars().count() <= 64
        && !label.chars().any(char::is_control)
}

pub(super) fn amount(input: &str, digits: u32) -> Option<u64> {
    let input = input.trim();
    let (whole, fraction) = input.split_once('.').unwrap_or((input, ""));
    if whole.is_empty() && fraction.is_empty()
        || fraction.len() > digits as usize
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let whole = if whole.is_empty() {
        0
    } else {
        whole.parse::<u64>().ok()?
    };
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    let fraction = if input
        .split_once('.')
        .is_some_and(|(_, fraction)| fraction.len() == 1)
    {
        fraction * 10
    } else {
        fraction
    };
    let hundredths = whole.checked_mul(100)?.checked_add(fraction)?;
    (hundredths <= MAX_PRICE).then_some(hundredths)
}

fn price(input: &str, digits: u32) -> Option<u64> {
    amount(input, digits).filter(|value| *value > 0)
}

pub(super) fn date(input: &str) -> Option<NaiveDate> {
    let input = input.trim();
    let date: NaiveDate = input.parse().ok()?;
    (input.len() == 10 && date.year() > 0 && date.to_string() == input).then_some(date)
}

#[derive(Deserialize)]
pub(super) struct Draft {
    tool: Tool,
    account: String,
    name: String,
    currency: String,
    price: String,
    interval: Interval,
    count: u32,
    first_charge: String,
    auto_renew: bool,
    custom_date: String,
    #[serde(default)]
    renewal_move: RenewalMove,
}

impl Draft {
    fn new() -> Self {
        Self {
            tool: Tool::Codex,
            account: String::new(),
            name: String::new(),
            currency: "USD".into(),
            price: String::new(),
            interval: Interval::Month,
            count: 1,
            first_charge: String::new(),
            auto_renew: true,
            custom_date: String::new(),
            renewal_move: RenewalMove::Reanchor,
        }
    }

    fn from_plan(plan: &Plan) -> Self {
        let price = if currency::price_digits(&plan.currency) == Some(0) {
            (plan.hundredths / 100).to_string()
        } else {
            format!("{}.{:02}", plan.hundredths / 100, plan.hundredths % 100)
        };
        Self {
            tool: plan.tool,
            account: plan.account.clone(),
            name: plan.name.clone(),
            currency: plan.currency.clone(),
            price,
            interval: plan.interval,
            count: plan.count,
            first_charge: plan.first_charge.to_string(),
            auto_renew: plan.auto_renew,
            custom_date: plan
                .custom_date
                .map_or_else(String::new, |date| date.to_string()),
            renewal_move: plan
                .custom_date
                .filter(|_| plan.auto_renew)
                .map_or(RenewalMove::Reanchor, |_| plan.renewal_move),
        }
    }

    fn plan(&self, today: NaiveDate) -> Result<Plan, &'static str> {
        let digits = currency::price_digits(&self.currency).ok_or("Choose a billing currency.")?;
        let hundredths = price(&self.price, digits).ok_or(if digits == 0 {
            "Enter a whole-number amount for this currency."
        } else {
            "Enter the amount you pay, with up to two decimal places."
        })?;
        let first_charge =
            date(&self.first_charge).ok_or("Enter the date of the first charge as YYYY-MM-DD.")?;
        if first_charge > today {
            return Err("That date is in the future. Enter the date it actually happened.");
        }
        let custom_date = if self.custom_date.trim().is_empty() {
            None
        } else {
            let date = date(&self.custom_date).ok_or("Enter the date as YYYY-MM-DD.")?;
            if date <= first_charge {
                return Err("That date has to fall after the first charge.");
            }
            Some(date)
        };
        let plan = Plan {
            tool: self.tool,
            name: self.name.trim().into(),
            account: self.account.trim().into(),
            currency: self.currency.clone(),
            hundredths,
            interval: self.interval,
            count: self.count,
            first_charge,
            auto_renew: self.auto_renew,
            custom_date,
            renewal_move: if self.auto_renew && custom_date.is_some() {
                self.renewal_move
            } else {
                RenewalMove::OneOff
            },
        };
        if !plan.valid() {
            return Err("Enter an account and an interval from 1 to 24.");
        }
        Ok(plan)
    }

    fn ui(&mut self, ui: &mut Ui) {
        menu_with(ui, "Provider", self.tool.name(), |ui| {
            for tool in [Tool::Codex, Tool::Claude] {
                ui.selectable_value(&mut self.tool, tool, tool.name());
            }
        });
        text(ui, "Account", &mut self.account, 64);
        hinted(ui, "Plan name", &mut self.name, 64, "optional, e.g. Plus");
        hinted(ui, "Amount", &mut self.price, 32, "0.00");
        let currency = self.currency.clone();
        menu_with(ui, "Currency", &currency, |ui| {
            for code in currency::codes() {
                ui.selectable_value(&mut self.currency, code.into(), code);
            }
        });
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(phrase(ui, "Interval"));
            ui.add(egui::DragValue::new(&mut self.count).range(1..=24))
                .labelled_by(label.id);
            ui.selectable_value(&mut self.interval, Interval::Month, phrase(ui, "Month"));
            ui.selectable_value(&mut self.interval, Interval::Year, phrase(ui, "Year"));
        });
        hinted(ui, "First charge", &mut self.first_charge, 10, "YYYY-MM-DD");
        note(
            ui,
            "The date money first left your account. A free trial start does not count.",
        );
        if switch_row(ui, "Auto-renews", &mut self.auto_renew) {
            self.custom_date.clear();
        }
        let (label, help) = if self.auto_renew {
            (
                "Next charge",
                "Leave empty to work it out from the first charge. Set it only when a trial, plan change or promotion shifted the date once.",
            )
        } else {
            (
                "Valid until",
                "The day the plan runs out. Leave empty for one period after the first charge.",
            )
        };
        hinted(ui, label, &mut self.custom_date, 10, "YYYY-MM-DD");
        note(ui, help);
        if self.auto_renew && !self.custom_date.trim().is_empty() {
            let mut reanchor = self.renewal_move == RenewalMove::Reanchor;
            if ui
                .checkbox(
                    &mut reanchor,
                    phrase(ui, "Use this date for later renewals"),
                )
                .changed()
            {
                self.renewal_move = if reanchor {
                    RenewalMove::Reanchor
                } else {
                    RenewalMove::OneOff
                };
            }
        }
    }
}

pub(super) fn text(ui: &mut Ui, name: &str, value: &mut String, length: usize) {
    hinted(ui, name, value, length, "");
}

fn hinted(ui: &mut Ui, name: &str, value: &mut String, length: usize, hint: &str) {
    let label = ui.label(phrase(ui, name));
    ui.add(
        text_edit(value)
            .char_limit(length)
            .hint_text(phrase(ui, hint)),
    )
    .labelled_by(label.id);
}

#[derive(Serialize)]
pub(super) struct Row {
    pub tool: Tool,
    pub account: String,
    pub price: String,
    pub next_renewal: Option<NaiveDate>,
    pub ends: Option<NaiveDate>,
}

pub(super) struct Subscriptions {
    path: PathBuf,
    plans: Vec<Plan>,
    readable: bool,
    editor: Option<(Option<usize>, Draft)>,
    remove: Option<usize>,
    /// The row in Settings whose delete button waits for a second click.
    armed: Option<(usize, Instant)>,
    owner: Option<egui::ViewportId>,
    message: Option<&'static str>,
    reload_needed: bool,
    benchmark_day: Option<NaiveDate>,
    benchmark_pending: bool,
}

impl Subscriptions {
    pub fn open(directory: &Path) -> Self {
        let path = directory.join("subscriptions.json");
        let read = Self::read(&path);
        let readable = read.is_ok();
        Self {
            path,
            plans: read.unwrap_or_default(),
            readable,
            editor: None,
            remove: None,
            armed: None,
            owner: None,
            message: (!readable).then_some("Could not read the saved subscriptions."),
            reload_needed: !readable,
            benchmark_day: None,
            benchmark_pending: false,
        }
    }

    fn read(path: &Path) -> std::io::Result<Vec<Plan>> {
        profile_json::read::<Vec<Plan>>(path).and_then(|plans| {
            if plans.len() > MAX_PLANS || plans.iter().any(|plan| !plan.valid()) {
                return Err(std::io::ErrorKind::InvalidData.into());
            }
            Ok(plans)
        })
    }

    fn today(&self) -> NaiveDate {
        self.benchmark_day
            .unwrap_or_else(|| Local::now().date_naive())
    }

    fn persist(&mut self, plans: Vec<Plan>) -> Result<(), &'static str> {
        if !self.readable {
            return Err("The saved subscriptions need to be readable before changes can be saved.");
        }
        let saved = Self::read(&self.path).map_err(|_| {
            self.reload_needed = true;
            "Could not read subscriptions on disk. Reload saved plans before trying again."
        })?;
        if self.plans != saved {
            self.reload_needed = true;
            return Err(
                "Subscriptions changed on disk. Cancel this change and reload the saved plans.",
            );
        }
        profile_json::write(&self.path, &plans).map_err(|_| "Could not save the subscriptions.")?;
        self.plans = plans;
        self.armed = None;
        Ok(())
    }

    pub fn save(&mut self, index: Option<usize>, draft: &Draft) -> Result<(), &'static str> {
        let plan = draft.plan(self.today())?;
        if self.plans.iter().enumerate().any(|(i, existing)| {
            Some(i) != index
                && existing.tool == plan.tool
                && existing.account.eq_ignore_ascii_case(&plan.account)
        }) {
            return Err("This account already has a record. Edit that one instead.");
        }
        let mut plans = self.plans.clone();
        if let Some(index) = index {
            *plans
                .get_mut(index)
                .ok_or("The subscription could not be found.")? = plan;
        } else {
            if plans.len() >= MAX_PLANS {
                return Err("You can save up to 64 subscriptions.");
            }
            plans.push(plan);
        }
        self.persist(plans)
    }

    fn delete(&mut self, index: usize) -> Result<(), &'static str> {
        let mut plans = self.plans.clone();
        if index >= plans.len() {
            return Err("The subscription could not be found.");
        }
        plans.remove(index);
        self.persist(plans)
    }

    pub fn monthly_usd(
        &self,
        today: NaiveDate,
        settings: currency::BillingRates,
        provider: Option<Tool>,
    ) -> Option<f64> {
        if !self.readable || self.reload_needed {
            return None;
        }
        self.plans
            .iter()
            .filter(|plan| plan.active(today) && provider.is_none_or(|tool| plan.tool == tool))
            .try_fold(0.0, |total, plan| {
                let next = total
                    + settings.recorded_usd(plan.hundredths, &plan.currency)?
                        / f64::from(plan.months());
                next.is_finite().then_some(next)
            })
    }

    pub(super) fn calendar_entries(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        today: NaiveDate,
        upcoming: bool,
    ) -> Option<Vec<Entry<'_>>> {
        if !self.readable || self.reload_needed {
            return None;
        }
        let mut entries = Vec::new();
        for (index, plan) in self.plans.iter().enumerate() {
            let current = plan.active(today) || plan.first_charge > today;
            let last = if current { end } else { end.min(today) };
            let entry = |day, kind| Entry {
                day,
                kind,
                origin: Origin::Plan(index),
                tool: plan.tool,
                label: if plan.name.is_empty() {
                    &plan.account
                } else {
                    &plan.name
                },
                currency: &plan.currency,
                amount: if kind == Kind::Ends {
                    0
                } else {
                    plan.hundredths
                },
                projected: day > today,
            };
            let mut charges = plan
                .schedule()
                .between(start, last)
                .map(|day| entry(day, Kind::Charge));
            let stop = plan
                .coverage_end()
                .filter(|&stop| current && stop > today && (start..=end).contains(&stop));
            if upcoming {
                entries.extend(
                    charges
                        .next()
                        .or_else(|| stop.map(|day| entry(day, Kind::Ends))),
                );
            } else {
                entries.extend(charges);
                entries.extend(stop.map(|day| entry(day, Kind::Ends)));
            }
        }
        Some(entries)
    }

    pub(super) fn first_payment(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.plans
            .iter()
            .map(|plan| plan.first_charge)
            .filter(|&day| day <= today)
            .min()
    }

    pub(super) fn amortized_costs(
        &self,
        rates: currency::BillingRates,
    ) -> Option<impl Iterator<Item = Option<super::billing_history::PlanCost>>> {
        (self.readable && !self.reload_needed).then(|| {
            self.plans.iter().map(move |plan| {
                Some(super::billing_history::PlanCost {
                    tool: plan.tool,
                    first: plan.first_charge,
                    end: plan.coverage_end(),
                    monthly: rates.recorded_usd(plan.hundredths, &plan.currency)?
                        / f64::from(plan.months()),
                })
            })
        })
    }

    pub(super) fn edit_calendar_entry(&mut self, index: usize, ctx: &egui::Context) -> bool {
        let viewport = ctx.viewport_id();
        let Some(plan) = self
            .plans
            .get(index)
            .filter(|_| self.owner.is_none_or(|owner| owner == viewport))
        else {
            return false;
        };
        self.owner = Some(viewport);
        self.editor = Some((Some(index), Draft::from_plan(plan)));
        self.remove = None;
        self.message = None;
        super::billing::repaint(ctx);
        true
    }

    pub fn benchmark(&mut self, day: Option<NaiveDate>, item: Option<(Option<usize>, Draft)>) {
        if let Some(day) = day {
            self.benchmark_day = Some(day);
        }
        if let Some((index, item)) = item {
            self.message = self.save(index, &item).err();
        }
        self.benchmark_pending = true;
    }

    pub fn ui(&mut self, ui: &mut Ui, settings: currency::BillingRates) {
        let viewport = ui.ctx().viewport_id();
        let owner = self.owner;
        let can_edit = self.owner.is_none_or(|owner| owner == viewport);
        if !can_edit {
            ui.small(phrase(ui, "An edit is open in the other window."));
        }
        let today = self.today();
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(60));
        ui.heading(phrase(ui, "Subscriptions"));
        let monthly = self.monthly_usd(today, settings, None);
        if self.readable {
            let amount = monthly.map(|usd| settings.display().cost(usd, 0, 0));
            ui.label(amount.map_or_else(
                || phrase(ui, "Monthly equivalent unavailable").into(),
                |amount| format!("{}  {amount}", phrase(ui, "Monthly equivalent")),
            ));
        }
        self.problem_ui(ui, can_edit);
        if self.editor.is_none()
            && ui
                .add_enabled(
                    can_edit && self.readable,
                    egui::Button::new(phrase(ui, "Add subscription")),
                )
                .clicked()
        {
            self.edit(viewport, None);
        }
        let mut edit = None;
        egui::ScrollArea::vertical()
            .id_salt("subscriptions")
            .show(ui, |ui| {
                if self.plans.is_empty() && self.editor.is_none() && self.readable {
                    ui.label(phrase(ui, "No subscriptions yet"));
                }
                for (index, plan) in self.plans.iter().enumerate() {
                    ui.separator();
                    ui.label(plan.label(ui.ctx()));
                    let value = currency::recorded_price(&plan.currency, plan.hundredths);
                    let unit = phrase(ui, plan.interval.name(plan.count));
                    let gaps: [(&str, &dyn std::fmt::Display); 3] =
                        [("price", &value), ("count", &plan.count), ("unit", &unit)];
                    ui.label(fill(ui, "{price} every {count} {unit}", &gaps));
                    if let Some(renewal) = plan.renewal(today) {
                        ui.label(format!("{} {renewal}", phrase(ui, "Next renewal")));
                    } else if let Some(end) = plan.coverage_end() {
                        let status = if plan.active(today) {
                            "Coverage ends"
                        } else {
                            "Ended"
                        };
                        ui.label(format!("{} {end}", phrase(ui, status)));
                    }
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(can_edit, egui::Button::new(phrase(ui, "Edit")))
                                .clicked()
                            {
                                edit = Some(index);
                            }
                            if ui
                                .add_enabled(can_edit, egui::Button::new(phrase(ui, "Remove")))
                                .clicked()
                            {
                                self.owner = Some(viewport);
                                self.editor = None;
                                self.remove = Some(index);
                            }
                        });
                    });
                }
            });
        if edit.is_some() {
            self.edit(viewport, edit);
        }
        if self.owner == Some(viewport) {
            self.dialogs(ui);
        }
        self.release(ui.ctx(), owner);
        if std::mem::take(&mut self.benchmark_pending) {
            let rows = self
                .plans
                .iter()
                .map(|plan| Row {
                    tool: plan.tool,
                    account: plan.account.clone(),
                    price: currency::recorded_price(&plan.currency, plan.hundredths),
                    next_renewal: plan.renewal(today),
                    ends: plan.coverage_end(),
                })
                .collect();
            emit_benchmark(BenchmarkEvent::Subscriptions {
                rows,
                monthly_usd: monthly,
                error: self.message,
            });
        }
    }

    fn problem_ui(&mut self, ui: &mut Ui, can_edit: bool) {
        if let Some(message) = self.message {
            ui.label(phrase(ui, message));
        }
        if self.reload_needed
            && can_edit
            && self.editor.is_none()
            && self.remove.is_none()
            && ui
                .button(phrase(ui, "Reload saved subscriptions"))
                .clicked()
        {
            match Self::read(&self.path) {
                Ok(plans) => {
                    self.plans = plans;
                    self.armed = None;
                    self.readable = true;
                    self.reload_needed = false;
                    self.message = None;
                    super::billing::repaint(ui.ctx());
                }
                Err(_) => self.message = Some("Could not read the saved subscriptions."),
            }
        }
    }

    /// Opens the editor for a saved plan, or for a new one.
    fn edit(&mut self, viewport: egui::ViewportId, index: Option<usize>) {
        let draft = index
            .and_then(|index| self.plans.get(index))
            .map_or_else(Draft::new, Draft::from_plan);
        self.owner = Some(viewport);
        self.editor = Some((index, draft));
        self.remove = None;
        self.message = None;
    }

    /// Lets the other window edit once nothing is open here.
    fn release(&mut self, ctx: &egui::Context, previous: Option<egui::ViewportId>) {
        if self.owner == Some(ctx.viewport_id()) && self.editor.is_none() && self.remove.is_none() {
            self.owner = None;
        }
        if self.owner != previous {
            super::billing::repaint(ctx);
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.readable && self.plans.is_empty()
    }

    pub(super) fn active_count(&self) -> usize {
        let today = self.today();
        self.plans.iter().filter(|plan| plan.active(today)).count()
    }

    /// The saved plans as rows in Settings, with the editor under the row it belongs to.
    pub(super) fn settings_rows(&mut self, ui: &mut Ui) {
        let viewport = ui.ctx().viewport_id();
        let owner = self.owner;
        let can_edit = owner.is_none_or(|owner| owner == viewport);
        if !can_edit {
            note(ui, "An edit is open in the other window.");
        }
        if self.editor.is_none() {
            self.problem_ui(ui, can_edit);
        }
        self.armed = self
            .armed
            .filter(|(_, since)| since.elapsed() < DELETE_CONFIRMATION);
        if self.armed.is_some() {
            ui.ctx().request_repaint_after(DELETE_CONFIRMATION);
        }
        let today = self.today();
        let mut edit = None;
        let mut delete = None;
        for index in 0..self.plans.len() {
            let editing = matches!(self.editor, Some((Some(open), _)) if open == index);
            let armed = self.armed.is_some_and(|(row, _)| row == index);
            ui.push_id(index, |ui| {
                frame(ui, |ui| {
                    let plan = &self.plans[index];
                    ui.label(plan.title(ui.ctx()));
                    note(
                        ui,
                        plan.details(ui.ctx(), desktop_locale::language(ui), today),
                    );
                    ui.add_enabled_ui(can_edit, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button(phrase(ui, if editing { "Cancel" } else { "Edit" }))
                                .clicked()
                            {
                                edit = Some(index);
                            }
                            let label = if armed {
                                "Click again to delete"
                            } else {
                                "Delete"
                            };
                            if ui.button(phrase(ui, label)).clicked() {
                                delete = Some(index);
                            }
                        });
                    });
                    if editing {
                        self.inline_editor(ui);
                    }
                })
            });
        }
        if let Some(index) = edit {
            if matches!(self.editor, Some((Some(open), _)) if open == index) {
                self.cancel_edit();
            } else {
                self.edit(viewport, edit);
            }
        }
        if let Some(index) = delete {
            match self.armed {
                Some((row, since)) if row == index => {
                    if since.elapsed() >= DOUBLE_CLICK {
                        self.armed = None;
                        self.delete_row(index);
                        super::billing::repaint(ui.ctx());
                    }
                }
                _ => {
                    self.armed = Some((index, Instant::now()));
                    ui.ctx().request_repaint();
                }
            }
        }
        self.release(ui.ctx(), owner);
    }

    fn delete_row(&mut self, index: usize) {
        self.message = self.delete(index).err();
        if self.message.is_none()
            && let Some((Some(open), _)) = &mut self.editor
        {
            if *open == index {
                self.editor = None;
            } else if *open > index {
                *open -= 1;
            }
        }
    }

    /// The button that opens and closes the editor for a new plan in Settings.
    pub(super) fn settings_add(&mut self, ui: &mut Ui) {
        let viewport = ui.ctx().viewport_id();
        let owner = self.owner;
        let can_edit = self.readable && owner.is_none_or(|owner| owner == viewport);
        let adding = matches!(self.editor, Some((None, _)));
        let button = egui::Button::new(phrase(ui, "Add subscription")).selected(adding);
        if ui.add_enabled(can_edit, button).clicked() {
            if adding {
                self.cancel_edit();
            } else {
                self.edit(viewport, None);
            }
        }
        if can_edit && matches!(self.editor, Some((None, _))) {
            self.inline_editor(ui);
        }
        self.release(ui.ctx(), owner);
    }

    fn inline_editor(&mut self, ui: &mut Ui) {
        let Some((index, mut draft)) = self.editor.take() else {
            return;
        };
        let (save, cancel) = frame(ui, |ui| {
            draft.ui(ui);
            if let Some(message) = self.message {
                ui.colored_label(ui.visuals().error_fg_color, phrase(ui, message));
            }
            ui.horizontal_wrapped(|ui| {
                let save = ui.button(phrase(ui, save_label(index))).clicked();
                (
                    save,
                    index.is_some() && ui.button(phrase(ui, "Cancel")).clicked(),
                )
            })
            .inner
        });
        self.finish_edit(ui.ctx(), index, draft, save, cancel);
    }

    fn finish_edit(
        &mut self,
        ctx: &egui::Context,
        index: Option<usize>,
        draft: Draft,
        save: bool,
        cancel: bool,
    ) {
        if save {
            self.message = self.save(index, &draft).err();
            super::billing::repaint(ctx);
        }
        if cancel {
            self.cancel_edit();
        } else if !save || self.message.is_some() {
            self.editor = Some((index, draft));
        }
    }

    fn cancel_edit(&mut self) {
        self.editor = None;
        if !self.reload_needed {
            self.message = None;
        }
    }

    pub(super) fn form_open(&self, viewport: egui::ViewportId) -> bool {
        self.owner == Some(viewport) && self.editor.is_some()
    }

    pub(super) fn close_dialogs(&mut self, viewport: egui::ViewportId) -> bool {
        self.armed = None;
        if self.owner != Some(viewport) {
            return false;
        }
        self.editor = None;
        self.remove = None;
        self.owner = None;
        true
    }

    fn dialogs(&mut self, ui: &Ui) {
        if let Some((index, mut draft)) = self.editor.take() {
            let response =
                egui::Modal::new(egui::Id::unique("subscription-editor")).show(ui.ctx(), |ui| {
                    let title = if index.is_some() {
                        "Edit subscription"
                    } else {
                        "Add subscription"
                    };
                    ui.heading(phrase(ui, title));
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().viewport_rect().height() - 130.0).max(80.0))
                        .show(ui, |ui| draft.ui(ui));
                    if let Some(message) = self.message {
                        ui.label(phrase(ui, message));
                    }
                    ui.horizontal(|ui| {
                        (
                            ui.button(phrase(ui, save_label(index))).clicked(),
                            ui.button(phrase(ui, "Cancel")).clicked(),
                        )
                    })
                    .inner
                });
            let (save, cancel) = response.inner;
            self.finish_edit(ui.ctx(), index, draft, save, cancel);
        } else if let Some(index) = self.remove {
            let response =
                egui::Modal::new(egui::Id::unique("subscription-remove")).show(ui.ctx(), |ui| {
                    let plan = self.plans[index].label(ui.ctx());
                    ui.label(fill(
                        ui,
                        "Remove the saved plan for {plan}?",
                        &[("plan", &plan)],
                    ));
                    ui.horizontal(|ui| {
                        (
                            ui.button(phrase(ui, "Remove subscription")).clicked(),
                            ui.button(phrase(ui, "Cancel")).clicked(),
                        )
                    })
                    .inner
                });
            let (remove, cancel) = response.inner;
            if remove {
                self.message = self.delete(index).err();
                super::billing::repaint(ui.ctx());
            }
            if remove || cancel {
                self.remove = None;
            }
        }
    }
}

fn save_label(index: Option<usize>) -> &'static str {
    if index.is_some() {
        "Update subscription"
    } else {
        "Save subscription"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_are_exact_and_respect_currency_precision() {
        assert_eq!(price(".05", 2), Some(5));
        assert_eq!(price("123.4", 2), Some(12_340));
        assert_eq!(price("1000", 0), Some(100_000));
        for invalid in [
            "",
            ".",
            "-1.00",
            "5.999",
            "9.99.1",
            "18446744073709551616",
            "0.00",
        ] {
            assert_eq!(price(invalid, 2), None);
        }
        assert_eq!(price("3000.01", 0), None);
    }

    #[test]
    fn a_legacy_one_off_replaces_the_nearest_renewal_but_keeps_the_later_anchor() {
        let feb = date("2026-02-28").unwrap();
        let mut draft = Draft::new();
        draft.first_charge = "2025-01-31".to_owned();
        draft.custom_date = "2026-02-25".to_owned();
        draft.renewal_move = RenewalMove::OneOff;
        draft.account = "Personal".to_owned();
        draft.price = "20".to_owned();
        let plan = draft.plan(feb).unwrap();
        assert_eq!(
            plan.renewal(date("2026-02-24").unwrap()),
            date("2026-02-25")
        );
        assert_eq!(plan.renewal(feb), date("2026-03-31"));
        assert_eq!(
            plan.renewal(date("2026-03-01").unwrap()),
            date("2026-03-31")
        );
        draft.auto_renew = false;
        let stopped = draft.plan(feb).unwrap();
        assert_eq!(stopped.renewal(feb), None);
        assert!(!stopped.active(feb));
    }

    fn draft(account: &str, price: &str) -> Draft {
        Draft {
            account: account.into(),
            price: price.into(),
            first_charge: "2026-01-31".into(),
            ..Draft::new()
        }
    }

    fn accounts(plans: &Subscriptions) -> Vec<(&str, u64)> {
        plans
            .plans
            .iter()
            .map(|plan| (plan.account.as_str(), plan.hundredths))
            .collect()
    }

    #[test]
    fn settings_edit_one_plan_and_delete_on_the_second_click() {
        use super::super::collection_settings::tests::frame;

        let root = tempfile::tempdir().unwrap();
        let mut plans = Subscriptions::open(root.path());
        plans.save(None, &draft("Personal", "20")).unwrap();
        plans.save(None, &draft("Work", "100")).unwrap();
        plans.save(None, &draft("Old", "5")).unwrap();
        let click = |plans: &mut Subscriptions, name: &str| {
            frame(Some(name), |ui| {
                plans.settings_rows(ui);
                plans.settings_add(ui);
            });
        };

        click(&mut plans, "Edit");
        plans.editor.as_mut().unwrap().1.price = "0".into();
        click(&mut plans, "Update subscription");
        assert!(plans.editor.is_some() && plans.message.is_some());
        plans.editor.as_mut().unwrap().1.price = "25".into();
        click(&mut plans, "Update subscription");
        assert!(plans.editor.is_none() && plans.owner.is_none());
        let edited = [("Personal", 2500), ("Work", 10_000), ("Old", 500)];
        assert_eq!(accounts(&Subscriptions::open(root.path())), edited);

        let wait = |plans: &mut Subscriptions, time| {
            let (row, _) = plans.armed.unwrap();
            plans.armed = Some((row, Instant::now().checked_sub(time).unwrap()));
        };
        assert!(!plans.form_open(egui::ViewportId::ROOT));
        plans.edit(egui::ViewportId::ROOT, Some(1));
        assert!(plans.form_open(egui::ViewportId::ROOT));
        click(&mut plans, "Delete");
        // The second half of a double-click does not delete, however slowly this test draws.
        plans.armed = Some((0, Instant::now() + DOUBLE_CLICK));
        click(&mut plans, "Click again to delete");
        assert_eq!(accounts(&plans), edited);
        wait(&mut plans, DOUBLE_CLICK);
        click(&mut plans, "Click again to delete");
        assert_eq!(accounts(&Subscriptions::open(root.path())), edited[1..]);
        // The open editor follows its plan to the new position.
        assert!(matches!(plans.editor, Some((Some(0), _))));
        click(&mut plans, "Cancel");
        assert!(plans.editor.is_none() && plans.owner.is_none());

        click(&mut plans, "Delete");
        wait(&mut plans, DELETE_CONFIRMATION);
        click(&mut plans, "Delete");
        assert_eq!(accounts(&plans).len(), 2);

        // Removing a plan elsewhere moves the rows, so the button starts over.
        assert!(plans.armed.is_some());
        plans.delete(0).unwrap();
        assert!(plans.armed.is_none());
        click(&mut plans, "Delete");
        profile_json::write(&plans.path, &Vec::<Plan>::new()).unwrap();
        plans.reload_needed = true;
        click(&mut plans, "Reload saved subscriptions");
        assert!(plans.armed.is_none() && plans.plans.is_empty());
    }

    #[test]
    fn a_row_shows_the_plan_price_and_next_date() {
        let today = date("2026-02-10").unwrap();
        let mut draft = draft("Personal", "20");
        let ctx = egui::Context::default();
        let details = |draft: &Draft| {
            draft
                .plan(today)
                .unwrap()
                .details(&ctx, Language::English, today)
        };
        assert_eq!(details(&draft), "$20.00 USD / mo · renews 2026-02-28");
        draft.name = "Plus".into();
        draft.count = 3;
        draft.auto_renew = false;
        assert_eq!(
            details(&draft),
            "Plus · $20.00 USD / 3 mo · ends 2026-04-30"
        );
        limit_settings::tests::mask(&ctx);
        draft.name = "first.last@example.com".into();
        assert!(details(&draft).starts_with("f***t@example.com · $20.00"));
        let label = draft.plan(today).unwrap().label(&ctx);
        assert_eq!(label, "Codex · Personal · f***t@example.com");
        draft.first_charge = "2026-02-11".into();
        assert!(
            draft
                .plan(today)
                .is_err_and(|error| error.contains("future"))
        );
    }
}
