use super::{
    BenchmarkEvent, billing_calendar, currency, emit_benchmark, limit_settings::account_label,
    profile_json, subscriptions,
};
use crate::desktop_locale::{fill, phrase};
use crate::desktop_look::rows::{frame, note};
use crate::usage::Tool;
use chrono::{Datelike, Local, NaiveDate};
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::{Path, PathBuf};

const MAX_RECORDS: usize = 512;
const PROVIDERS: [Tool; 2] = [Tool::Codex, Tool::Claude];

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    TopUp,
    Balance,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::TopUp => "Top-up",
            Self::Balance => "Observed balance",
        }
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    tool: Tool,
    account: String,
    currency: String,
    day: NaiveDate,
    kind: Kind,
    hundredths: u64,
}

impl Record {
    fn valid(&self) -> bool {
        subscriptions::valid_label(&self.account, false)
            && self.day.year() > 0
            && self.hundredths <= subscriptions::MAX_PRICE
            && (self.kind == Kind::Balance || self.hundredths > 0)
            && currency::price_digits(&self.currency)
                .is_some_and(|digits| digits != 0 || self.hundredths.is_multiple_of(100))
    }

    fn label(&self, ctx: &egui::Context) -> String {
        format!(
            "{} · {} · {}",
            self.tool.name(),
            account_label(ctx, &self.account),
            self.kind.label()
        )
    }
}

#[derive(Deserialize)]
pub(super) struct Draft {
    tool: Tool,
    account: String,
    currency: String,
    day: String,
    kind: Kind,
    amount: String,
}

impl Draft {
    fn new(kind: Kind, today: NaiveDate) -> Self {
        Self {
            tool: Tool::Codex,
            account: String::new(),
            currency: "USD".into(),
            day: today.to_string(),
            kind,
            amount: String::new(),
        }
    }

    fn from_record(record: &Record) -> Self {
        let units = record.hundredths / 100;
        let amount = if currency::price_digits(&record.currency) == Some(0) {
            units.to_string()
        } else {
            format!("{units}.{:02}", record.hundredths % 100)
        };
        Self {
            tool: record.tool,
            account: record.account.clone(),
            currency: record.currency.clone(),
            day: record.day.to_string(),
            kind: record.kind,
            amount,
        }
    }

    fn record(&self, today: NaiveDate) -> Result<Record, &'static str> {
        let day = subscriptions::date(&self.day)
            .filter(|day| *day <= today)
            .ok_or("Enter a recorded date on or before today (YYYY-MM-DD).")?;
        let digits = currency::price_digits(&self.currency).ok_or("Choose a valid currency.")?;
        let hundredths = subscriptions::amount(&self.amount, digits)
            .ok_or("Enter an amount using the selected currency’s decimal places.")?;
        let record = Record {
            tool: self.tool,
            account: self.account.trim().into(),
            currency: self.currency.clone(),
            day,
            kind: self.kind,
            hundredths,
        };
        record
            .valid()
            .then_some(record)
            .ok_or("Enter an account label and a positive amount for a top-up.")
    }

    fn ui(&mut self, ui: &mut Ui) {
        egui::ComboBox::from_label(phrase(ui, "Provider"))
            .selected_text(self.tool.name())
            .show_ui(ui, |ui| {
                for tool in PROVIDERS {
                    ui.selectable_value(&mut self.tool, tool, tool.name());
                }
            });
        subscriptions::text(ui, "Account label", &mut self.account, 64);
        subscriptions::text(ui, "Amount", &mut self.amount, 32);
        egui::ComboBox::from_label(phrase(ui, "Currency"))
            .selected_text(self.currency.as_str())
            .show_ui(ui, |ui| {
                for code in currency::codes() {
                    ui.selectable_value(&mut self.currency, code.into(), code);
                }
            });
        subscriptions::text(ui, "Recorded date (YYYY-MM-DD)", &mut self.day, 10);
    }
}

#[derive(Default, Serialize)]
pub(super) struct Summary {
    total: u64,
    month: u64,
    balance: Option<(NaiveDate, u64)>,
    #[serde(skip)]
    last: Option<NaiveDate>,
}

