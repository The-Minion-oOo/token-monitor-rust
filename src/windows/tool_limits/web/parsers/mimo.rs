use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::Value;

use super::{Amount, Error, Reading, field, meter, plan_name, time};
use crate::windows::currency::written;
use crate::windows::limit_readings::{Counter, LocalDetail, Spend};
use crate::windows::tool_limits::readings::{balance, money, shown};

/// The console's answer without its envelope.
pub(in crate::windows::tool_limits::web) fn mimo_body(mut body: Value) -> Result<Value, Error> {
    match amount(&body["code"]) {
        Some(0.0) => (),
        None if body["code"].is_null() => (),
        Some(401.0 | 403.0) => return Err(Error::Unauthorized),
        _ => return Err(Error::Unavailable),
    }
    Ok(match body.get_mut("data") {
        Some(data) if data.is_object() => data.take(),
        _ => body,
    })
}

/// Amounts can be text with a sign or thousands separators.
fn amount(value: &Value) -> Option<f64> {
    let number = value.as_f64().or_else(|| {
        let text = value.as_str()?.replace([',', '%', '$'], "");
        text.trim().parse().ok()
    });
    number.filter(|number| number.is_finite())
}

fn word(value: &Value) -> String {
    let text = value.as_str().unwrap_or_default().trim();
    text.to_ascii_lowercase().replace([' ', '-'], "_")
}

/// Times without a zone are in UTC.
fn moment(value: &Value) -> Option<DateTime<Utc>> {
    let text = value.as_str()?.trim();
    let local = || NaiveDateTime::parse_from_str(&text.replace('T', " "), "%Y-%m-%d %H:%M:%S%.f");
    time(value).or_else(|| Some(local().ok()?.and_utc()))
}

/// The rows and the plan of one console account.
pub(in crate::windows::tool_limits::web) fn mimo_console(
    wallet: &Value,
    detail: &Value,
    usage: &Value,
    spend: &Value,
    now: DateTime<Utc>,
) -> Result<(Vec<Reading>, String), Error> {
    let total = amount(&wallet["balance"]).ok_or(Error::Invalid)?;
    let currency = wallet["currency"].as_str().unwrap_or_default().trim();
    let currency = currency.to_ascii_uppercase();
    if currency.len() > 8 || !currency.bytes().all(|byte| byte.is_ascii_uppercase()) {
        return Err(Error::Invalid);
    }

    let none = |name: &str| {
        matches!(
            name,
            "default" | "none" | "no_plan" | "not_subscribed" | "unsubscribed"
        )
    };
    let name = field(detail, &["planCode", "plan_code", "planName", "plan_name"]);
    let status = word(field(
        detail,
        &[
            "planStatus",
            "plan_status",
            "subscriptionStatus",
            "subscription_status",
            "status",
            "state",
        ],
    ));
    let plan = word(name);
    let end = moment(field(detail, &["currentPeriodEnd", "current_period_end"]));
    let subscribed = !none(&plan) && !none(&status);
    let named = !plan.is_empty();
    let expired = subscribed
        && (matches!(status.as_str(), "expired" | "ended")
            || detail["expired"] == true
            || word(&detail["expired"]) == "true"
            || (named && end.is_some_and(|end| end <= now)));
    let flags = [&detail["active"], &detail["isActive"]];
    let stated = !status.is_empty() || flags.iter().any(|flag| flag.is_boolean());
    let active = subscribed
        && !expired
        && (matches!(status.as_str(), "active" | "subscribed")
            || flags.iter().any(|flag| **flag == true)
            || (!stated && named && end.is_some()));

    let month = field(usage, &["monthUsage", "month_usage"]);
    let items = month["items"].as_array().filter(|items| !items.is_empty());
    let item = match items {
        Some(items) => items
            .iter()
            .find(|item| word(&item["name"]) == "month_total_token")
            .unwrap_or(&Value::Null),
        None => month,
    };
    let limit = amount(&item["limit"]).filter(|limit| *limit > 0.0);

    let mut rows = Vec::new();
    if let Some(limit) = limit.filter(|_| active) {
        let used = amount(&item["used"]).map(|used| used.max(0.0));
        // `percent` is a ratio that can pass 1, so the counts come first.
        let share = used.map(|used| used / limit).or(amount(&item["percent"]));
        if let Some(share) = share {
            let share = Amount::Used((share * 100.0).clamp(0.0, 100.0));
            let mut row = meter("Token Plan", share, end);
            row.detail = used.map(|used| {
                let [used, limit, left] = [used, limit, (limit - used).max(0.0)].map(shown);
                format!("{used} of {limit} credits used · {left} remaining")
            });
            rows.push(row);
        }
    }
    if expired {
        rows.push(meter("Token Plan", Amount::Ended, None));
    }
    let mut row = balance("Balance", &currency, total);
    for (label, names) in [
        ("Gift", ["giftBalance", "gift_balance"]),
        ("Cash", ["cashBalance", "cash_balance"]),
    ] {
        if let Some(amount) = amount(field(wallet, &names)) {
            let amount = money(amount);
            let value = if currency.is_empty() {
                amount
            } else {
                written(&currency, &amount)
            };
            row.local_details.push(LocalDetail::Text(label, value));
        }
    }
    let cost = field(spend, &["costUsage", "cost_usage"]);
    let total = amount(field(cost, &["totalCost", "total_cost"]));
    let spend = Spend {
        currency,
        counter: total.map(Counter::Spent),
        month: amount(field(cost, &["currentMonthCost", "current_month_cost"])),
        total,
        ..Spend::default()
    };
    row.spend = (spend.month.or(total).is_some()).then_some(spend);
    rows.push(row);

    let plan = if active || expired {
        plan_name(name.as_str().unwrap_or_default()).unwrap_or_else(|| "Token Plan".into())
    } else {
        "Pay-as-you-go".into()
    };
    Ok((rows, plan))
}
