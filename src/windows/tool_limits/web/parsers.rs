mod cursor;
mod deepseek;
mod kimi;
mod mimo;
mod ollama_html;
mod openai;
mod opencode;
mod workbuddy;

pub(super) use cursor::Cursor;
pub(super) use deepseek::deepseek;
pub(super) use kimi::kimi;
pub(super) use mimo::{mimo_body, mimo_console};
pub(super) use ollama_html::{ollama, ollama_name, ollama_plan};
pub(super) use openai::openai_credits;
pub(super) use opencode::{opencode_balance, opencode_go};
pub(super) use workbuddy::{workbuddy, workbuddy_enterprise};

use crate::windows::limit_readings::Foot;
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{Error, workspace_id};
use crate::windows::limit_readings::Credits;
use crate::windows::tool_limits::readings::{
    Amount, Reading, epoch_seconds_or_millis, field, meter, money, number, person, plan_name,
    shown, spent, usd,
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

fn dollars(used: f64, limit: f64) -> Foot {
    let currency = "USD".to_owned();
    Foot::Money {
        used,
        limit,
        currency,
    }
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
    row.foot = Some(match units {
        "USD" => dollars(used, limit),
        "cents" => dollars(used / 100.0, limit / 100.0),
        "tokens" => Foot::Tokens { used, limit },
        _ => Foot::Count { used, limit },
    });
    let (used, limit) = (shown(used), shown(limit));
    row.detail = Some(format!("{used} of {limit} {units} used"));
    row.spend_detail = matches!(units, "USD" | "cents");
    Ok(row)
}

/// The plan's name from its short name in the subscription.
pub(super) fn devin_plan(body: &Value) -> Option<String> {
    let names = [
        "/plan_name",
        "/planName",
        "/slug",
        "/plan_slug",
        "/plan/slug",
        "/plan/name",
        "/subscription/slug",
        "/subscription/name",
    ];
    let mut names = names.iter().filter_map(|path| body.pointer(path)?.as_str());
    let name = names.find(|name| !name.trim().is_empty());
    // This one can name a person, so only a plan's own name counts.
    let known = |name: &&str| {
        let name = name.trim().to_ascii_lowercase();
        let plans = "free trial core pro pro-trial team teams-v2 enterprise";
        plans.split(' ').any(|plan| plan == name)
    };
    let name = name.or_else(|| body["name"].as_str().filter(known))?.trim();
    if name.eq_ignore_ascii_case("teams-v2") {
        return Some("Teams".into());
    }
    plan_name(name)
}

/// `organization` is known by its ID, not by its name.
pub(super) fn devin(body: &Value, organization: Option<&str>) -> Result<Vec<Reading>, Error> {
    let scope_matches = |row: &Value| {
        ["org_id", "organization_id", "organizationId"]
            .into_iter()
            .all(|key| row[key].is_null() || organization.is_none_or(|id| row[key] == id))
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
        let number = number(value).filter(|n| *n >= 0.0)?.min(100.0);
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

const GEMINI_LIMITS: [&str; 4] = ["viewer", "if_can_see_usage_limits", "rpcs", "getUsageInfo"];

/// The windows and the plan.
type Gemini = (Vec<Reading>, Option<String>);

/// Whether Google refused what is at this path, and nothing else below it.
fn gemini_denied(part: &Value, at: &[&str]) -> bool {
    let errors = part["errors"].as_array().into_iter().flatten();
    let mut refused = errors.filter_map(|error| {
        let path = error["path"].as_array()?;
        let own = path.len() >= at.len() && path.iter().zip(at).all(|(a, b)| a == b);
        // Its codes for a request without permission or without a sign-in.
        let code = error["extensions"]["status"]["code"].as_i64();
        let whole = path.len() == at.len() || *path == GEMINI_LIMITS;
        own.then_some(whole && matches!(code, Some(7 | 16)))
    });
    refused.next() == Some(true) && refused.all(|refused| refused)
}

/// The windows and the plan of one Google account in the session. `None` when it can't see
/// the limits of the Gemini app, so that another one can be asked.
pub(super) fn gemini(reply: &[u8]) -> Result<Option<Gemini>, Error> {
    let text = std::str::from_utf8(reply)
        .map_err(|_| Error::Invalid)?
        .trim();
    // An ended session gets the sign-in page.
    if text.starts_with('<') {
        return Err(Error::Unauthorized);
    }
    let text = text.strip_prefix(")]}'").unwrap_or(text);
    let parts: Vec<Value> = serde_json::from_str(text).map_err(|_| Error::Invalid)?;
    let parts = parts
        .iter()
        .filter(|part| part["data"].get("viewer").is_some());
    // An older reply has the usage beside the condition, not in it.
    let found = parts.clone().find_map(|part| {
        let mut places = [&GEMINI_LIMITS[..], &["viewer", "rpcs", "getUsageInfo"]].into_iter();
        places.find_map(|at| {
            let usage = at
                .iter()
                .try_fold(&part["data"], |value, key| value.get(key))?;
            Some((part, at, usage))
        })
    });
    let Some((part, at, usage)) = found else {
        let hidden =
            |part: &Value| part["data"]["viewer"].get(GEMINI_LIMITS[1]) == Some(&Value::Null);
        if parts
            .clone()
            .any(|part| hidden(part) && gemini_denied(part, &GEMINI_LIMITS[..2]))
        {
            return Ok(None);
        }
        let first = parts.clone().next().ok_or(Error::Invalid)?;
        let signed_out = first["data"]["viewer"].is_null();
        return Err(if signed_out {
            Error::Unauthorized
        } else {
            Error::Invalid
        });
    };
    if usage.is_null() && gemini_denied(part, at) {
        return Ok(None);
    }
    let pools = usage["pools"].as_array().ok_or(Error::Invalid)?;
    let kinds = [("GXU_FIVE_HOURLY", "5-hour"), ("GXU_WEEKLY", "Weekly")];
    let rows = kinds.into_iter().filter_map(|(kind, label)| {
        let pool = pools.iter().find(|pool| pool["poolType"] == kind)?;
        // This is a share of the window, not a percentage.
        let used = pool["percentageUsed"]
            .as_f64()
            .filter(|used| *used >= 0.0)?;
        let reset = time(&pool["gxu"]["windowRefreshesAt"]);
        Some(meter(label, Amount::Used((used * 100.0).min(100.0)), reset))
    });
    let plan = (usage["subscriptionTier"] == "TIER1").then(|| "Pro".into());
    Ok(Some((rows.collect(), plan)))
}

pub(super) fn grok_credits(body: &Value, user_id: &str) -> Result<Vec<Reading>, Error> {
    let config = Some(&body["config"]).filter(|config| config.is_object());
    let nested = config.is_some();
    let config = config.unwrap_or(body);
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
    // An amount stands alone or in `val`, which is left out when it is zero.
    let amount = |value: &Value| match value.as_object() {
        Some(fields) if fields.is_empty() => Some(0.0),
        Some(fields) => number(fields.get("val")?),
        None => number(value),
    };
    let percent = field(config, &["creditUsagePercent", "credit_usage_percent"]);
    let (used, start, end, kind) = if let Some(used) = amount(percent) {
        let period = field(config, &["currentPeriod", "current_period"]);
        (
            Some(used),
            field(period, &["start", "billingPeriodStart"]),
            field(period, &["end", "billingPeriodEnd"]),
            field(period, &["type", "period_type", "periodType"]).as_str(),
        )
    } else {
        let [usage, cycle] = [&config["usage"], &config["billingCycle"]];
        let used = [
            &config["used"],
            &config["totalUsed"],
            &usage["totalUsed"],
            &usage["includedUsed"],
        ];
        let used = used.into_iter().find(|used| !used.is_null());
        let cap = amount(&config["monthlyLimit"]).filter(|cap| *cap > 0.0);
        let date = |name| Some(&config[name]).filter(|date| !date.is_null());
        (
            used.and_then(amount)
                .zip(cap)
                .map(|(used, cap)| used / cap * 100.0),
            date("billingPeriodStart").unwrap_or(&cycle["billingPeriodStart"]),
            date("billingPeriodEnd").unwrap_or(&cycle["billingPeriodEnd"]),
            None,
        )
    };
    let mut rows = Vec::new();
    if let Some(used) = used {
        let (start, end) = (time(start), time(end));
        let minutes = start.zip(end).and_then(|(start, end)| {
            let minutes = (end - start).num_minutes();
            (minutes > 0).then_some(minutes)
        });
        let kind = kind.unwrap_or_default().to_ascii_uppercase();
        let days = minutes.map(|minutes| (minutes as f64 / 1_440.0).round() as i64);
        let label = match days {
            _ if kind.contains("WEEK") => "Weekly",
            _ if kind.contains("MONTH") => "Monthly",
            Some(4..=12) => "Weekly",
            None | Some(20..=45) => "Monthly",
            _ => "Billing period",
        };
        let mut row = meter(
            label,
            Amount::Used(used.clamp(0.0, 100.0)),
            end.filter(|end| start.is_none_or(|start| *end > start)),
        );
        row.minutes = minutes.map(|value| value as f64);
        if config["isUnifiedBillingUser"] == true {
            row.detail = Some("Shared credits".into());
        }
        rows.push(row);
    }
    if let Some(prepaid) = amount(&config["prepaidBalance"]).filter(|cents| *cents >= 0.0) {
        rows.push(usd("Prepaid credits", prepaid / 100.0));
    }
    if rows.is_empty() && !nested {
        return Err(Error::Unavailable);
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
    let [used, limit, remaining] = [used, limit, remaining].map(shown);
    row.detail = Some(format!(
        "{used} of {limit} credits used · {remaining} remaining"
    ));
    Ok(vec![row])
}

pub(super) fn zed_plan(body: &Value) -> Option<String> {
    let name = body["plan"].as_str()?.trim();
    plan_name(name.strip_prefix("token_based_").unwrap_or(name))
}

pub(super) fn hark_plan(body: &Value) -> Option<String> {
    let plan = &body["plan"];
    let name = match plan["id"].as_str() {
        Some("free") => "Hark Pro",
        Some("pro") => "Hark Pro 2",
        Some("scale") => "Hark Pro 3",
        Some("pro4") => "Hark Pro 4",
        _ => plan["name"].as_str()?,
    };
    plan_name(name)
}

/// The plan, and what it gives a month when its other limits are the known ones.
pub(super) fn command_code_plan(body: &Value, rows: &mut [Reading]) -> Option<String> {
    let data = &body["data"];
    let end = time(field(data, &["currentPeriodEnd", "current_period_end"]));
    let month = rows.iter().position(|row| row.label == "Monthly credits");
    if let Some(month) = month {
        rows[month].resets_at = end;
    }
    let id = field(data, &["planId", "plan_id"]).as_str()?;
    let (name, allowance, caps) = match id.trim().to_ascii_lowercase().as_str() {
        "individual-go" => ("Go", 10.0, [3.0, 6.0]),
        "individual-goat" => ("GOAT", 70.0, [14.0, 35.0]),
        "individual-pro" => ("Pro", 80.0, [16.0, 40.0]),
        "individual-max" => ("Max 10x", 150.0, [45.0, 90.0]),
        "individual-ultra" => ("Max 20x", 300.0, [90.0, 180.0]),
        _ => return None,
    };
    let limits = rows.iter().filter_map(|row| match row.foot {
        Some(Foot::Money { limit, .. }) => Some(limit),
        _ => None,
    });
    let known = limits.eq(caps);
    if let Some(row) = month.map(|month| &mut rows[month])
        && let Amount::Balance { total, .. } = &row.amount
        && let Some(left) = total.parse::<f64>().ok().filter(|left| *left <= allowance)
        && known
    {
        let used = allowance - left.max(0.0);
        row.amount = Amount::Used(used / allowance * 100.0);
        row.foot = Some(dollars(used, allowance));
    }
    Some(name.into())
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
        row.spending_detail(format!("${:.2} of ${:.2} used", spent / 100.0, cap / 100.0));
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
        if let Some(cap) = number(field(raw, &["cap", "limit"])) {
            // Nothing used yet can be left out.
            let used = number(&raw["used"]).unwrap_or(0.0).max(0.0);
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
        let mut row = usd("Purchased credits", purchased);
        row.note_only = true;
        rows.push(row);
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
    let mut row = if limit > 0.0 {
        meter(
            "Credits",
            Amount::Used(used.min(limit) / limit * 100.0),
            None,
        )
    } else {
        meter("Credits remaining", Amount::QuotaUnits("0".into()), None)
    };
    let credits = trae_credits(used, limit);
    let [used, limit, left] = [credits.used, credits.limit, credits.left].map(shown);
    row.detail = Some(format!("{used} of {limit} credits used · {left} remaining"));
    row.credits = Some(credits);
    Ok(vec![row])
}

fn trae_credits(used: f64, limit: f64) -> Credits {
    Credits {
        used,
        limit,
        left: (limit - used).max(0.0),
    }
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
    let mut row = quota("Credits", used, total, None, "credits")?;
    row.credits = Some(trae_credits(used, total));
    Ok(vec![row])
}

fn used_from_remaining(value: &Value) -> Option<f64> {
    number(value)
        .filter(|left| (0.0..=1.0).contains(left))
        .map(|left| (1.0 - left) * 100.0)
}

pub(super) fn stepfun(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["status"].as_u64() != Some(1) {
        // It can refuse a session in an answer that is fine otherwise.
        let said = |field: &str| {
            let text = body[field].as_str().unwrap_or_default().to_lowercase();
            let about = |word| text.contains(word);
            ["auth", "token", "login", "登录"].into_iter().any(about)
        };
        let refused = body["status"] == 0 && (said("message") || said("desc"));
        return Err(if refused {
            Error::Unauthorized
        } else {
            Error::Unavailable
        });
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

/// The person, and the plan of the workspace.
pub(super) fn notion_workspace(
    body: &Value,
    expected: Uuid,
) -> Result<(Uuid, Option<String>), Error> {
    let mut plan = None;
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
        let tier = value["subscription_tier"].as_str().unwrap_or_default();
        let tier = tier.to_ascii_lowercase();
        plan = plan_name(&tier).filter(|_| matches!(tier.as_str(), "business" | "enterprise"));
    }
    Ok((user, plan))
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

#[cfg(test)]
mod plan_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_answer_about_the_limits_names_the_plan() {
        let named = |plan: Option<String>| plan.unwrap_or_default();
        let hark = |plan: Value| named(hark_plan(&json!({ "plan": plan })));
        assert_eq!(hark(json!({"id": "scale", "name": "Scale"})), "Hark Pro 3");
        assert_eq!(hark(json!({"id": "new", "name": "Hark Max"})), "Hark Max");
        let zed = |plan: &str| named(zed_plan(&json!({ "plan": plan })));
        assert_eq!(zed("token_based_zed_pro"), "Zed Pro");
        assert_eq!(zed("someone@example.com"), "");
        let code = |id: &str, cap: f64| {
            let window = |cap: f64| json!({"used": 1, "cap": cap});
            let (hour, week) = (window(45.0), window(cap));
            let credits = json!({
                "monthlyCredits": 120,
                "windowLimits": {"fiveHour": hour, "weekly": week},
            });
            let mut rows = command_code(&json!({ "credits": credits })).unwrap();
            let end = "2030-01-01T00:00:00Z";
            let data = json!({"data": {"planId": id, "currentPeriodEnd": end}});
            let plan = named(command_code_plan(&data, &mut rows));
            assert_eq!(rows[2].resets_at, Some(end.parse().unwrap()));
            (plan, rows.remove(2).amount == Amount::Used(20.0))
        };
        assert_eq!(code("individual-max", 90.0), ("Max 10x".into(), true));
        // Another cap than the published one means that the plan changed.
        assert_eq!(code("individual-max", 95.0), ("Max 10x".into(), false));
        assert_eq!(code("something-new", 90.0), ("".into(), false));
        let head = "<p id=\"header-email\" class=\"x\"> Ada@Example.com </p>";
        assert_eq!(named(ollama_name(head)), "ada@example.com");
        let page = |html: &str| named(ollama_plan(html));
        let badge = "<span>Included usage</span >\n <span class=\"badge\">pro</span>";
        assert_eq!(page(badge), "Pro");
        assert_eq!(page("<h2>Usage credits <span>max</span></h2>"), "Max");
        assert_eq!(page("<p>Included usage resets soon</p>"), "");
    }

    #[test]
    fn a_workspace_of_notion_names_its_plan() {
        let id = |last: u8| format!("00000000-0000-4000-8000-0000000000{last:02}");
        let (user, space) = (id(1), id(2));
        let plan = |tier: &str| {
            let body = json!({&user: {
                "notion_user": {&user: {"value": {"id": user}}},
                "space": {&space: {"value": {"id": space, "subscription_tier": tier}}},
            }});
            notion_workspace(&body, space.parse().unwrap()).unwrap().1
        };
        assert_eq!(plan("Business").as_deref(), Some("Business"));
        assert_eq!(plan("free"), None);
    }
}
