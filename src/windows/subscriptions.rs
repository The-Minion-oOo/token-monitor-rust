use super::{
    BenchmarkEvent,
    billing_calendar::{Entry, Kind, Origin},
    currency, emit_benchmark, profile_json,
};
use crate::usage::Tool;
use chrono::{Datelike, Local, Months, NaiveDate};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod schedule;
use schedule::{RenewalMove, Schedule};

const MAX_PLANS: usize = 64;
pub(super) const MAX_PRICE: u64 = 999_999_999;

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

    fn label(&self) -> String {
        if self.name.is_empty() {
            format!("{} · {}", self.tool.name(), self.account)
        } else {
            format!("{} · {} · {}", self.tool.name(), self.account, self.name)
        }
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
    fn new(today: NaiveDate) -> Self {
        Self {
            tool: Tool::Codex,
            account: String::new(),
            name: String::new(),
            currency: "USD".into(),
            price: String::new(),
            interval: Interval::Month,
            count: 1,
            first_charge: today.to_string(),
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
            "Enter a positive whole-unit price."
        } else {
            "Enter a positive price with up to two decimal places."
        })?;
        let first_charge = date(&self.first_charge)
            .filter(|date| *date <= today)
            .ok_or("Enter a first charge date on or before today (YYYY-MM-DD).")?;
        let custom_date = if self.custom_date.trim().is_empty() {
            None
        } else {
            Some(
                date(&self.custom_date)
                    .filter(|&date| date > first_charge)
                    .ok_or("Enter a date after the first charge (YYYY-MM-DD).")?,
            )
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
            return Err("Enter an account label and a billing interval from 1 to 24.");
        }
        Ok(plan)
    }

    fn ui(&mut self, ui: &mut Ui) {
        egui::ComboBox::from_label("Provider")
            .selected_text(self.tool.name())
            .show_ui(ui, |ui| {
                for tool in [Tool::Codex, Tool::Claude] {
                    ui.selectable_value(&mut self.tool, tool, tool.name());
                }
            });
        text(ui, "Account label", &mut self.account, 64);
        text(ui, "Plan name (optional)", &mut self.name, 64);
        text(ui, "Charge per billing period", &mut self.price, 32);
        egui::ComboBox::from_label("Billing currency")
            .selected_text(self.currency.as_str())
            .show_ui(ui, |ui| {
                for code in currency::codes() {
                    ui.selectable_value(&mut self.currency, code.into(), code);
                }
            });
        ui.horizontal_wrapped(|ui| {
            ui.label("Bill every");
            ui.add(egui::DragValue::new(&mut self.count).range(1..=24));
            ui.selectable_value(&mut self.interval, Interval::Month, "Months");
            ui.selectable_value(&mut self.interval, Interval::Year, "Years");
        });
        text(ui, "First charge (YYYY-MM-DD)", &mut self.first_charge, 10);
        if ui
            .checkbox(&mut self.auto_renew, "Automatically renews")
            .changed()
        {
            self.custom_date.clear();
        }
        let label = if self.auto_renew {
            "Moved renewal date (optional)"
        } else {
            "End date (optional)"
        };
        text(ui, label, &mut self.custom_date, 10);
        if self.auto_renew && !self.custom_date.trim().is_empty() {
            let mut reanchor = self.renewal_move == RenewalMove::Reanchor;
            if ui
                .checkbox(&mut reanchor, "Use this date for later renewals")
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
    let label = ui.label(name);
    ui.add(egui::TextEdit::singleline(value).char_limit(length))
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
        Ok(())
    }

    pub fn save(&mut self, index: Option<usize>, draft: &Draft) -> Result<(), &'static str> {
        let plan = draft.plan(self.today())?;
        if self.plans.iter().enumerate().any(|(i, existing)| {
            Some(i) != index
                && existing.tool == plan.tool
                && existing.account.eq_ignore_ascii_case(&plan.account)
        }) {
            return Err("That provider and account already have a saved plan.");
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
            ui.small("An edit is open in the other window.");
        }
        let today = self.today();
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(60));
        ui.heading("Subscriptions");
        let monthly = self.monthly_usd(today, settings, None);
        if self.readable {
            let amount = monthly.map(|usd| settings.display().cost(usd, 0, 0));
            ui.label(amount.map_or_else(
                || "Monthly equivalent unavailable".into(),
                |amount| format!("Monthly equivalent  {amount}"),
            ));
        }
        if let Some(message) = self.message {
            ui.label(message);
        }
        if self.reload_needed
            && can_edit
            && self.editor.is_none()
            && self.remove.is_none()
            && ui.button("Reload saved subscriptions").clicked()
        {
            match Self::read(&self.path) {
                Ok(plans) => {
                    self.plans = plans;
                    self.readable = true;
                    self.reload_needed = false;
                    self.message = None;
                    super::billing::repaint(ui.ctx());
                }
                Err(_) => self.message = Some("Could not read the saved subscriptions."),
            }
        }
        if self.editor.is_none()
            && ui
                .add_enabled(
                    can_edit && self.readable,
                    egui::Button::new("Add subscription"),
                )
                .clicked()
        {
            self.owner = Some(viewport);
            self.editor = Some((None, Draft::new(today)));
            self.remove = None;
            self.message = None;
        }
        egui::ScrollArea::vertical()
            .id_salt("subscriptions")
            .show(ui, |ui| {
                if self.plans.is_empty() && self.editor.is_none() && self.readable {
                    ui.label("No subscriptions saved.");
                }
                for (index, plan) in self.plans.iter().enumerate() {
                    ui.separator();
                    ui.label(plan.label());
                    let value = currency::recorded_price(&plan.currency, plan.hundredths);
                    ui.label(format!(
                        "{value} every {} {}",
                        plan.count,
                        plan.interval.name(plan.count)
                    ));
                    if let Some(renewal) = plan.renewal(today) {
                        ui.label(format!("Next renewal {renewal}"));
                    } else if let Some(end) = plan.coverage_end() {
                        let status = if plan.active(today) {
                            "Coverage ends"
                        } else {
                            "Ended"
                        };
                        ui.label(format!("{status} {end}"));
                    }
                    ui.push_id(index, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(can_edit, egui::Button::new("Edit"))
                                .clicked()
                            {
                                self.owner = Some(viewport);
                                self.editor = Some((Some(index), Draft::from_plan(plan)));
                                self.remove = None;
                                self.message = None;
                            }
                            if ui
                                .add_enabled(can_edit, egui::Button::new("Remove"))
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
        if self.owner == Some(viewport) {
            self.dialogs(ui);
            if self.editor.is_none() && self.remove.is_none() {
                self.owner = None;
            }
        }
        if self.owner != owner {
            super::billing::repaint(ui.ctx());
        }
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

    pub(super) fn close_dialogs(&mut self, viewport: egui::ViewportId) -> bool {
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
                    ui.heading(if index.is_some() {
                        "Edit subscription"
                    } else {
                        "Add subscription"
                    });
                    egui::ScrollArea::vertical()
                        .max_height((ui.ctx().viewport_rect().height() - 130.0).max(80.0))
                        .show(ui, |ui| draft.ui(ui));
                    if let Some(message) = self.message {
                        ui.label(message);
                    }
                    ui.horizontal(|ui| {
                        (
                            ui.button("Save subscription").clicked(),
                            ui.button("Cancel").clicked(),
                        )
                    })
                    .inner
                });
            let (save, cancel) = response.inner;
            if save {
                self.message = self.save(index, &draft).err();
                super::billing::repaint(ui.ctx());
            }
            if !cancel && (!save || self.message.is_some()) {
                self.editor = Some((index, draft));
            }
        } else if let Some(index) = self.remove {
            let response =
                egui::Modal::new(egui::Id::unique("subscription-remove")).show(ui.ctx(), |ui| {
                    ui.label(format!(
                        "Remove the saved plan for {}?",
                        self.plans[index].label()
                    ));
                    ui.horizontal(|ui| {
                        (
                            ui.button("Remove subscription").clicked(),
                            ui.button("Cancel").clicked(),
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
        let mut draft = Draft::new(feb);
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
}
