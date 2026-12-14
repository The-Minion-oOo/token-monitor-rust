mod ollama_html;
mod workbuddy;

pub(super) use ollama_html::ollama;
pub(super) use workbuddy::workbuddy;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{Error, workspace_id};
use crate::windows::tool_limits::readings::{
    Amount, Reading, epoch_seconds_or_millis, field, meter, money, number, usd,
};

fn time(value: &Value) -> Option<DateTime<Utc>> {
    value
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|date| date.with_timezone(&Utc))
}

fn seconds(value: &Value) -> Option<DateTime<Utc>> {
    let value = value.as_i64().or_else(|| value.as_str()?.parse().ok())?;
    (value > 0)
        .then(|| DateTime::from_timestamp(value, 0))
        .flatten()
}

fn milliseconds(value: f64) -> Option<i64> {
    (value.is_finite() && value >= 0.0 && value < i64::MAX as f64).then_some(value as i64)
}

fn notion_expiry(row: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    row.get("periodEndMs")
        .map(|value| {
            value
                .as_f64()
                .filter(|&time| time > 0.0)
                .and_then(milliseconds)
                .and_then(DateTime::from_timestamp_millis)
                .ok_or(Error::Invalid)
        })
        .transpose()
}

fn quota(
    label: impl Into<String>,
    used: f64,
    limit: f64,
    reset: Option<DateTime<Utc>>,
    units: &str,
) -> Result<Reading, Error> {
    if !used.is_finite() || used < 0.0 || !limit.is_finite() || limit <= 0.0 {
        return Err(Error::Invalid);
    }
    let mut row = meter(
        label,
        Amount::Used((used / limit * 100.0).min(100.0)),
        reset,
    );
    row.detail = Some(format!("{used} of {limit} {units} used"));
    Ok(row)
}

pub(super) fn cursor_legacy_plan(body: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    let plan = &body["planInfo"];
    let period = &plan["includedUsagePeriod"];
    // Older proto3 responses may omit the false flag. Require positive monthly
    // plan evidence in that case, and refuse contradictory weekly metadata.
    if !plan.is_object()
        || period == "INCLUDED_USAGE_PERIOD_WEEKLY"
        || match body.get("isMerged") {
            Some(flag) => flag != false,
            None => period != "INCLUDED_USAGE_PERIOD_MONTHLY",
        }
    {
        return Err(Error::Unavailable);
    }
    let end = &plan["billingCycleEnd"];
    Ok(end
        .as_i64()
        .or_else(|| end.as_str()?.trim().parse().ok())
        .filter(|value| *value > 0)
        .and_then(DateTime::from_timestamp_millis))
}

pub(super) fn cursor_legacy_spend(
    body: &Value,
    plan_end: Option<DateTime<Utc>>,
) -> Result<Vec<Reading>, Error> {
    let spend = &body["individualUsage"]["onDemand"];
    if spend
        .get("currency")
        .is_some_and(|currency| currency != "USD")
    {
        return Err(Error::Unavailable);
    }
    let used = spend["used"]
        .as_f64()
        .filter(|value| *value >= 0.0)
        .ok_or(Error::Unavailable)?;
    let limit = spend["limit"]
        .as_f64()
        .filter(|value| *value > 0.0)
        .ok_or(Error::Unavailable)?;
    let remaining = if spend["remaining"].is_null() {
        (limit - used).max(0.0)
    } else {
        spend["remaining"]
            .as_f64()
            .filter(|value| (0.0..=limit).contains(value))
            .ok_or(Error::Invalid)?
    };
    let percent = used.min(limit) / limit * 100.0;
    let mut row = usd("On-demand spend", used / 100.0);
    row.resets_at = time(&body["billingCycleEnd"]).or(plan_end);
    row.detail = Some(format!(
        "{percent:.1}% of USD {} · USD {} remaining",
        money(limit / 100.0),
        money(remaining / 100.0)
    ));
    Ok(vec![row])
}

