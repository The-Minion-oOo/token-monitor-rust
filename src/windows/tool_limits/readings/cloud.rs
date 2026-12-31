use crate::windows::limit_readings::{Foot, Spend};
use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};
use serde_json::Value;

use super::{
    Amount, Reading, epoch_ms, epoch_seconds_or_millis, identify, iso, meter, money, number,
    percentage, shown, spent, usd,
};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::tool_limits::Error;

fn nonnegative(value: &Value) -> Option<f64> {
    number(value).filter(|&value| value >= 0.0)
}

pub(super) fn alibaba(body: &Value, coding: bool) -> Result<Vec<Reading>, Error> {
    if !body.is_object() || body["hasQuotaData"] == false {
        return Err(Error::Unavailable);
    }
    let mut rows = Vec::new();
    for (key, label) in if coding {
        [
            ("per5Hour", "5-hour"),
            ("perWeek", "Weekly"),
            ("perBillMonth", "Monthly"),
        ]
    } else {
        [
            ("per5Hour", "5-hour"),
            ("per1Week", "Weekly"),
            ("per1Month", "Monthly"),
        ]
    } {
        if !coding {
            // As in Javis, a value that can't be read only leaves out its own window or reset.
            if let Some(used) = number(&body[format!("{key}Percentage")]) {
                let reset = &body[format!("{key}ResetTime")];
                let at = number(reset).and_then(epoch_seconds_or_millis);
                let at = at.or_else(|| iso(reset).ok().flatten());
                rows.push(meter(label, Amount::Used(used.clamp(0.0, 1.0) * 100.0), at));
            }
            continue;
        }
        let fraction = &body[key]["percentage"];
        if !fraction.is_null() {
            let at = epoch_ms(&body[key]["resetTime"])?;
            let used = nonnegative(fraction).ok_or(Error::Invalid)? * 100.0;
            let mut row = meter(label, Amount::Used(used.min(100.0)), at);
            if let (Some(used), Some(total)) = (
                nonnegative(&body[key]["usedQuota"]),
                nonnegative(&body[key]["totalQuota"]),
            ) {
                row.foot = Some(Foot::Tokens { used, limit: total });
                let (used, total) = (shown(used), shown(total));
                row.detail = Some(format!("{used} of {total} quota units used"));
            }
            rows.push(row);
        }
    }
    if rows.is_empty() && !coding {
        return Err(Error::Unavailable);
    }
    Ok(rows)
}

fn usage_meter(
    label: &'static str,
    used: f64,
    total: f64,
    reset: Option<DateTime<Utc>>,
) -> Reading {
    let percent = if total == 0.0 {
        100.0
    } else {
        (used / total * 100.0).min(100.0)
    };
    meter(label, Amount::Used(percent), reset)
}

pub(super) fn openrouter_key(body: &Value, observed: DateTime<Utc>) -> Result<Vec<Reading>, Error> {
    let data = &body["data"];
    if !data.is_object() {
        return Err(Error::Invalid);
    }
    let today = observed.date_naive();
    let days_until_monday = 7 - today.weekday().num_days_from_monday();
    let (year, month) = if today.month() == 12 {
        (today.year() + 1, 1)
    } else {
        (today.year(), today.month() + 1)
    };
    let at_midnight = |date: Option<NaiveDate>| {
        date.and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|date| date.and_utc())
    };
    let daily = at_midnight(today.succ_opt());
    let weekly = at_midnight(today.checked_add_days(Days::new(days_until_monday.into())));
    let monthly = at_midnight(NaiveDate::from_ymd_opt(year, month, 1));
    let period = data["limit_reset"].as_str();
    let (label, usage_field, next) = match period {
        Some("daily") => ("Daily key limit", "usage_daily", daily),
        Some("weekly") => ("Weekly key limit", "usage_weekly", weekly),
        Some("monthly") => ("Monthly key limit", "usage_monthly", monthly),
        Some(_) => ("API key limit", "", None),
        None => ("API key limit", "usage", None),
    };
    let mut rows = Vec::new();
    if let Some(total) = nonnegative(&data["limit"]) {
        let provider_remaining = data["limit_remaining"]
            .as_f64()
            .filter(|amount| amount.is_finite());
        let fallback = || {
            if usage_field.is_empty() || !data["limit_remaining"].is_null() {
                return None;
            }
            let usage = nonnegative(&data[usage_field])?;
            let byok = match data["include_byok_in_limit"].as_bool() {
                Some(true) => nonnegative(&data[format!("byok_{usage_field}")])?,
                Some(false) => 0.0,
                None => return None,
            };
            let used = usage + byok;
            used.is_finite().then_some(used)
        };
        if let Some(used) = provider_remaining
            .map(|remaining| (total - remaining).max(0.0))
            .filter(|amount| amount.is_finite())
            .or_else(fallback)
        {
            let mut row = usage_meter(label, used, total, next);
            row.spending_detail(format!("${} used of ${}", money(used), money(total)));
            let left = (total - used).max(0.0);
            row.foot = Some(crate::windows::shared_limits::key_limit(left, total));
            rows.push(row);
        }
    } else if data.get("limit") == Some(&Value::Null) {
        rows.push(meter(label, Amount::NoKeyCap, None));
    }
    let budget = &data["effective_budget"];
    if let (Some(total), Some(remaining)) = (
        nonnegative(&budget["limit_usd"]),
        nonnegative(&budget["remaining_usd"]),
    ) {
        let reset = iso(&budget["resets_at"]).ok().flatten();
        let mut row = usage_meter(
            "Effective budget",
            (total - remaining).max(0.0),
            total,
            reset,
        );
        row.spending_detail(format!(
            "${} remaining of ${}",
            money(remaining),
            money(total)
        ));
        rows.push(row);
    }
    let spend = Spend {
        currency: "USD".into(),
        today: nonnegative(&data["usage_daily"]),
        week: nonnegative(&data["usage_weekly"]),
        month: nonnegative(&data["usage_monthly"]),
        total: nonnegative(&data["usage"]),
        ..Spend::default()
    };
    match (rows.last_mut(), spend.total) {
        (Some(row), _) => row.spend = Some(spend),
        (None, Some(total)) => rows.push(spent("Spend", total)),
        _ => (),
    }
    Ok(rows)
}

