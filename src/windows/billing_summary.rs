//! What the saved records add up to: what each service costs, what was paid and what the usage was
//! worth. The Dashboard keeps one result until the records, the day, the rates or the usage change.

use super::billing_services::{self as services, Account, SERVICES};
use super::currency::BillingRates;
use super::subscriptions::{Event, EventKind, Kind, Record, Status, events};
use super::top_ups::Reading;
use crate::recap;
use crate::usage::{ModelReport, ModelUsage, Tool, YearUsage, empty_tool_counts};
use chrono::{Datelike, Days, NaiveDate};
use serde::Serialize;
use std::collections::BTreeMap;

/// How far ahead renewals are listed.
pub(super) const HORIZON: u64 = 30;

/// Usage at API prices, and whether some of it has no price and is missing from the amount.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(super) struct Cost {
    pub usd: f64,
    pub partial: bool,
}

impl Cost {
    fn add(&mut self, other: Self) {
        self.usd += other.usd;
        self.partial |= other.partial;
    }
}

impl From<&ModelUsage> for Cost {
    fn from(usage: &ModelUsage) -> Self {
        let known = usage.cost_usd.is_finite() && usage.cost_usd >= 0.0;
        Self {
            usd: if known { usage.cost_usd } else { 0.0 },
            partial: !known || usage.unpriced_tokens > 0,
        }
    }
}

pub(super) type ServiceCosts = [Cost; SERVICES.len()];

/// The current month's cost by service, from the report the Dashboard's Overview prices.
pub(super) fn month_costs(report: &ModelReport) -> ServiceCosts {
    let mut costs = empty_tool_counts::<u64>().map(|_| Cost::default());
    for (tool, usage) in &report.tools {
        costs[tool.index()] = usage.into();
    }
    services::by_service(costs, Cost::add)
}

/// This year's cost by service, from each service's first payment on.
pub(super) fn year_costs(records: &[Record], today: NaiveDate, usage: &YearUsage) -> ServiceCosts {
    let days = usage.days.iter().flat_map(|(day, tools)| {
        let costs = tools.iter().map(|(tool, usage)| (*tool, usage.into()));
        costs.map(|(tool, cost)| (*day, tool, cost))
    });
    costs_until(records, today, days)
}

fn costs_until(
    records: &[Record],
    today: NaiveDate,
    days: impl Iterator<Item = (NaiveDate, Tool, Cost)>,
) -> ServiceCosts {
    let from = SERVICES.map(|(id, _)| year_start(records, id, today));
    let mut costs = [Cost::default(); SERVICES.len()];
    for (day, tool, cost) in days.filter(|(day, ..)| *day <= today) {
        if let Some(index) = services::for_tool(tool)
            && from[index].is_some_and(|from| day >= from)
        {
            costs[index].add(cost);
        }
    }
    costs
}

/// What the subscriptions returned in the year that ends or stands at `today`.
pub(super) fn year_value(
    records: &[Record],
    rates: BillingRates,
    today: NaiveDate,
    days: &[recap::Day],
) -> Option<recap::YearValue> {
    let days = days.iter().flat_map(|day| {
        day.tool_costs.iter().filter_map(|(id, &usd)| {
            let tool = Tool::ALL.into_iter().find(|tool| tool.id() == id)?;
            let cost = Cost {
                usd,
                partial: false,
            };
            Some((day.date, tool, cost))
        })
    });
    let frame = Frame {
        day: today,
        rates,
        month: None,
        year: Some(costs_until(records, today, days)),
    };
    let key = Key {
        revision: 0,
        today,
        frame,
    };
    let worth = Overview::new(records, &key).year_worth?;
    Some(recap::YearValue {
        multiple: worth.multiple(),
        paid: worth.paid,
        usage: worth.usage.usd,
    })
}

/// January 1, or the service's first payment when that came later.
fn year_start(records: &[Record], service: &str, today: NaiveDate) -> Option<NaiveDate> {
    records
        .iter()
        .filter(|record| record.provider == service)
        .filter_map(|record| record.first_paid(today))
        .min()
        .map(|first| first.max(new_year(today)))
}

fn new_year(today: NaiveDate) -> NaiveDate {
    NaiveDate::from_ymd_opt(today.year(), 1, 1).expect("a first of January")
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Frame {
    pub day: NaiveDate,
    pub rates: BillingRates,
    /// `None` until this month's usage is current.
    pub month: Option<ServiceCosts>,
    /// `None` until All Time is current.
    pub year: Option<ServiceCosts>,
}

/// Everything an overview depends on. The revision changes with the records.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Key {
    pub revision: u64,
    pub today: NaiveDate,
    pub frame: Frame,
}

/// The records and what was worked out from them, as every part of the page reads them.
#[derive(Clone, Copy)]
pub(super) struct Data<'a> {
    pub records: &'a [Record],
    pub accounts: &'a [Account],
    pub overview: &'a Overview,
    pub key: &'a Key,
}