pub(super) fn devin(body: &Value, organization: &str) -> Result<Vec<Reading>, Error> {
    let scope_matches = |row: &Value| {
        ["org_id", "organization_id", "organizationId"]
            .into_iter()
            .all(|key| row[key].is_null() || row[key] == organization)
    };
    let quota_usage = &body["quota_usage"];
    if !body.is_object() || !scope_matches(body) || !scope_matches(quota_usage) {
        return Err(Error::Invalid);
    }
    let flag = |name: &str, default| {
        body.get(name)
            .map_or(Ok(default), |value| value.as_bool().ok_or(Error::Invalid))
    };
    let percent = |value: &Value, inclusive| {
        let number = number(value).filter(|n| (0.0..=100.0).contains(n))?;
        Some(if number < 1.0 || (inclusive && number == 1.0) {
            number * 100.0
        } else {
            number
        })
    };
    let mut rows = Vec::new();
    if flag("has_quota_allocation", true)? {
        for (kind, label, minutes) in [("daily", "Daily", 1_440.0), ("weekly", "Weekly", 10_080.0)]
        {
            if flag(&format!("hide_{kind}_quota"), false)? {
                continue;
            }
            let current = &body[format!("{kind}_percentage")];
            let (used, reset) = if !current.is_null() {
                (
                    Some(percent(current, false).ok_or(Error::Invalid)?),
                    &body[format!("{kind}_reset_at")],
                )
            } else {
                let quota = format!("{kind}_quota");
                let fallback = [
                    &quota_usage[&quota],
                    &body[&quota],
                    &body[format!("{kind}_limit")],
                ]
                .into_iter()
                .find(|value| value.is_object())
                .unwrap_or(&Value::Null);
                if !scope_matches(fallback) {
                    return Err(Error::Invalid);
                }
                let used = percent(&fallback["used_percent"], true)
                    .or_else(|| {
                        percent(&fallback["remaining_percent"], true).map(|left| 100.0 - left)
                    })
                    .or_else(|| {
                        let limit = number(&fallback["limit"]).filter(|n| *n > 0.0)?;
                        let used = number(&fallback["used"]).filter(|n| *n >= 0.0);
                        if let Some(used) = used {
                            return Some(used.min(limit) / limit * 100.0);
                        }
                        let remaining =
                            number(&fallback["remaining"]).filter(|n| (0.0..=limit).contains(n))?;
                        Some((1.0 - remaining / limit) * 100.0)
                    });
                (
                    used,
                    field(fallback, &["resets_at", "reset_at", "next_reset_at"]),
                )
            };
            if let Some(used) = used {
                let reset = time(reset).or_else(|| number(reset).and_then(epoch_seconds_or_millis));
                let mut row = meter(label, Amount::Used(used), reset);
                row.minutes = Some(minutes);
                rows.push(row);
            }
        }
    }
    if let Some(balance) = number(&body["overage_balance"])
        .filter(|value| *value >= 0.0)
        .or_else(|| {
            number(&body["overage_balance_cents"])
                .filter(|value| *value >= 0.0 && value.fract() == 0.0)
                .map(|cents| cents / 100.0)
        })
    {
        rows.push(usd("Extra usage balance", balance));
    }
    Ok(rows)
}