#[derive(Serialize)]
pub(super) struct Expense {
    pub tool: Tool,
    pub monthly_plans_usd: Option<f64>,
    pub month_topups_usd: Option<f64>,
    pub api_cost_usd: Option<f64>,
    pub multiple: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct LedgerRow {
    tool: Tool,
    account: String,
    currency: String,
    summary: Summary,
}

impl LedgerRow {
    fn title(&self, ctx: &egui::Context) -> String {
        let account = account_label(ctx, &self.account);
        format!("{} · {account}", self.tool.name())
    }
}

pub(super) struct Ledger {
    path: PathBuf,
    records: Vec<Record>,
    readable: bool,
    editor: Option<(Option<usize>, Draft)>,
    remove: Option<usize>,
    owner: Option<egui::ViewportId>,
    message: Option<&'static str>,
    reload_needed: bool,
    fixture_day: Option<NaiveDate>,
    benchmark_pending: bool,
}

impl Ledger {
    pub fn open(directory: &Path) -> Self {
        let path = directory.join("top-ups.json");
        let saved = Self::read(&path);
        let readable = saved.is_ok();
        Self {
            path,
            records: saved.unwrap_or_default(),
            readable,
            editor: None,
            remove: None,
            owner: None,
            message: (!readable).then_some("Could not read the saved top-ups and balances."),
            reload_needed: !readable,
            fixture_day: None,
            benchmark_pending: false,
        }
    }

    fn read(path: &Path) -> std::io::Result<Vec<Record>> {
        let records = profile_json::read::<Vec<Record>>(path)?;
        if records.len() > MAX_RECORDS || records.iter().any(|record| !record.valid()) {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        Ok(records)
    }

    pub fn today(&self) -> NaiveDate {
        self.fixture_day
            .unwrap_or_else(|| Local::now().date_naive())
    }

    fn persist(&mut self, records: Vec<Record>) -> Result<(), &'static str> {
        if !self.readable {
            return Err("Reload the saved ledger before making changes.");
        }
        let saved = Self::read(&self.path).map_err(|_| {
            self.reload_needed = true;
            "Could not read the saved ledger. Reload before trying again."
        })?;
        if self.records != saved {
            self.reload_needed = true;
            return Err("The ledger changed on disk. Reload saved records before trying again.");
        }
        profile_json::write(&self.path, &records).map_err(|_| "Could not save the ledger.")?;
        self.records = records;
        Ok(())
    }

    fn save(&mut self, index: Option<usize>, draft: &Draft) -> Result<(), &'static str> {
        let record = draft.record(self.today())?;
        let mut records = self.records.clone();
        if let Some(index) = index {
            *records.get_mut(index).ok_or("Could not find the record.")? = record;
        } else {
            if records.len() >= MAX_RECORDS {
                return Err("The ledger is full.");
            }
            records.push(record);
        }
        self.persist(records)
    }