pub(super) fn openrouter_credits(body: &Value) -> Result<Vec<Reading>, Error> {
    let data = &body["data"];
    let total = nonnegative(&data["total_credits"]).ok_or(Error::Invalid)?;
    let used = nonnegative(&data["total_usage"]).ok_or(Error::Invalid)?;
    let mut balance = usd("Account credit balance", (total - used).max(0.0));
    balance.spending_detail(format!(
        "${} used of ${} purchased",
        money(used),
        money(total)
    ));
    Ok(vec![balance])
}

pub(super) fn ollama(body: &Value, notices: &mut Vec<&'static str>) -> Result<Vec<Reading>, Error> {
    if !body.is_object() {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    let included = &body["included"];
    if let Some(balance) = nonnegative(&included["balance_usd"]) {
        let end = iso(&included["period"]["until"]).unwrap_or_else(|_| {
            notices.push("The provider returned an unreadable monthly reset time.");
            None
        });
        let allowance = nonnegative(&included["allowance_usd"]).filter(|&amount| amount > 0.0);
        if let Some(allowance) = allowance {
            let used = (allowance - balance).max(0.0);
            let mut row = usage_meter("Monthly included usage", used, allowance, end);
            row.spending_detail(format!("${} used of ${}", money(used), money(allowance)));
            row.foot = Some(Foot::Lead(format!("${balance:.2}")));
            rows.push(row);
        } else {
            let mut remaining = usd("Monthly included balance", balance);
            remaining.resets_at = end;
            rows.push(remaining);
        }
    } else {
        for (key, label) in [("session", "5-hour"), ("weekly", "Weekly")] {
            let window = &included[key];
            if !window.is_null() {
                match (
                    percentage(window["remaining_percent"].as_f64()),
                    iso(&window["resets_at"]),
                ) {
                    (Ok(remaining), Ok(reset)) => {
                        rows.push(meter(label, Amount::Used(100.0 - remaining), reset))
                    }
                    _ => notices.push("An included quota window was unavailable for this check."),
                }
            }
        }
    }
    if let Some(purchased) = nonnegative(&body["purchased"]["balance_usd"]) {
        rows.push(usd("Purchased credit balance", purchased));
    }
    Ok(rows)
}

/// The Token Pass and the ordinary balance of a gateway key, which run out on their own.
pub(super) fn vercel(body: &Value) -> Result<Vec<Reading>, Error> {
    let pass = body.get("token_pass").ok_or(Error::Invalid)?;
    let mut rows = Vec::new();
    if !pass.is_null() {
        let left = nonnegative(&pass["remaining"]).ok_or(Error::Invalid)?;
        let reset = |own: &Value| iso(&own["resets_at"]).ok().flatten();
        let window = &pass["window"];
        let cap = nonnegative(&window["limit"]).filter(|&cap| cap > 0.0);
        let granted = &pass["granted"];
        let granted = if granted.is_null() || granted == "" {
            // The cap of the standard pass is a fifth of what the month has.
            cap.map(|cap| cap * 5.0)
        } else {
            nonnegative(granted)
        };
        let mut row = match granted.filter(|&all| all > 0.0 && left <= all) {
            Some(all) => {
                let used = all - left;
                let mut row = usage_meter("Token Pass", used, all, None);
                row.foot = Some(Foot::Money {
                    used,
                    limit: all,
                    currency: "USD".into(),
                });
                row
            }
            None => usd("Token Pass", left),
        };
        row.resets_at = reset(pass);
        rows.push(row);
        if let (Some(used), Some(cap)) = (nonnegative(&window["used"]), cap) {
            rows.push(usage_meter("5-hour", used, cap, reset(window)));
        }
    }
    if let Some(balance) = number(&body["balance"]) {
        let mut row = usd("Gateway Credits", balance);
        row.note_only = true;
        rows.push(row);
    }
    Ok(rows)
}

pub(super) fn ark(body: &Value, notices: &mut Vec<&'static str>) -> Result<Vec<Reading>, Error> {
    let viewer = &body["viewer"];
    match viewer["auth_method"].as_str() {
        Some("none") => return Err(Error::CliSignedOut),
        Some("aksk" | "apikey") => (),
        Some(method)
            if !method.trim().is_empty()
                && viewer["account_id"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty()) => {}
        _ => return Err(Error::Invalid),
    }
    let items = body["items"].as_array().ok_or(Error::Invalid)?;
    if items.len() > 24 {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    for (product, name, failure) in [
        (
            "coding-plan",
            "Coding Plan",
            "Coding Plan was unavailable for this check.",
        ),
        (
            "agent-plan",
            "Agent Plan",
            "Agent Plan was unavailable for this check.",
        ),
    ] {
        let mut matching = items.iter().filter(|item| item["product"] == product);
        if let Some(item) = matching.next() {
            if matching.next().is_some() {
                notices.push(failure);
                continue;
            }
            match ark_plan(item, name) {
                Ok(plan) => rows.extend(identify(plan, ark_identity(viewer, product))),
                Err(_) => notices.push(failure),
            }
        }
    }
    Ok(rows)
}

fn ark_identity(viewer: &Value, product: &str) -> Option<AccountIdentity> {
    let field = |name| match viewer.get(name) {
        None | Some(Value::Null) => Some(""),
        Some(Value::String(text))
            if text.len() <= 128
                && text.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
                }) =>
        {
            Some(text.as_str())
        }
        _ => None,
    };
    let account = field("account_id")?;
    if account.is_empty() || account.eq_ignore_ascii_case("unknown") {
        return None;
    }
    let user = field("user_id")?;
    let region = field("region")?;
    Some(AccountIdentity::from_verified_parts(
        AccountProvider::Volcengine,
        &["arkcli", account, user, region, product],
    ))
}

