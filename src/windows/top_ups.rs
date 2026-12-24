//! Top-up ledgers: single payments, and the balances seen between them.

use super::currency::BillingRates;
use super::subscriptions::{Kind, Record, imported, usd};
use crate::profile_json;
use crate::usage::Tool;
use chrono::{Datelike, Days, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io;
use std::path::Path;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TopUp {
    pub id: String,
    pub date: NaiveDate,
    pub amount_minor: u64,
    /// What the account received, when that differs from what was paid.
    #[serde(default)]
    pub credit_amount_minor: Option<u64>,
    #[serde(default)]
    pub credit_currency: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl TopUp {
    /// The currency of the credited amount. One without its own is in the ledger's.
    pub(super) fn credited_in<'a>(&'a self, ledger: &'a str) -> &'a str {
        match self.credit_currency.as_str() {
            "" => ledger,
            code => code,
        }
    }

    /// The credited amount. Zero in a file from another app means none was given.
    pub(super) fn credited(&self) -> Option<u64> {
        self.credit_amount_minor.filter(|minor| *minor > 0)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Balance {
    pub date: NaiveDate,
    pub amount_minor: u64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The latest balance set against what was paid in before it.
#[derive(Debug, PartialEq)]
pub(super) struct Reading {
    pub balance: u64,
    pub day: NaiveDate,
    /// The part of the credited money that is left.
    pub share: Option<f64>,
    /// When it is used up at the pace since the first top-up, unless that day has passed.
    pub runs_out: Option<NaiveDate>,
}

fn total<'a>(entries: impl Iterator<Item = &'a TopUp>) -> u64 {
    entries.fold(0, |sum, entry| sum.saturating_add(entry.amount_minor))
}

impl Record {
    /// Everything paid in, with entries dated ahead.
    pub(super) fn topped_up(&self) -> u64 {
        total(self.payments().iter())
    }

    pub(super) fn last_top_up(&self) -> Option<&TopUp> {
        self.payments().first()
    }

    /// The whole calendar month of `today`, with entries dated later in it.
    pub(super) fn topped_up_in_month(&self, today: NaiveDate) -> u64 {
        let month = |day: NaiveDate| (day.year(), day.month());
        let entries = self.payments().iter();
        total(entries.filter(|entry| month(entry.date) == month(today)))
    }

    /// The latest balance, until a later top-up adds to it.
    pub(super) fn balance(&self, today: NaiveDate, rates: BillingRates) -> Option<Reading> {
        // The last of several entries on one day is the newest.
        let made = self.balances.iter().filter(|entry| entry.date <= today);
        let latest = made.max_by_key(|entry| entry.date)?;
        let later = |entry: &TopUp| entry.date > latest.date && entry.date <= today;
        if self.payments().iter().any(later) {
            return None;
        }
        let mut reading = Reading {
            balance: latest.amount_minor,
            day: latest.date,
            share: None,
            runs_out: None,
        };
        let before = self
            .payments()
            .iter()
            .filter(|entry| entry.date <= latest.date);
        // Only a credit in another currency is converted, so the rest stays exact.
        let ledger = self.terms.currency.as_str();
        let credited: f64 = before
            .clone()
            .map(
                |entry| match (entry.credited(), entry.credited_in(ledger)) {
                    (None, _) => entry.amount_minor as f64,
                    (Some(minor), code) if code == ledger => minor as f64,
                    (Some(minor), code) => {
                        100.0 * usd(rates, minor, code) / usd(rates, 100, ledger)
                    }
                },
            )
            .sum();
        let left = latest.amount_minor as f64;
        if credited > 0.0 {
            reading.share = Some((left / credited).clamp(0.0, 1.0));
            let days = before
                .map(|entry| (latest.date - entry.date).num_days())
                .max()
                .unwrap_or(0);
            let spent = credited - left;
            if days > 0 && spent > 0.0 {
                let remaining = (left * days as f64 / spent).floor();
                let day = latest.date.checked_add_days(Days::new(remaining as u64));
                reading.runs_out = day.filter(|day| *day >= today);
            }
        }
        Some(reading)
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum SavedKind {
    TopUp,
    Balance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedEntry {
    tool: Tool,
    account: String,
    currency: String,
    day: NaiveDate,
    kind: SavedKind,
    hundredths: u64,
}

/// Groups the older flat list into one ledger for each tool, account and currency.
pub(super) fn import(path: &Path) -> io::Result<Vec<Record>> {
    let mut ledgers: Vec<Record> = Vec::new();
    for saved in profile_json::read::<Vec<SavedEntry>>(path)? {
        let ledger = imported("top", saved.tool, &saved.account, &saved.currency);
        let index = ledgers
            .iter()
            .position(|known| known.id == ledger.id)
            .unwrap_or_else(|| {
                ledgers.push(Record {
                    kind: Kind::TopUp,
                    ..ledger
                });
                ledgers.len() - 1
            });
        let ledger = &mut ledgers[index];
        match saved.kind {
            SavedKind::TopUp => ledger.top_ups.push(TopUp {
                id: format!("top_{}", ledger.top_ups.len() + 1),
                date: saved.day,
                amount_minor: saved.hundredths,
                credit_amount_minor: None,
                credit_currency: String::new(),
                extra: Map::new(),
            }),
            SavedKind::Balance => ledger.balances.push(Balance {
                date: saved.day,
                amount_minor: saved.hundredths,
                extra: Map::new(),
            }),
        }
    }
    Ok(ledgers)
}