pub(super) fn grok_credits(body: &Value, user_id: &str) -> Result<Vec<Reading>, Error> {
    let config = &body["config"];
    if !config.is_object() {
        return Err(Error::Unavailable);
    }
    if [body, config].into_iter().any(|value| {
        ["userId", "user_id"]
            .into_iter()
            .any(|key| !value[key].is_null() && value[key] != user_id)
    }) {
        return Err(Error::Invalid);
    }
    let cents = |value: &Value| {
        let fields = value.as_object()?;
        if fields.is_empty() {
            Some(0)
        } else {
            fields.get("val")?.as_u64()
        }
    };
    let mut rows = Vec::new();
    let (used, start, end, kind) = if !config["creditUsagePercent"].is_null() {
        let used = config["creditUsagePercent"]
            .as_f64()
            .filter(|n| (0.0..=100.0).contains(n))
            .ok_or(Error::Invalid)?;
        let period = &config["currentPeriod"];
        (
            Some(used),
            time(&period["start"]),
            time(&period["end"]),
            period["type"].as_str(),
        )
    } else {
        let used = cents(&config["used"]);
        let cap = cents(&config["monthlyLimit"]).filter(|value| *value > 0);
        (
            used.zip(cap)
                .map(|(used, cap)| (used.min(cap) as f64 / cap as f64) * 100.0),
            time(&config["billingPeriodStart"]),
            time(&config["billingPeriodEnd"]),
            Some("USAGE_PERIOD_TYPE_MONTHLY"),
        )
    };
    if let Some(used) = used {
        let minutes = start.zip(end).and_then(|(start, end)| {
            let minutes = (end - start).num_minutes();
            (minutes > 0).then_some(minutes)
        });
        let label = match kind {
            Some("USAGE_PERIOD_TYPE_WEEKLY") => "Weekly",
            Some("USAGE_PERIOD_TYPE_MONTHLY") => "Monthly",
            _ => "Billing period",
        };
        let mut row = meter(
            label,
            Amount::Used(used),
            end.filter(|end| start.is_none_or(|start| *end > start)),
        );
        row.minutes = minutes.map(|value| value as f64);
        if config["isUnifiedBillingUser"] == true {
            row.detail = Some("Shared credits".into());
        }
        rows.push(row);
    }
    if let Some(prepaid) = cents(&config["prepaidBalance"]) {
        rows.push(meter(
            "Prepaid credits",
            Amount::Balance {
                currency: "USD".into(),
                total: format!("{}.{:02}", prepaid / 100, prepaid % 100),
            },
            None,
        ));
    }
    Ok(rows)
}

pub(super) fn qoder_credits(body: &Value, team: bool) -> Result<Vec<Reading>, Error> {
    let payload = body
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(body);
    let (label, names) = if team {
        ("Team credits", ["sharedQuota", "shared_quota"])
    } else {
        ("Credits", ["totalQuota", "total_quota"])
    };
    let summary = field(field(payload, &names), &["quotaSummary", "quota_summary"]);
    if !summary.is_object()
        || summary.get("unit").is_some_and(|unit| {
            !unit.is_null()
                && !unit
                    .as_str()
                    .is_some_and(|unit| unit.eq_ignore_ascii_case("credits"))
        })
    {
        return Err(Error::Invalid);
    }
    let used = number(field(summary, &["usedValue", "used_value"]))
        .filter(|value| *value >= 0.0)
        .ok_or(Error::Invalid)?;
    let limit = number(field(summary, &["limitValue", "limit_value"]))
        .filter(|value| *value >= 0.0)
        .ok_or(Error::Invalid)?;
    let remaining = field(summary, &["remainingValue", "remaining_value"]);
    let remaining = if remaining.is_null() {
        (limit - used).max(0.0)
    } else {
        number(remaining)
            .filter(|value| (0.0..=limit).contains(value))
            .ok_or(Error::Invalid)?
    };
    if limit == 0.0 {
        return if used == 0.0 {
            Ok(Vec::new())
        } else {
            Err(Error::Invalid)
        };
    }

    let reset = field(payload, &["nextResetAt", "next_reset_at"]);
    let reset = time(reset).or_else(|| number(reset).and_then(epoch_seconds_or_millis));
    let mut row = quota(label, used, limit, reset, "credits")?;
    row.detail = Some(format!(
        "{used} of {limit} credits used · {remaining} remaining"
    ));
    Ok(vec![row])
}