fn ark_plan(item: &Value, name: &'static str) -> Result<Vec<Reading>, Error> {
    if item
        .get("error")
        .is_some_and(|error| !error.is_null() && error.as_str() != Some(""))
    {
        return Err(Error::Unavailable);
    }
    match item["subscribed"].as_bool() {
        Some(true) => (),
        Some(false) => return Ok(Vec::new()),
        None => return Err(Error::Invalid),
    }
    let periods = item["periods"].as_array().ok_or(Error::Invalid)?;
    let mut rows = Vec::new();
    for (key, title) in [
        ("5h", "5-hour"),
        ("daily", "Daily"),
        ("weekly", "Weekly"),
        ("monthly", "Monthly"),
    ] {
        let mut matches = periods
            .iter()
            .filter(|entry| entry["label"] == key || (key == "5h" && entry["label"] == "session"));
        let Some(period) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            return Err(Error::Invalid);
        }
        let reset = iso(&period["reset_at"])?;
        let (percent, detail) = if period.get("total").is_none() && period.get("used").is_none() {
            (
                period["percent"]
                    .as_f64()
                    .filter(|&value| value >= 0.0)
                    .ok_or(Error::Invalid)?
                    .min(100.0),
                None,
            )
        } else {
            let total = period["total"]
                .as_f64()
                .filter(|&n| n >= 0.0)
                .ok_or(Error::Invalid)?;
            if total == 0.0 {
                continue;
            }
            let used = match period.get("used") {
                None if period["percent"].as_f64() == Some(0.0) => 0.0,
                Some(value) => value.as_f64().filter(|&n| n >= 0.0).ok_or(Error::Invalid)?,
                None => return Err(Error::Invalid),
            };
            let percent = (used / total * 100.0).min(100.0);
            let (used, total) = (shown(used), shown(total));
            (percent, Some(format!("{used} of {total} quota units used")))
        };
        let mut reading = meter(format!("{name} · {title}"), Amount::Used(percent), reset);
        reading.detail = detail;
        rows.push(reading);
    }
    if rows.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(rows)
}