    fn delete(&mut self, index: usize) -> Result<(), &'static str> {
        let mut records = self.records.clone();
        if index >= records.len() {
            return Err("Could not find the record.");
        }
        records.remove(index);
        self.persist(records)
    }

    fn summaries(&self, today: NaiveDate) -> Vec<LedgerRow> {
        let mut groups = BTreeMap::new();
        for record in self.records.iter().filter(|record| record.day <= today) {
            let key = (
                record.tool,
                record.account.to_ascii_lowercase(),
                &record.currency,
            );
            let entry = groups
                .entry(key)
                .or_insert((&record.account, Summary::default()));
            let summary = &mut entry.1;
            match record.kind {
                Kind::TopUp => {
                    summary.total += record.hundredths;
                    summary.last = summary.last.max(Some(record.day));
                    if in_month(record.day, today) {
                        summary.month += record.hundredths;
                    }
                }
                Kind::Balance if summary.balance.is_none_or(|(day, _)| day <= record.day) => {
                    summary.balance = Some((record.day, record.hundredths));
                }
                Kind::Balance => {}
            }
        }
        groups
            .into_iter()
            .map(|((tool, _, currency), (account, summary))| LedgerRow {
                tool,
                account: account.clone(),
                currency: currency.clone(),
                summary,
            })
            .collect()
    }

    /// Accounts with top-ups up to today.
    pub(super) fn top_up_accounts(&self) -> Vec<LedgerRow> {
        let mut rows = self.summaries(self.today());
        rows.retain(|row| row.summary.last.is_some());
        rows
    }

    /// One row per account in Settings. Returns true when its records should open.
    pub(super) fn settings_rows(&self, ui: &mut Ui, rows: &[LedgerRow]) -> bool {
        if !self.readable {
            note(ui, "Could not read the saved top-ups and balances.");
        }
        let mut open = false;
        for (index, row) in rows.iter().enumerate() {
            ui.push_id(("top-up", index), |ui| {
                frame(ui, |ui| {
                    ui.label(row.title(ui.ctx()));
                    let month = currency::recorded_price(&row.currency, row.summary.month);
                    let mut text = fill(ui, "{total} this month", &[("total", &month)]);
                    if let Some(day) = row.summary.last {
                        text = format!("{text} · {}", fill(ui, "last {date}", &[("date", &day)]));
                    }
                    note(ui, text);
                    open |= ui.button(phrase(ui, "Edit top-ups")).clicked();
                })
            });
        }
        open
    }

    pub(super) fn monthly_expenses(
        &self,
        today: NaiveDate,
        plans: &subscriptions::Subscriptions,
        settings: currency::BillingRates,
        costs: [Option<f64>; 2],
    ) -> [Expense; 2] {
        self.expenses(today, plans, settings, costs, &self.summaries(today))
    }

    pub(super) fn calendar_entries(
        &self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Option<impl Iterator<Item = billing_calendar::Entry<'_>>> {
        (self.readable && !self.reload_needed).then(|| {
            self.records
                .iter()
                .enumerate()
                .filter_map(move |(index, record)| {
                    (record.kind == Kind::TopUp && (start..=end).contains(&record.day)).then_some(
                        billing_calendar::Entry {
                            day: record.day,
                            kind: billing_calendar::Kind::TopUp,
                            origin: billing_calendar::Origin::Record(index),
                            tool: record.tool,
                            label: &record.account,
                            currency: &record.currency,
                            amount: record.hundredths,
                            projected: false,
                        },
                    )
                })
        })
    }

    pub(super) fn first_payment(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.records
            .iter()
            .filter(|record| record.kind == Kind::TopUp && record.day <= today)
            .map(|record| record.day)
            .min()
    }

    pub(super) fn edit_calendar_entry(&mut self, index: usize, ctx: &egui::Context) -> bool {
        let viewport = ctx.viewport_id();
        let Some(record) = self
            .records
            .get(index)
            .filter(|_| self.owner.is_none_or(|owner| owner == viewport))
        else {
            return false;
        };
        self.owner = Some(viewport);
        self.editor = Some((Some(index), Draft::from_record(record)));
        self.remove = None;
        self.message = None;
        super::billing::repaint(ctx);
        true
    }

    fn expenses(
        &self,
        today: NaiveDate,
        plans: &subscriptions::Subscriptions,
        settings: currency::BillingRates,
        costs: [Option<f64>; 2],
        summary: &[LedgerRow],
    ) -> [Expense; 2] {
        std::array::from_fn(|index| {
            let tool = PROVIDERS[index];
            let monthly_plans_usd = plans.monthly_usd(today, settings, Some(tool));
            let month_topups_usd = (self.readable && !self.reload_needed)
                .then(|| {
                    summary
                        .iter()
                        .filter(|row| row.tool == tool)
                        .try_fold(0.0, |total, row| {
                            let amount =
                                total + settings.recorded_usd(row.summary.month, &row.currency)?;
                            amount.is_finite().then_some(amount)
                        })
                })
                .flatten();
            let multiple = value(monthly_plans_usd, month_topups_usd, costs[index]);
            Expense {
                tool,
                monthly_plans_usd,
                month_topups_usd,
                api_cost_usd: costs[index],
                multiple,
            }
        })
    }

    pub fn benchmark(&mut self, day: Option<NaiveDate>, record: Option<(Option<usize>, Draft)>) {
        if let Some(day) = day {
            self.fixture_day = Some(day);
        }
        if let Some((index, record)) = record {
            self.message = self.save(index, &record).err();
        }
        self.benchmark_pending = true;
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        plans: &subscriptions::Subscriptions,
        settings: currency::BillingRates,
        costs: [Option<f64>; 2],
    ) {
        let viewport = ui.ctx().viewport_id();
        let owner = self.owner;
        let can_edit = self.owner.is_none_or(|owner| owner == viewport);
        if !can_edit {
            ui.small(phrase(ui, "An edit is open in the other window."));
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(60));
        ui.heading(phrase(ui, "Top-ups and balances"));
        if let Some(message) = self.message {
            ui.label(phrase(ui, message));
        }
        if self.reload_needed
            && self.owner.is_none()
            && ui.button(phrase(ui, "Reload saved ledger")).clicked()
        {
            match Self::read(&self.path) {
                Ok(records) => {
                    self.records = records;
                    self.readable = true;
                    self.reload_needed = false;
                    self.message = None;
                    super::billing::repaint(ui.ctx());
                }
                Err(_) => self.message = Some("Could not read the saved ledger."),
            }
        }
        ui.add_enabled_ui(can_edit && self.readable, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (kind, label) in [
                    (Kind::TopUp, "Add top-up"),
                    (Kind::Balance, "Record balance"),
                ] {
                    if ui.button(label).clicked() {
                        self.owner = Some(viewport);
                        self.remove = None;
                        self.editor = Some((None, Draft::new(kind, today)));
                        self.message = None;
                    }
                }
            });
        });
        let summary = self.summaries(today);
        let expenses = self.expenses(today, plans, settings, costs, &summary);
        egui::ScrollArea::vertical()
            .id_salt("top-ups")
            .show(ui, |ui| {
                ui.separator();
                ui.heading(phrase(ui, "This month’s usage value"));
                let display = settings.display();
                for expense in &expenses {
                    let title = expense.tool.name();
                    if let Some(multiple) = expense.multiple {
                        let display = if multiple < 0.01 {
                            "<0.01×".to_owned()
                        } else {
                            format!("{multiple:.2}×")
                        };
                        ui.label(format!("{title} · {display}"));
                    } else {
                        let missing = phrase(ui, "Usage value unavailable");
                        ui.label(format!("{title} · {missing}"));
                    }
                    if let Some(usage) = expense.api_cost_usd {
                        let cost = display.cost(usage, 0, 0);
                        ui.small(fill(ui, "Estimated API cost {cost}", &[("cost", &cost)]));
                    }
                    if let (Some(plans), Some(topups)) =
                        (expense.monthly_plans_usd, expense.month_topups_usd)
                    {
                        let [plans, topups] = [plans, topups].map(|usd| display.cost(usd, 0, 0));
                        let gaps: [(&str, &dyn Display); 2] =
                            [("plans", &plans), ("topups", &topups)];
                        let text = "Monthly plans {plans} · Recorded top-ups {topups}";
                        ui.small(fill(ui, text, &gaps));
                    }
                }
                if !summary.is_empty() {
                    ui.separator();
                    ui.heading(phrase(ui, "Recorded amounts by account"));
                    for row in &summary {
                        ui.label(row.title(ui.ctx()));
                        let [total, month] = [row.summary.total, row.summary.month]
                            .map(|amount| currency::recorded_price(&row.currency, amount));
                        let gaps: [(&str, &dyn Display); 2] =
                            [("total", &total), ("month", &month)];
                        let text = "All top-ups {total} · This month {month}";
                        ui.small(fill(ui, text, &gaps));
                        if let Some((day, balance)) = row.summary.balance {
                            let balance = currency::recorded_price(&row.currency, balance);
                            let gaps: [(&str, &dyn Display); 2] =
                                [("balance", &balance), ("day", &day)];
                            ui.small(fill(ui, "Observed balance {balance} on {day}", &gaps));
                        }
                    }
                }
                if !self.records.is_empty() {
                    ui.collapsing(phrase(ui, "Ledger entries"), |ui| {
                        for (index, record) in self.records.iter().enumerate().rev() {
                            ui.separator();
                            ui.label(format!(
                                "{} · {}",
                                record.label(ui.ctx()),
                                currency::recorded_price(&record.currency, record.hundredths)
                            ));
                            ui.small(record.day.to_string());
                            ui.push_id(index, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            can_edit,
                                            egui::Button::new(phrase(ui, "Edit")),
                                        )
                                        .clicked()
                                    {
                                        self.owner = Some(viewport);
                                        self.remove = None;
                                        self.editor =
                                            Some((Some(index), Draft::from_record(record)));
                                        self.message = None;
                                    }
                                    if ui
                                        .add_enabled(
                                            can_edit,
                                            egui::Button::new(phrase(ui, "Remove")),
                                        )
                                        .clicked()
                                    {
                                        self.owner = Some(viewport);
                                        self.editor = None;
                                        self.remove = Some(index);
                                    }
                                })
                            });
                        }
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
            emit_benchmark(BenchmarkEvent::TopUps {
                accounts: summary,
                expenses,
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
            let modal = egui::Modal::new(egui::Id::unique("top-up-edit")).show(ui.ctx(), |ui| {
                ui.heading(phrase(ui, draft.kind.label()));
                draft.ui(ui);
                if let Some(message) = self.message {
                    ui.label(phrase(ui, message));
                }
                ui.horizontal(|ui| {
                    (
                        ui.button(phrase(ui, "Save record")).clicked(),
                        ui.button(phrase(ui, "Cancel")).clicked(),
                    )
                })
                .inner
            });
            let (save, cancel) = modal.inner;
            if save {
                self.message = self.save(index, &draft).err();
                super::billing::repaint(ui.ctx());
            }
            if !cancel && (!save || self.message.is_some()) {
                self.editor = Some((index, draft));
            }
        } else if let Some(index) = self.remove {
            let modal = egui::Modal::new(egui::Id::unique("top-up-remove")).show(ui.ctx(), |ui| {
                let entry = &self.records[index];
                let gaps: [(&str, &dyn Display); 2] =
                    [("record", &entry.label(ui.ctx())), ("date", &entry.day)];
                ui.label(fill(ui, "Remove {record} dated {date}?", &gaps));
                ui.horizontal(|ui| {
                    (
                        ui.button(phrase(ui, "Remove entry")).clicked(),
                        ui.button(phrase(ui, "Cancel")).clicked(),
                    )
                })
                .inner
            });
            let (remove, cancel) = modal.inner;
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

fn in_month(day: NaiveDate, today: NaiveDate) -> bool {
    day <= today && day.year() == today.year() && day.month() == today.month()
}

fn value(plans: Option<f64>, topups: Option<f64>, estimated_usage: Option<f64>) -> Option<f64> {
    let paid = plans? + topups?;
    let usage = estimated_usage?;
    if !paid.is_finite() || paid <= 0.0 || !usage.is_finite() || usage <= 0.0 {
        return None;
    }
    let multiple = usage / paid;
    multiple.is_finite().then_some(multiple)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_value_requires_matched_positive_costs() {
        assert_eq!(value(Some(40.0), Some(20.0), Some(150.0)), Some(2.5));
        assert_eq!(value(Some(40.0), None, Some(150.0)), None);
        assert_eq!(value(Some(40.0), Some(20.0), None), None);
        assert_eq!(value(Some(0.0), Some(0.0), Some(150.0)), None);
        assert_eq!(value(Some(f64::INFINITY), Some(20.0), Some(150.0)), None);
        assert_eq!(value(Some(40.0), Some(20.0), Some(0.0)), None);
    }
}
