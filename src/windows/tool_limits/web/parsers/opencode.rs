use serde_json::Value;

use super::{Amount, Error, Reading, meter, time, usd};

/// A whole number, which the console can write as text.
fn whole(value: &Value) -> Option<f64> {
    let digits = |text: &&str| {
        let text = text.strip_prefix('-').unwrap_or(text);
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
    };
    match value {
        Value::String(text) => Some(text.as_str()).filter(digits)?.parse().ok(),
        value => value.as_i64().map(|number| number as f64),
    }
}

/// The Go windows, or none without a Go plan.
pub(in crate::windows::tool_limits::web) fn opencode_go(
    body: &Value,
) -> Result<Vec<Reading>, Error> {
    let access = match body.get("access") {
        _ if body.is_null() => return Ok(Vec::new()),
        Some(Value::Null) => return Ok(Vec::new()),
        access => access.ok_or(Error::Invalid)?,
    };
    let mut rows = Vec::new();
    for (name, label) in [
        ("fiveHour", "5-hour"),
        ("week", "Weekly"),
        ("month", "Monthly"),
    ] {
        let window = &access["meters"][name];
        if window.is_null() && name != "fiveHour" {
            continue;
        }
        let used = whole(&window["usedMicroCents"]).filter(|used| *used >= 0.0);
        let limit = whole(&window["limitMicroCents"]).filter(|limit| *limit > 0.0);
        let (used, limit) = used.zip(limit).ok_or(Error::Invalid)?;
        let ends = || time(&access["endsAt"]).filter(|_| name == "month");
        let reset = time(&window["resetsAt"]).or_else(ends);
        let share = (used / limit * 100.0).min(100.0);
        rows.push(meter(label, Amount::Used(share), reset));
    }
    Ok(rows)
}

/// The prepaid balance. Other ways to pay have none.
pub(in crate::windows::tool_limits::web) fn opencode_balance(
    body: &Value,
) -> Result<Option<Reading>, Error> {
    let billing = body["billingMode"].as_str().unwrap_or_default();
    let mode = body["mode"].as_str().unwrap_or_default();
    if !matches!(billing, "prepaid" | "legacy" | "seat" | "credit")
        || !matches!(mode, "pay-as-you-go" | "invoiceable")
    {
        return Err(Error::Invalid);
    }
    if billing != "prepaid" || mode != "pay-as-you-go" {
        return Ok(None);
    }
    let balance = &body["balanceMicroCents"];
    let balance = whole(balance).filter(|_| balance.is_string());
    let balance = balance.ok_or(Error::Invalid)?;
    Ok(Some(usd("Balance", balance / 100_000_000.0)))
}
