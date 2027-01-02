//! What is left of the credits for the OpenAI API, from the billing page of its website.

use super::{Amount, Error, Reading, meter, money, number, seconds, shown};
use crate::windows::limit_readings::End;
use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;

/// More dates than this say less than the next one alone.
const MOST_DATES: usize = 12;

fn amount(value: &Value) -> Result<f64, Error> {
    number(value).filter(|n| *n >= 0.0).ok_or(Error::Invalid)
}

/// The end or the start of a grant. Without one it always counts.
fn date(value: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    seconds(value).map(Some).ok_or(Error::Invalid)
}

pub(in super::super) fn openai_credits(body: &Value, now: DateTime<Utc>) -> Result<Reading, Error> {
    let grants = body["grants"]["data"].as_array();
    let grants = grants.filter(|_| body["object"] == "credit_summary");
    let left = amount(&body["total_available"])?;
    let paid = &body["total_paid_available"];
    // Credits that were bought aren't among the grants, so then their sum isn't the whole.
    let mut whole = !paid.is_null() && amount(paid)? == 0.0;
    let (mut total, mut usable) = (0.0, 0.0);
    let mut ends = BTreeMap::new();
    let mut next = None;
    for grant in grants.ok_or(Error::Invalid)? {
        let granted = amount(&grant["grant_amount"])?;
        let rest = granted - amount(&grant["used_amount"])?;
        let (start, end) = (date(&grant["effective_at"])?, date(&grant["expires_at"])?);
        whole &= rest >= 0.0;
        let waits = grant["is_scheduled"] == true
            || grant["is_held_for_prepaid_transition"] == true
            || start.is_some_and(|start| start > now)
            || end.is_some_and(|end| end <= now);
        if waits || rest <= 0.0 {
            continue;
        }
        total += granted;
        usable += rest;
        if let Some(end) = end {
            next = next.into_iter().chain([end]).min();
            *ends.entry(end.date_naive()).or_insert(0.0) += rest;
        }
    }
    let written = |dollars| format!("${}", money(shown(dollars)));
    let (currency, text) = ("USD".to_owned(), money(shown(left)));
    let mut details = Vec::new();
    let known = whole && total > 0.0 && (usable - left).abs() <= 1e-6;
    let amount = if known {
        details.push(format!("{} remaining of {}", written(left), written(total)));
        let used = 100.0 * (1.0 - left / total);
        Amount::Share {
            used,
            currency,
            total: text,
        }
    } else {
        Amount::Balance {
            currency,
            total: text,
        }
    };
    let most = if ends.len() > MOST_DATES {
        1
    } else {
        ends.len()
    };
    let ends = ends.iter().take(most);
    details.extend(ends.map(|(end, rest)| format!("{} expires {end}", written(*rest))));
    let mut row = meter("API credits", amount, next);
    row.end = End::Expiry;
    row.detail = (!details.is_empty()).then(|| details.join(" · "));
    Ok(row)
}