impl Data<'_> {
    /// What is left of a ledger. An account that reports it knows better than the last entry.
    pub(super) fn balance(self, record: &Record) -> Option<Reading> {
        let account = services::matched(record, self.accounts);
        let live = account.and_then(|account| account.balance.as_ref());
        record.balance(self.key.today, self.key.frame.rates, live)
    }
}

/// What was paid against what the usage would have cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub(super) struct Worth {
    pub paid: f64,
    pub usage: Cost,
}

impl Worth {
    fn new(paid: f64, usage: Cost) -> Option<Self> {
        (paid > 0.0 && usage.usd > 0.0).then_some(Self { paid, usage })
    }

    pub(super) fn multiple(self) -> f64 {
        self.usage.usd / self.paid
    }

    /// Usage without a price can only raise the multiple.
    pub(super) fn multiple_text(self) -> String {
        let at_least = if self.usage.partial { "≥" } else { "" };
        match self.multiple() {
            low if low < 0.05 => "<0.1×".into(),
            multiple => format!("{at_least}{multiple:.1}×"),
        }
    }

    fn total(pairs: impl Iterator<Item = Self>) -> Option<Self> {
        let mut total = Self::default();
        for pair in pairs {
            total.paid += pair.paid;
            total.usage.add(pair.usage);
        }
        Self::new(total.paid, total.usage)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Member {
    pub record: usize,
    pub status: Status,
    monthly: f64,
}

/// One service's records.
pub(super) struct Group {
    pub key: String,
    pub name: String,
    /// The record that gives a custom service its colour.
    pub lead: usize,
    pub records: Vec<Member>,
    pub monthly: f64,
    /// Every charge and top-up so far.
    pub paid: f64,
    pub paid_this_year: f64,
    /// `None` when this month's usage isn't current or the service has none.
    pub usage: Option<Cost>,
    pub accounts: usize,
    pub ended: bool,
    next: Option<NaiveDate>,
}

impl Group {
    fn count(&self, matches: impl Fn(Status) -> bool) -> usize {
        self.records
            .iter()
            .filter(|member| matches(member.status))
            .count()
    }

    pub(super) fn worth(&self) -> Option<Worth> {
        Worth::new(self.monthly, self.usage?).filter(|_| !self.ended)
    }
}

pub(super) struct Overview {
    pub groups: Vec<Group>,
    /// The group of each record.
    pub group_of: Vec<usize>,
    pub monthly: f64,
    pub paid_this_year: f64,
    pub paid: f64,
    /// How many payments these two totals hold.
    pub payments_this_year: usize,
    pub payments: usize,
    pub since: Option<NaiveDate>,
    pub month_worth: Option<Worth>,
    pub year_worth: Option<Worth>,
    /// The next payment of each plan, or the day it ends.
    pub upcoming: Vec<Event>,
    /// Every charge in that time. A plan that bills twice counts twice.
    pub upcoming_usd: f64,
    /// Some amounts are converted at a rate that comes with the app.
    pub estimated: bool,
}

pub(super) const ESTIMATED: &str = "estimated exchange rates";

/// Whether adding these records up takes a rate that comes with the app.
pub(super) fn estimated(records: &[Record], rates: BillingRates) -> bool {
    records.iter().any(|record| {
        let plans = record.plans().iter().map(|plan| &plan.terms);
        std::iter::once(&record.terms)
            .filter(|_| record.kind == Kind::TopUp)
            .chain(plans)
            .any(|terms| rates.estimated(&terms.currency))
    })
}

impl Overview {
    pub(super) fn new(records: &[Record], key: &Key) -> Self {
        let (today, rates) = (key.today, key.frame.rates);
        let mut groups = BTreeMap::<String, Group>::new();
        for (index, record) in records.iter().enumerate() {
            let service = record.service_key();
            let group = groups.entry(service).or_insert_with_key(|service| Group {
                key: service.clone(),
                name: services::name(record).to_owned(),
                lead: index,
                records: Vec::new(),
                monthly: 0.0,
                paid: 0.0,
                paid_this_year: 0.0,
                usage: services::index(service)
                    .and_then(|index| Some(key.frame.month?[index]))
                    .filter(|cost| *cost != Cost::default()),
                accounts: 0,
                ended: false,
                next: None,
            });
            let monthly = record.monthly_usd(today, rates);
            group.monthly += monthly;
            group.next = group
                .next
                .into_iter()
                .chain(record.next_charge(today))
                .min();
            group.records.push(Member {
                record: index,
                status: record.status(today),
                monthly,
            });
        }
        let mut groups: Vec<_> = groups.into_values().collect();
        for group in &mut groups {
            group.records.sort_by(|left, right| {
                left.status
                    .cmp(&right.status)
                    .then_with(|| right.monthly.total_cmp(&left.monthly))
            });
            group.lead = group.records[0].record;
            group.ended = group.count(|status| status != Status::Ended) == 0;
            group.accounts = accounts(records, group);
        }
        groups.sort_by(|left, right| {
            let live = |group: &Group| group.count(|status| status != Status::Ended);
            left.ended
                .cmp(&right.ended)
                .then_with(|| right.monthly.total_cmp(&left.monthly))
                .then_with(|| live(right).cmp(&live(left)))
        });
        let mut group_of = vec![0; records.len()];
        for (index, group) in groups.iter().enumerate() {
            for member in &group.records {
                group_of[member.record] = index;
            }
        }

        let new_year = new_year(today);
        let mut paid_this_year = 0.0;
        let (mut payments_this_year, mut payments) = (0, 0);
        for event in events(records, NaiveDate::MIN, today, today) {
            let usd = event.usd(records, rates);
            let group = group_of[event.record];
            groups[group].paid += usd;
            let paid = usize::from(event.kind != EventKind::Ends && event.amount > 0);
            payments += paid;
            if event.day >= new_year {
                payments_this_year += paid;
                paid_this_year += usd;
                groups[group].paid_this_year += usd;
            }
        }
        let through = today.checked_add_days(Days::new(HORIZON)).unwrap_or(today);
        let coming = events(records, today, through, today);
        let charges = coming
            .iter()
            .filter(|event| event.kind == EventKind::Charge);
        let upcoming_usd = charges.map(|event| event.usd(records, rates)).sum();
        let month_worth = Worth::total(groups.iter().filter_map(Group::worth));
        let year_worth = key.frame.year.and_then(|costs| {
            Worth::total(groups.iter().filter_map(|group| {
                Worth::new(group.paid_this_year, costs[services::index(&group.key)?])
            }))
        });
        Self {
            monthly: groups.iter().map(|group| group.monthly).sum(),
            paid_this_year,
            payments_this_year,
            payments,
            paid: groups.iter().map(|group| group.paid).sum(),
            since: records
                .iter()
                .filter_map(|record| record.first_paid(today))
                .min(),
            month_worth,
            year_worth,
            upcoming: upcoming(records, coming),
            upcoming_usd,
            estimated: estimated(records, rates),
            groups,
            group_of,
        }
    }
}

/// How many accounts a service's records belong to. Each unbound record counts as its own.
fn accounts(records: &[Record], group: &Group) -> usize {
    let mut bound = Vec::new();
    let mut unbound = 0;
    for member in &group.records {
        let record = &records[member.record];
        if !record.bound() {
            unbound += 1;
        } else if !bound.contains(&&record.binding) {
            bound.push(&record.binding);
        }
    }
    bound.len() + unbound
}

fn upcoming(records: &[Record], coming: Vec<Event>) -> Vec<Event> {
    let mut next: Vec<Option<Event>> = vec![None; records.len()];
    for event in coming {
        let held = &mut next[event.record];
        match event.kind {
            EventKind::Charge if event.amount > 0 => {
                if held.is_none_or(|held| held.kind == EventKind::Ends) {
                    *held = Some(event);
                }
            }
            EventKind::Ends if held.is_none() => *held = Some(event),
            _ => {}
        }
    }
    let mut events: Vec<_> = next.into_iter().flatten().collect();
    events.sort_by_cached_key(|event| (event.day, records[event.record].service_key()));
    events
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Filter {
    #[default]
    All,
    Active,
    TopUps,
    Unbound,
    Ended,
}

impl Filter {
    pub(super) const EACH: [(Self, &'static str); 5] = [
        (Self::All, "All"),
        (Self::Active, "Active"),
        (Self::TopUps, "Top-ups"),
        (Self::Unbound, "Unbound"),
        (Self::Ended, "Ended"),
    ];

    pub(super) fn matches(self, group: &Group, records: &[Record]) -> bool {
        match self {
            Self::All => !group.ended,
            Self::Active => {
                group.count(|status| matches!(status, Status::Active | Status::Cancelling)) > 0
            }
            Self::TopUps => group.count(|status| status == Status::TopUp) > 0,
            Self::Unbound => group.records.iter().any(|member| {
                let record = &records[member.record];
                !record.bound() && !record.is_custom()
            }),
            Self::Ended => group.count(|status| status == Status::Ended) > 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Sort {
    #[default]
    Cost,
    Next,
    Name,
}

impl Sort {
    /// The groups a filter keeps, in this order.
    pub(super) fn order(
        self,
        overview: &Overview,
        filter: Filter,
        records: &[Record],
    ) -> Vec<usize> {
        let groups = &overview.groups;
        let mut order: Vec<_> = (0..groups.len())
            .filter(|&index| filter.matches(&groups[index], records))
            .collect();
        match self {
            Self::Cost => {}
            Self::Next => order.sort_by_key(|&index| groups[index].next.unwrap_or(NaiveDate::MAX)),
            Self::Name => order.sort_by_cached_key(|&index| groups[index].name.to_lowercase()),
        }
        order
    }
}