pub(super) fn zed(body: &Value) -> Result<Vec<Reading>, Error> {
    let current = &body["current_usage"];
    if !current.is_object() {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    let token_spend = &current["token_spend"];
    if let (Some(spent), Some(cap)) = (
        number(&current["token_spend_in_cents"])
            .filter(|spent| *spent >= 0.0)
            .or_else(|| number(&token_spend["spend_in_cents"])),
        number(&token_spend["limit_in_cents"]),
    ) && let Ok(mut row) = quota("Token Spend", spent, cap, None, "cents")
    {
        row.detail = Some(format!(
            "USD {:.2} of {:.2} used",
            spent / 100.0,
            cap / 100.0
        ));
        rows.push(row);
    }
    let predictions = &current["edit_predictions"];
    if let Some(limit) = predictions.get("limit") {
        if limit.is_null() {
            rows.push(meter("Edit Predictions", Amount::Unlimited, None));
        } else if let (Some(used), Some(limit)) = (number(&predictions["used"]), number(limit))
            && let Ok(row) = quota("Edit Predictions", used, limit, None, "predictions")
        {
            rows.push(row);
        }
    }
    Ok(rows)
}

pub(super) fn command_code(body: &Value) -> Result<Vec<Reading>, Error> {
    let credits = &body["credits"];
    let monthly =
        number(field(credits, &["monthlyCredits", "monthly_credits"])).ok_or(Error::Invalid)?;
    let window_names = &["windowLimits", "window_limits"];
    let windows = match field(credits, window_names) {
        Value::Null => field(body, window_names),
        windows => windows,
    };
    let mut rows = Vec::new();
    for (keys, label, minutes) in [
        (&["fiveHour", "five_hour"][..], "5-hour", 300.0),
        (&["weekly"][..], "Weekly", 10_080.0),
    ] {
        let raw = field(windows, keys);
        if let (Some(used), Some(cap)) =
            (number(&raw["used"]), number(field(raw, &["cap", "limit"])))
        {
            let reset = field(raw, &["resetAt", "reset_at"]);
            let reset = number(reset)
                .and_then(epoch_seconds_or_millis)
                .or_else(|| time(reset));
            if let Ok(mut row) = quota(label, used, cap, reset, "USD") {
                row.minutes = Some(minutes);
                rows.push(row);
            }
        }
    }
    rows.push(usd("Monthly credits", monthly));
    if let Some(purchased) = number(field(credits, &["purchasedCredits", "purchased_credits"]))
        .filter(|purchased| *purchased > 0.0)
    {
        rows.push(usd("Purchased credits", purchased));
    }
    Ok(rows)
}

pub(super) fn mistral_vibe(body: &Value) -> Result<Vec<Reading>, Error> {
    let entry = &body[0];
    if let Some(status) = entry["error"]["json"]["data"]["httpStatus"].as_u64() {
        return Err(match status {
            401 => Error::Unauthorized,
            403 => Error::Forbidden,
            429 => Error::Throttled,
            _ => Error::Unavailable,
        });
    }
    let reading = &entry["result"]["data"]["json"];
    let used = reading["usage_percentage"]
        .as_f64()
        .filter(|used| (0.0..=100.0).contains(used))
        .ok_or(Error::Unavailable)?;
    Ok(vec![meter(
        "Included Vibe Code",
        Amount::Used(used),
        time(&reading["reset_at"]),
    )])
}

pub(super) fn hark(body: &Value) -> Result<Vec<Reading>, Error> {
    let plan = &body["plan"];
    let meters = &body["meters"];
    if !plan.is_object() || !meters.is_object() {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    if plan["unlimited"] == true {
        rows.push(meter("Hark tokens", Amount::Unlimited, None));
    } else {
        let data = &meters["harkTokens"];
        for (label, used, total, reset) in [
            ("Daily tokens", "dailyUsed", "dailyLimit", "dailyResetsAt"),
            ("Monthly tokens", "poolUsed", "poolLimit", "poolResetsAt"),
        ] {
            let ceiling = number(&data[total]).ok_or(Error::Invalid)?;
            if ceiling > 0.0 {
                rows.push(quota(
                    label,
                    number(&data[used]).ok_or(Error::Invalid)?,
                    ceiling,
                    time(&data[reset]),
                    "tokens",
                )?);
            }
        }
        if let Some(features) = meters["perFeature"].as_array() {
            for row in features.iter().take(64) {
                if row["meter"] == "instances" {
                    continue;
                }
                let period = match row["period"].as_str() {
                    Some("day") => "Daily",
                    Some("month") => "Monthly",
                    _ => continue,
                };
                let Some(feature) = row["feature"].as_str().filter(|name| {
                    !name.trim().is_empty()
                        && name.len() <= 80
                        && !name.chars().any(char::is_control)
                }) else {
                    continue;
                };
                let feature = if feature == "message" {
                    "Messages"
                } else {
                    feature
                };
                for (used, limit, units) in [
                    ("countUsed", "countLimit", "uses"),
                    ("harkUsed", "harkLimit", "tokens"),
                ] {
                    if let Some(ceiling) = number(&row[limit]).filter(|&value| value > 0.0) {
                        rows.push(quota(
                            format!("{period} {feature} · {units}"),
                            number(&row[used]).ok_or(Error::Invalid)?,
                            ceiling,
                            time(&row["resetsAt"]),
                            units,
                        )?);
                    }
                }
            }
        }
    }
    let top_up = &body["autoTopup"];
    if top_up["enabled"] == true
        && let Some(spent) = number(&top_up["spentThisPeriodMinor"]).filter(|&value| value > 0.0)
    {
        rows.push(meter(
            "Top-up spend",
            Amount::Balance {
                currency: "USD".into(),
                total: format!("{:.2}", spent / 100.0),
            },
            None,
        ));
    }
    Ok(rows)
}

pub(super) fn manus(body: &Value) -> Result<Vec<Reading>, Error> {
    let names = [
        "totalCredits",
        "freeCredits",
        "refreshCredits",
        "maxRefreshCredits",
        "periodicCredits",
        "proMonthlyCredits",
    ];
    if !body.is_object() || !names.iter().any(|name| !body[name].is_null()) {
        return Err(Error::Invalid);
    }
    let credits = |key| {
        let value = &body[key];
        if value.is_null() {
            Ok(0.0)
        } else {
            number(value).filter(|&n| n >= 0.0).ok_or(Error::Invalid)
        }
    };
    let _ = credits("freeCredits")?;
    let mut rows = Vec::new();
    for (label, remaining, cap, reset) in [
        (
            if body["refreshInterval"] == "daily" {
                "Daily"
            } else {
                "Refresh"
            },
            "refreshCredits",
            "maxRefreshCredits",
            time(&body["nextRefreshTime"]),
        ),
        ("Monthly", "periodicCredits", "proMonthlyCredits", None),
    ] {
        let remaining = credits(remaining)?;
        let cap = credits(cap)?;
        if cap > 0.0 {
            rows.push(quota(
                label,
                (cap - remaining).max(0.0),
                cap,
                reset,
                "credits",
            )?);
        }
    }
    rows.push(meter(
        "Available credits",
        Amount::Balance {
            currency: "Credits".into(),
            total: credits("totalCredits")?.to_string(),
        },
        None,
    ));
    Ok(rows)
}

pub(super) fn trae_browser(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["code"] == 1001 {
        return Err(Error::Unauthorized);
    }
    if body["is_credits_billing"] != true {
        return Err(Error::Unavailable);
    }
    let usage = &body["usage_summary"];
    let count = |field: &str| {
        usage[field]
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or(Error::Invalid)
    };
    let used = count("consumed_amount")?;
    let limit = count("total_amount")?;
    let remaining = (limit - used).max(0.0);
    let decimals = |value: f64| {
        value
            .to_string()
            .split_once('.')
            .map_or(0, |(_, fraction)| fraction.len().max(2))
    };
    let precision = decimals(used).max(decimals(limit));
    let mut row = if limit > 0.0 {
        meter(
            "Credits",
            Amount::Used(used.min(limit) / limit * 100.0),
            None,
        )
    } else {
        meter("Credits remaining", Amount::QuotaUnits("0".into()), None)
    };
    row.detail = Some(format!(
        "{used:.precision$} of {limit:.precision$} credits used · {remaining:.precision$} remaining"
    ));
    Ok(vec![row])
}

pub(super) fn trae(body: &Value) -> Result<Vec<Reading>, Error> {
    let packs = body["user_entitlement_pack_list"]
        .as_array()
        .or_else(|| body["userEntitlementPackList"].as_array())
        .ok_or(Error::Invalid)?;
    let (mut total, mut used) = (0.0, 0.0);
    for pack in packs {
        let info = pack
            .get("entitlement_base_info")
            .or_else(|| pack.get("entitlementBaseInfo"))
            .ok_or(Error::Invalid)?;
        let allowance = &info["quota"];
        let ceiling = allowance
            .get("credits_limit")
            .or_else(|| allowance.get("creditsLimit"));
        let used_value = pack["usage"]
            .get("credits_amount")
            .or_else(|| pack["usage"].get("creditsAmount"));
        if allowance.is_object() && ceiling.is_none() && used_value.is_none() {
            continue;
        }
        let ceiling = ceiling.and_then(number).ok_or(Error::Invalid)?;
        let consumed = match used_value {
            Some(value) => number(value).ok_or(Error::Invalid)?,
            None => 0.0,
        };
        if ceiling < 0.0 || consumed < 0.0 || (ceiling == 0.0 && consumed > 0.0) {
            return Err(Error::Invalid);
        }
        total += ceiling;
        used += consumed;
    }
    Ok(vec![quota("Credits", used, total, None, "credits")?])
}

fn used_from_remaining(value: &Value) -> Option<f64> {
    number(value)
        .filter(|left| (0.0..=1.0).contains(left))
        .map(|left| (1.0 - left) * 100.0)
}

pub(super) fn stepfun(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["status"].as_u64() != Some(1) {
        return Err(Error::Unavailable);
    }
    let session = seconds(&body["five_hour_usage_reset_time"]);
    let week = seconds(&body["weekly_usage_reset_time"]);
    let credits = &body["plan_credit_rate_limit"];
    if session.is_none()
        && week.is_none()
        && (credits.is_object() || number(&body["plan_family"]) == Some(2.0))
    {
        let reset = seconds(&credits["subscription_credit_reset_time"]);
        if let Some(buckets) = credits["credit_buckets"]
            .as_array()
            .filter(|rows| !rows.is_empty())
        {
            let (mut total, mut balance) = (0.0, 0.0);
            for bucket in buckets {
                let end = number(&bucket["credit_total"])
                    .filter(|&n| n > 0.0)
                    .ok_or(Error::Invalid)?;
                let remaining = number(&bucket["credit_residual"])
                    .filter(|&n| (0.0..=end).contains(&n))
                    .ok_or(Error::Invalid)?;
                total += end;
                balance += remaining;
            }
            return Ok(vec![quota(
                "Credits",
                total - balance,
                total,
                reset,
                "credits",
            )?]);
        }
        let used = used_from_remaining(&credits["subscription_credit_left_rate"])
            .or_else(|| used_from_remaining(&credits["topup_credit_left_rate"]))
            .ok_or(Error::Invalid)?;
        return Ok(vec![meter("Credits", Amount::Used(used), reset)]);
    }
    let hour = used_from_remaining(&body["five_hour_usage_left_rate"]).ok_or(Error::Invalid)?;
    let weekly = used_from_remaining(&body["weekly_usage_left_rate"]).ok_or(Error::Invalid)?;
    let session = session.ok_or(Error::Invalid)?;
    let week = week.ok_or(Error::Invalid)?;
    Ok(vec![
        meter("5-hour", Amount::Used(hour), Some(session)),
        meter("Weekly", Amount::Used(weekly), Some(week)),
    ])
}

pub(super) fn opendesign(body: &Value, id: &str) -> Result<Vec<Reading>, Error> {
    if body["eligible"] != true || body["workspaceId"].as_str() != Some(id) {
        return Err(Error::Unavailable);
    }
    let entries = body["windows"].as_array().ok_or(Error::Invalid)?;
    let mut rows = Vec::new();
    for (duration, label) in [(18_000, "5-hour"), (604_800, "Weekly")] {
        let mut windows = entries
            .iter()
            .filter(|window| window["durationSeconds"].as_u64() == Some(duration));
        if let Some(window) = windows.next() {
            if windows.next().is_some() {
                return Err(Error::Invalid);
            }
            rows.push(quota(
                label,
                number(&window["usedCredits"]).ok_or(Error::Invalid)?,
                number(&window["limitCredits"]).ok_or(Error::Invalid)?,
                time(&window["resetsAt"]),
                "credits",
            )?);
        }
    }
    Ok(rows)
}

pub(super) fn notion_workspace(body: &Value, expected: Uuid) -> Result<Uuid, Error> {
    let map = body
        .as_object()
        .filter(|map| map.len() == 1)
        .ok_or(Error::Invalid)?;
    let (user, container) = map.iter().next().ok_or(Error::Invalid)?;
    let user = workspace_id(user).ok_or(Error::Invalid)?;
    for (name, id) in [("notion_user", user), ("space", expected)] {
        let records = container[name].as_object().ok_or(Error::Invalid)?;
        let mut matching = records
            .iter()
            .filter(|(key, _)| workspace_id(key) == Some(id));
        let (_, mut value) = matching.next().ok_or(Error::Forbidden)?;
        if matching.next().is_some() {
            return Err(Error::Invalid);
        }
        for _ in 0..2 {
            if let Some(wrapper) = value.get("value") {
                value = wrapper;
            }
        }
        if value["id"].as_str().and_then(workspace_id) != Some(id) {
            return Err(Error::Forbidden);
        }
    }
    Ok(user)
}

pub(super) fn notion(body: &Value, now: DateTime<Utc>) -> Result<Vec<Reading>, Error> {
    let status = body["status"].as_str().ok_or(Error::Invalid)?;
    if !matches!(status, "not_applicable" | "within_limit")
        || body
            .get("enforcement")
            .is_some_and(|mode| !mode.is_string())
    {
        return Err(Error::Unavailable);
    }
    let mut rows = Vec::new();
    if let Some(allowances) = body["allowances"].as_array() {
        for (bucket, label) in [("auto", "Standard"), ("flex", "Select")] {
            let mut entries = allowances.iter().filter(|entry| {
                entry["bucketId"] == bucket && entry["cadence"] == "billing_period"
            });
            if let Some(entry) = entries.next()
                && entries.next().is_none()
                && entry["state"] == "resolved"
                && let (Some(used), Some(limit)) = (
                    entry["credits"]["used"].as_f64(),
                    entry["credits"]["limit"].as_f64(),
                )
                && let Ok(end) = notion_expiry(entry)
                && let Ok(window) = quota(label, used, limit, end, "credits")
            {
                rows.push(window);
            }
        }
    }
    if !rows.is_empty() || status == "not_applicable" {
        return Ok(rows);
    }
    let rolling_end = body
        .get("resetsInSeconds")
        .map(|delay| {
            delay
                .as_f64()
                .and_then(|delay| milliseconds(delay * 1000.0))
                .and_then(TimeDelta::try_milliseconds)
                .and_then(|delay| now.checked_add_signed(delay))
                .ok_or(Error::Invalid)
        })
        .transpose()?;
    for (key, label) in [("window", "Rolling"), ("billingPeriodWindow", "Monthly")] {
        let Some(row) = body.get(key) else {
            continue;
        };
        let rolling = key == "window";
        if row["creditType"] != "basic_ai_credits"
            || row["scope"] != "per_user"
            || (rolling
                && (row["window"] != "6h"
                    || row.get("cadence").is_some()
                    || row.get("periodEndMs").is_some()))
            || (!rolling && (row["cadence"] != "billing_period" || row.get("window").is_some()))
        {
            return Err(Error::Invalid);
        }
        let end = if rolling {
            rolling_end
        } else {
            notion_expiry(row)?
        };
        rows.push(quota(
            label,
            row["used"].as_f64().ok_or(Error::Invalid)?,
            row["limit"].as_f64().ok_or(Error::Invalid)?,
            end,
            "credits",
        )?);
    }
    Ok(rows)
}
