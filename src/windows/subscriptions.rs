//! Saved subscriptions and top-up ledgers, in the document Javis v0.109.0 shares through a Hub.

use super::billing_services::{self as services, CUSTOM};
use super::currency::BillingRates;
use super::top_ups::{Balance, TopUp};
use crate::hub::subscriptions::{MAX_AMOUNT, VERSION};
use crate::profile_json;
use crate::usage::Tool;
use chrono::{Datelike, Months, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

mod schedule;
pub(super) use schedule::RenewalMove;
use schedule::Schedule;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Interval {
    #[default]
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    #[default]
    Subscription,
    TopUp,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum BindingMode {
    None,
    Account,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Binding {
    pub profile_name: String,
    pub account_key: String,
    pub account_email: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Binding {
    pub(super) fn is_empty(&self) -> bool {
        [&self.profile_name, &self.account_key, &self.account_email]
            .into_iter()
            .all(String::is_empty)
    }
}

/// What one plan costs and when it renews. A record repeats the terms of its latest plan.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Terms {
    pub plan_name: String,
    pub amount_minor: u64,
    pub currency: String,
    pub interval: Interval,
    pub interval_count: u32,
    pub end_date: Option<NaiveDate>,
    pub auto_renew: bool,
    pub next_renewal_override: Option<NaiveDate>,
    /// Kept for moves saved before later renewals followed the moved date. Javis has no such field.
    #[serde(skip_serializing_if = "RenewalMove::is_default")]
    pub renewal_move: RenewalMove,
}

impl Default for Terms {
    fn default() -> Self {
        Self {
            plan_name: String::new(),
            amount_minor: 0,
            currency: "USD".into(),
            interval: Interval::Month,
            interval_count: 1,
            end_date: None,
            auto_renew: true,
            next_renewal_override: None,
            renewal_move: RenewalMove::default(),
        }
    }
}

/// Any currency can be kept. One without a rate here leaves its totals unavailable.
fn currency_code(code: &str) -> bool {
    code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_uppercase())
}

impl Terms {
    fn valid(&self) -> bool {
        self.amount_minor <= MAX_AMOUNT
            && currency_code(&self.currency)
            && (1..=24).contains(&self.interval_count)
    }

    pub(super) fn months(&self) -> u32 {
        match self.interval {
            Interval::Month => self.interval_count,
            Interval::Year => self.interval_count * 12,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Period {
    pub id: String,
    pub start_date: NaiveDate,
    #[serde(flatten)]
    pub terms: Terms,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Period {
    /// The day charges stop for good. The renewal that falls on it does not happen.
    pub(super) fn stop(&self) -> Option<NaiveDate> {
        self.terms.end_date.or_else(|| {
            (!self.terms.auto_renew).then(|| {
                self.start_date
                    .checked_add_months(Months::new(self.terms.months()))
                    .unwrap_or(NaiveDate::MAX)
            })
        })
    }

    /// A moved renewal. A stopping plan keeps one only before the end entered for it.
    pub(super) fn moved(&self) -> Option<NaiveDate> {
        let moved = self.terms.next_renewal_override?;
        let counts = match self.stop() {
            None => true,
            Some(stop) => self.terms.end_date.is_some() && moved < stop,
        };
        (counts && moved > self.start_date).then_some(moved)
    }

    fn schedule(&self, stop: Option<NaiveDate>) -> Schedule {
        Schedule::new(
            self.start_date,
            self.terms.months(),
            stop,
            self.moved(),
            self.terms.renewal_move,
        )
    }

    pub(super) fn charges(
        &self,
        from: NaiveDate,
        through: NaiveDate,
    ) -> impl Iterator<Item = NaiveDate> + use<> {
        self.schedule(self.stop()).between(from, through)
    }

    /// The next date on the schedule, even if the plan stops before it.
    pub(super) fn renewal(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.schedule(None).first_on_or_after(today)
    }
}

/// Where a record stands today, in the order a service lists its records.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Status {
    Active,
    TopUp,
    Cancelling,
    Scheduled,
    Ended,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Record {
    pub id: String,
    pub provider: String,
    pub custom_name: String,
    pub custom_color: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_account_name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_icon: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub custom_icon_monochrome: bool,
    pub kind: Kind,
    /// Records from before this field were always made for an account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding_mode: Option<BindingMode>,
    pub binding: Binding,
    pub periods: Vec<Period>,
    pub start_date: Option<NaiveDate>,
    #[serde(flatten)]
    pub terms: Terms,
    /// Newest first.
    pub top_ups: Vec<TopUp>,
    /// Balances written down by hand. Javis reads them from the account instead.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub balances: Vec<Balance>,
    pub note: String,
    pub updated_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Record {
    fn valid(&self) -> bool {
        let dated = |day: &NaiveDate| (1..=9999).contains(&day.year());
        !self.id.is_empty()
            && !self.provider.is_empty()
            && self.terms.valid()
            && (self.kind == Kind::TopUp || !self.periods.is_empty() || self.start_date.is_some())
            && self
                .periods
                .iter()
                .all(|period| !period.id.is_empty() && period.terms.valid())
            && self.top_ups.iter().all(|entry| {
                entry.amount_minor <= MAX_AMOUNT
                    && entry.credit_amount_minor.unwrap_or(0) <= MAX_AMOUNT
                    && (entry.credit_currency.is_empty() || currency_code(&entry.credit_currency))
            })
            && self
                .balances
                .iter()
                .all(|balance| balance.amount_minor <= MAX_AMOUNT)
            && self
                .periods
                .iter()
                .map(|period| &period.start_date)
                .chain(&self.start_date)
                .chain(self.top_ups.iter().map(|entry| &entry.date))
                .chain(self.balances.iter().map(|balance| &balance.date))
                .all(dated)
    }

    /// Orders plans and top-ups, ends each plan where the next one begins and repeats the latest
    /// plan's terms on the record. Expects a valid record.
    pub(super) fn settle(&mut self) {
        if self.kind == Kind::TopUp {
            self.top_ups.sort_by_key(|entry| Reverse(entry.date));
            return;
        }
        if self.periods.is_empty()
            && let Some(start_date) = self.start_date
        {
            self.periods.push(Period {
                id: "per_1".into(),
                start_date,
                terms: self.terms.clone(),
                extra: Map::new(),
            });
        }
        self.periods.sort_by_key(|period| period.start_date);
        for period in &mut self.periods {
            let start = period.start_date;
            period.terms.end_date = period.terms.end_date.filter(|end| *end > start);
        }
        for index in 1..self.periods.len() {
            let next = self.periods[index].start_date;
            let period = &mut self.periods[index - 1];
            if period.stop().is_none_or(|stop| stop > next) {
                let terms = &mut period.terms;
                terms.end_date = Some(next);
                terms.auto_renew = false;
                terms.next_renewal_override = terms.next_renewal_override.filter(|day| *day < next);
            }
        }
        if let Some(latest) = self.periods.last() {
            self.terms = latest.terms.clone();
            self.start_date = Some(latest.start_date);
        }
    }

    pub(super) fn is_custom(&self) -> bool {
        self.provider == CUSTOM
    }

    pub(super) fn bound(&self) -> bool {
        !self.is_custom() && self.binding_mode != Some(BindingMode::None)
    }

    /// Custom services group by name, so two of them never share a card.
    pub(super) fn service_key(&self) -> String {
        if self.is_custom() {
            format!("{CUSTOM}:{}", self.custom_name.trim().to_lowercase())
        } else {
            self.provider.clone()
        }
    }

    /// The plans of a subscription. A top-up record can still hold some from another app.
    pub(super) fn plans(&self) -> &[Period] {
        match self.kind {
            Kind::Subscription => &self.periods,
            Kind::TopUp => &[],
        }
    }

    /// The payments of a top-up record. A subscription can still hold some from another app.
    pub(super) fn payments(&self) -> &[TopUp] {
        match self.kind {
            Kind::Subscription => &[],
            Kind::TopUp => &self.top_ups,
        }
    }

    /// The plan running today.
    fn active(&self, today: NaiveDate) -> Option<usize> {
        self.plans().iter().rposition(|period| {
            period.start_date <= today && period.stop().is_none_or(|stop| stop > today)
        })
    }

    /// The plan running today, or the next one to start, or the last one.
    pub(super) fn current(&self, today: NaiveDate) -> Option<&Period> {
        self.active(today)
            .or_else(|| self.plans().iter().position(|next| next.start_date > today))
            .map_or(self.plans().last(), |index| self.plans().get(index))
    }

    pub(super) fn scheduled_start(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.plans()
            .iter()
            .map(|period| period.start_date)
            .find(|start| *start > today)
    }

    /// Whether another plan starts the day this one stops, which is a switch and not an end.
    fn handed_over(&self, period: &Period) -> Option<NaiveDate> {
        let stop = period.stop()?;
        self.plans()
            .iter()
            .any(|next| !std::ptr::eq(next, period) && next.start_date == stop)
            .then_some(stop)
    }

    pub(super) fn status(&self, today: NaiveDate) -> Status {
        if self.kind == Kind::TopUp {
            return Status::TopUp;
        }
        match self.active(today).map(|index| &self.plans()[index]) {
            Some(plan) if plan.stop().is_none() || self.handed_over(plan).is_some() => {
                Status::Active
            }
            Some(_) => Status::Cancelling,
            None if self.scheduled_start(today).is_some() => Status::Scheduled,
            None => Status::Ended,
        }
    }

    /// The next charge of a plan that renews or hands over to another.
    pub(super) fn next_renewal(&self, today: NaiveDate) -> Option<NaiveDate> {
        let plan = self
            .active(today)
            .map_or(self.plans().last(), |index| self.plans().get(index))?;
        if let Some(next) = self.handed_over(plan) {
            return plan.renewal(today).filter(|day| *day < next).or(Some(next));
        }
        plan.renewal(today).filter(|_| plan.terms.auto_renew)
    }

    /// How long the current payment lasts.
    pub(super) fn covered_until(&self, today: NaiveDate) -> Option<NaiveDate> {
        let plan = self
            .active(today)
            .map_or(self.plans().last(), |index| self.plans().get(index))?;
        plan.stop()
            .filter(|_| self.handed_over(plan).is_none())
            .or_else(|| self.next_renewal(today))
    }

    /// The day the latest plan stops.
    pub(super) fn ends(&self) -> Option<NaiveDate> {
        self.plans().last()?.stop()
    }

    /// The whole months its plans ran for, and the days in all.
    pub(super) fn ran(&self, today: NaiveDate) -> (u32, i64) {
        let (mut months, mut rest, mut days) = (0, 0, 0);
        for plan in self.plans() {
            let end = plan.stop().map_or(today, |stop| stop.min(today));
            let after = |count| plan.start_date.checked_add_months(Months::new(count));
            let whole = (1..).take_while(|&count| after(count).is_some_and(|day| day <= end));
            let whole = whole.count() as u32;
            months += whole;
            rest += after(whole).map_or(0, |from| (end - from).num_days().max(0));
            days += (end - plan.start_date).num_days().max(0);
        }
        // The rest of one plan is no whole month. Those of several can add up to one.
        if self.plans().len() > 1 {
            months += (rest / 30) as u32;
        }
        (months, days)
    }

    /// Days since the last payment and days in the cycle it paid for.
    pub(super) fn cycle(&self, today: NaiveDate) -> Option<(i64, i64)> {
        let plan = &self.plans()[self.active(today)?];
        let start = plan.charges(plan.start_date, today).last()?;
        let from = if plan.renewal(today) == Some(today) {
            today.succ_opt()?
        } else {
            today
        };
        let end = plan.stop().into_iter().chain(plan.renewal(from)).min()?;
        let total = (end - start).num_days();
        (total > 0).then(|| ((today - start).num_days().clamp(0, total), total))
    }

    /// The next payment on the schedule. A free cycle is not one.
    pub(super) fn next_charge(&self, today: NaiveDate) -> Option<NaiveDate> {
        self.plans()
            .iter()
            .filter(|plan| plan.terms.amount_minor > 0)
            .filter_map(|plan| plan.charges(today, NaiveDate::MAX).next())
            .min()
    }

    /// The first day money went out.
    pub(super) fn first_paid(&self, today: NaiveDate) -> Option<NaiveDate> {
        let plans = self
            .plans()
            .iter()
            .filter(|plan| {
                plan.terms.amount_minor > 0 && plan.stop().is_none_or(|stop| stop > plan.start_date)
            })
            .map(|plan| plan.start_date);
        self.payments()
            .iter()
            .filter(|entry| entry.amount_minor > 0)
            .map(|entry| entry.date)
            .chain(plans)
            .filter(|day| *day <= today)
            .min()
    }

    /// What this record costs in the month of `today`: a plan's monthly share, or the top-ups made.
    pub(super) fn monthly_usd(&self, today: NaiveDate, rates: BillingRates) -> f64 {
        match self.status(today) {
            Status::TopUp => usd(rates, self.topped_up_in_month(today), &self.terms.currency),
            Status::Active | Status::Cancelling => {
                self.current(today).map_or(0.0, |plan| plan.monthly(rates))
            }
            Status::Scheduled | Status::Ended => 0.0,
        }
    }
}

impl Period {
    pub(super) fn monthly(&self, rates: BillingRates) -> f64 {
        usd(rates, self.terms.amount_minor, &self.terms.currency) / f64::from(self.terms.months())
    }
}

/// A recorded amount in USD. An amount without a rate makes every total it joins unavailable.
pub(super) fn usd(rates: BillingRates, minor: u64, code: &str) -> f64 {
    rates.recorded_usd(minor, code).unwrap_or(f64::NAN)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum EventKind {
    Charge,
    TopUp,
    Ends,
}

/// One dated payment, or the day a plan runs out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Event {
    pub day: NaiveDate,
    pub kind: EventKind,
    pub record: usize,
    /// The plan or top-up in the record.
    entry: usize,
    pub amount: u64,
    pub projected: bool,
}

impl Event {
    pub(super) fn currency<'a>(&self, records: &'a [Record]) -> &'a str {
        let record = &records[self.record];
        match self.kind {
            EventKind::TopUp => &record.terms.currency,
            _ => &record.periods[self.entry].terms.currency,
        }
    }

    pub(super) fn plan<'a>(&self, records: &'a [Record]) -> &'a str {
        let record = &records[self.record];
        match self.kind {
            EventKind::TopUp => &record.terms.plan_name,
            _ => &record.periods[self.entry].terms.plan_name,
        }
    }

    pub(super) fn usd(&self, records: &[Record], rates: BillingRates) -> f64 {
        usd(rates, self.amount, self.currency(records))
    }
}

/// Every payment and end between two days, in date order. Past plans list only what was charged.
pub(super) fn events(
    records: &[Record],
    from: NaiveDate,
    through: NaiveDate,
    today: NaiveDate,
) -> Vec<Event> {
    let mut events = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let event = |day, kind, entry, amount| Event {
            day,
            kind,
            record: index,
            entry,
            amount,
            projected: kind != EventKind::TopUp && day > today,
        };
        for (entry, top_up) in record.payments().iter().enumerate() {
            if (from..=through).contains(&top_up.date) {
                events.push(event(
                    top_up.date,
                    EventKind::TopUp,
                    entry,
                    top_up.amount_minor,
                ));
            }
        }
        let active = record.active(today);
        for (entry, plan) in record.plans().iter().enumerate() {
            let project = active == Some(entry) || plan.start_date > today;
            let last = if project { through } else { through.min(today) };
            events.extend(
                plan.charges(from, last)
                    .map(|day| event(day, EventKind::Charge, entry, plan.terms.amount_minor)),
            );
            if let Some(stop) = plan.stop().filter(|stop| {
                project
                    && *stop > today
                    && (from..=through).contains(stop)
                    && record.handed_over(plan).is_none()
            }) {
                events.push(event(stop, EventKind::Ends, entry, 0));
            }
        }
    }
    events.sort_by_cached_key(|event| (event.day, records[event.record].service_key()));
    events
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Document {
    version: u64,
    #[serde(default)]
    pub updated_at: String,
    pub subscriptions: Vec<Record>,
    /// The Hub that confirmed this list. Empty for a list that belongs to this computer alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hub: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<SetAside>,
    /// The Hubs this computer was asked about, and whether they may share the list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shares: BTreeMap<String, bool>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Records made here that a Hub's list doesn't have. They wait for a decision.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct SetAside {
    pub hub: String,
    pub records: Vec<Record>,
}

impl Default for Document {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Unreadable {
    Damaged,
    Newer,
}

impl Document {
    pub(super) fn new(subscriptions: Vec<Record>) -> Self {
        Self {
            version: VERSION,
            updated_at: String::new(),
            subscriptions,
            hub: String::new(),
            set_aside: Vec::new(),
            shares: BTreeMap::new(),
            extra: Map::new(),
        }
    }

    /// Reads a saved or shared document. Nothing is dropped: one bad record refuses the whole list,
    /// so that saving can't erase it.
    pub(super) fn parse(value: Value) -> Result<Self, Unreadable> {
        if value["version"]
            .as_u64()
            .is_some_and(|saved| saved > VERSION)
        {
            return Err(Unreadable::Newer);
        }
        let mut document: Self = serde_json::from_value(value).map_err(|_| Unreadable::Damaged)?;
        let mut ids = BTreeSet::new();
        for record in &mut document.subscriptions {
            if !record.valid() || !ids.insert(record.id.clone()) {
                return Err(Unreadable::Damaged);
            }
            record.settle();
        }
        let aside = document.set_aside.iter_mut();
        for record in aside.flat_map(|aside| &mut aside.records) {
            if !record.valid() {
                return Err(Unreadable::Damaged);
            }
            record.settle();
        }
        // A list that was shared before there was a question stays shared.
        let aside = document.set_aside.iter().map(|aside| &aside.hub);
        for hub in aside.chain([&document.hub]).filter(|hub| !hub.is_empty()) {
            document.shares.entry(hub.clone()).or_insert(true);
        }
        document.version = VERSION;
        Ok(document)
    }

    /// The list from before plans and top-ups shared one file, read without changing either.
    /// A file that can't be read leaves the other one listed. Also says whether both could be.
    pub(super) fn import(directory: &Path) -> (Self, bool) {
        let files = [
            import_plans(&directory.join("subscriptions.json")),
            super::top_ups::import(&directory.join("top-ups.json")),
        ];
        let mut complete = true;
        let mut ids = BTreeSet::new();
        let mut records = Vec::new();
        for file in files {
            let file = file.ok().filter(|file| file.iter().all(Record::valid));
            complete &= file.is_some();
            for mut record in file.unwrap_or_default() {
                record.settle();
                while !ids.insert(record.id.clone()) {
                    record.id.push('b');
                }
                records.push(record);
            }
        }
        (Self::new(records), complete)
    }
}

/// An unbound record for an account label from the older files. The same label gives the same id.
pub(super) fn imported(prefix: &str, tool: Tool, account: &str, currency: &str) -> Record {
    let mut hash = Sha256::new();
    for part in [tool.id(), &account.to_lowercase(), currency] {
        hash.update(part);
        hash.update([0]);
    }
    let mut record = Record {
        id: format!("{prefix}_{}", &format!("{:x}", hash.finalize())[..16]),
        provider: CUSTOM.into(),
        custom_account_name: account.to_owned(),
        binding_mode: Some(BindingMode::None),
        terms: Terms {
            currency: currency.to_owned(),
            ..Terms::default()
        },
        ..Record::default()
    };
    match services::for_tool(tool) {
        Some(index) => record.provider = services::SERVICES[index].0.into(),
        None => record.custom_name = tool.name().into(),
    }
    record
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedPlan {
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
    #[serde(default = "RenewalMove::one_off")]
    renewal_move: RenewalMove,
}

fn import_plans(path: &Path) -> io::Result<Vec<Record>> {
    let plans = profile_json::read::<Vec<SavedPlan>>(path)?;
    let records = plans.into_iter().map(|plan| {
        let moved = plan.custom_date.filter(|_| plan.auto_renew);
        Record {
            start_date: Some(plan.first_charge),
            terms: Terms {
                plan_name: plan.name,
                amount_minor: plan.hundredths,
                currency: plan.currency.clone(),
                interval: plan.interval,
                interval_count: plan.count,
                end_date: plan.custom_date.filter(|_| !plan.auto_renew),
                auto_renew: plan.auto_renew,
                next_renewal_override: moved,
                renewal_move: moved.map_or_else(RenewalMove::default, |_| plan.renewal_move),
            },
            ..imported("sub", plan.tool, &plan.account, &plan.currency)
        }
    });
    Ok(records.collect())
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
    let minor = format!("{fraction:0<2}").parse::<u64>().ok()?;
    let hundredths = whole.checked_mul(100)?.checked_add(minor)?;
    (hundredths <= MAX_AMOUNT).then_some(hundredths)
}

/// The amount as it is typed.
pub(super) fn amount_text(hundredths: u64) -> String {
    match hundredths % 100 {
        0 => (hundredths / 100).to_string(),
        fraction => format!("{}.{fraction:02}", hundredths / 100),
    }
}

pub(super) fn date(input: &str) -> Option<NaiveDate> {
    let input = input.trim();
    let date: NaiveDate = input.parse().ok()?;
    (input.len() == 10 && date.year() > 0 && date.to_string() == input).then_some(date)
}

#[cfg(test)]
#[path = "subscriptions/tests.rs"]
pub(super) mod tests;
