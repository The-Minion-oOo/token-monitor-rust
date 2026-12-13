use super::{Amount, Error, Reading, meter, number};
use chrono::{DateTime, Utc};
use serde_json::Value;

const MINUTES_PER_DAY: f64 = 24.0 * 60.0;
const WEEK: f64 = 7.0 * MINUTES_PER_DAY;
const FIVE_HOURS: f64 = 300.0;
const MONTH: f64 = 30.0 * MINUTES_PER_DAY;

fn numeric(row: &Value, fields: &[&str]) -> Option<f64> {
    fields.iter().find_map(|&field| number(&row[field]))
}

fn get<'a>(row: &'a Value, fields: &[&str]) -> &'a Value {
    fields
        .iter()
        .find_map(|&field| {
            row.get(field)
                .filter(|value| !value.is_null() && *value != "")
        })
        .unwrap_or(&Value::Null)
}

fn object_or_self<'a>(row: &'a Value, fields: &[&str]) -> &'a Value {
    fields
        .iter()
        .filter_map(|&field| row.get(field))
        .find(|value| value.is_object())
        .unwrap_or(row)
}

fn reset(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(text) = value.as_str() {
        return DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|time| time.with_timezone(&Utc));
    }
    let timestamp = value.as_f64()?;
    let milliseconds = if timestamp < 20_000_000_000.0 {
        timestamp * 1000.0
    } else {
        timestamp
    };
    (milliseconds > 0.0)
        .then(|| DateTime::from_timestamp_millis(milliseconds as i64))
        .flatten()
}

fn check_code(body: &Value) -> Result<(), Error> {
    match number(&body["code"]) {
        Some(401.0 | 403.0) => Err(Error::Unauthorized),
        Some(429.0) => Err(Error::Throttled),
        _ => Ok(()),
    }
}

#[derive(Clone, Copy)]
struct Window {
    percentage: f64,
    minutes: Option<f64>,
    reset: Option<DateTime<Utc>>,
}

impl Window {
    fn new(percentage: f64, minutes: Option<f64>, resets: &Value) -> Self {
        Self {
            percentage: percentage.clamp(0.0, 100.0),
            minutes,
            reset: reset(resets),
        }
    }

    fn meter(self, label: &str) -> Reading {
        let mut row = meter(label, Amount::Used(self.percentage), self.reset);
        row.minutes = self.minutes;
        row
    }

    fn label(self) -> &'static str {
        match self.minutes {
            Some(FIVE_HOURS) => "5-hour",
            Some(WEEK) => "Weekly",
            Some(MONTH) => "Monthly",
            _ => "Quota window",
        }
    }
}

pub(super) fn cline(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["success"] != true {
        return Err(Error::Unavailable);
    }
    let limits = body["data"]["limits"].as_array().ok_or(Error::Invalid)?;
    let windows = [
        ("five_hour", "5-hour", Some(FIVE_HOURS)),
        ("weekly", "Weekly", Some(WEEK)),
        ("monthly", "Monthly", None),
    ];
    let absent = |value: &Value| {
        value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
    };
    let mut latest = [None; 3];
    for limit in limits {
        if !limit.is_object() {
            return Err(Error::Invalid);
        }
        let kind = match &limit["type"] {
            Value::String(kind) => kind.trim(),
            Value::Null => continue,
            _ => return Err(Error::Invalid),
        };
        let Some(index) = windows
            .iter()
            .position(|(name, _, _)| kind.eq_ignore_ascii_case(name))
        else {
            continue;
        };
        let percentage = get(limit, &["percentUsed", "percent_used"]);
        if absent(percentage) {
            continue;
        }
        let percentage = percentage
            .as_f64()
            .or_else(|| percentage.as_str()?.trim().parse().ok())
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or(Error::Invalid)?;
        let resets = get(limit, &["resetsAt", "resets_at"]);
        let window = Window::new(percentage, windows[index].2, resets);
        if !absent(resets) && window.reset.is_none() {
            return Err(Error::Invalid);
        }
        latest[index] = Some(window);
    }
    Ok(latest
        .into_iter()
        .zip(windows)
        .filter_map(|(window, (_, label, _))| window.map(|window| window.meter(label)))
        .collect())
}

fn kimi_percent(row: &Value) -> Option<f64> {
    let limit = numeric(
        row,
        &[
            "limit",
            "limitValue",
            "limit_value",
            "total",
            "totalValue",
            "total_value",
            "quota",
            "quotaValue",
            "quota_value",
            "max",
            "maxValue",
            "max_value",
        ],
    )
    .filter(|limit| *limit > 0.0);
    if let Some(limit) = limit {
        let used = numeric(
            row,
            &[
                "used",
                "usedValue",
                "used_value",
                "usedAmount",
                "used_amount",
                "currentValue",
                "current_value",
                "consumed",
                "consumedValue",
                "consumed_value",
            ],
        )
        .filter(|used| *used >= 0.0)
        .or_else(|| {
            numeric(row, &["remaining", "remainingValue", "remaining_value"])
                .filter(|remaining| (0.0..=limit).contains(remaining))
                .map(|remaining| limit - remaining)
        });
        if let Some(used) = used {
            return Some((used / limit) * 100.0);
        }
    }
    numeric(
        row,
        &[
            "percent",
            "percentage",
            "usedPercent",
            "used_percent",
            "usagePercentage",
            "usage_percentage",
        ],
    )
    .filter(|percent| *percent >= 0.0)
}

const KIMI_RESETS: &[&str] = &["resetTime", "reset_time", "resetAt", "reset_at"];

fn kimi_duration(window: &Value) -> Option<f64> {
    let duration = numeric(
        window,
        &[
            "duration",
            "windowDuration",
            "window_duration",
            "size",
            "value",
            "length",
        ],
    )
    .filter(|duration| *duration > 0.0)?;
    let unit = get(
        window,
        &["timeUnit", "time_unit", "unit", "windowUnit", "window_unit"],
    )
    .as_str()?
    .to_ascii_lowercase();
    let factor = [
        ("min", 1.0),
        ("hour", 60.0),
        ("day", MINUTES_PER_DAY),
        ("week", WEEK),
        ("month", MONTH),
    ]
    .into_iter()
    .find(|(name, _)| unit.contains(name))?
    .1;
    let result = duration * factor;
    result.is_finite().then_some(result)
}

fn kimi_entry(raw: &Value) -> Option<Window> {
    let detail = object_or_self(raw, &["detail", "usage", "quota"]);
    let window = object_or_self(
        raw,
        &[
            "window",
            "period",
            "rateLimit",
            "rate_limit",
            "timeWindow",
            "time_window",
        ],
    );
    let declared = get(detail, KIMI_RESETS);
    let resets = if declared.is_null() {
        get(window, KIMI_RESETS)
    } else {
        declared
    };
    Some(Window::new(
        kimi_percent(detail)?,
        kimi_duration(window),
        resets,
    ))
}

fn raw_ratio(row: &Value) -> Option<f64> {
    numeric(row, &["used_ratio", "usedRatio"])
        .filter(|ratio| *ratio >= 0.0)
        .map(|ratio| ratio * 100.0)
        .filter(|n| n.is_finite())
}

pub(super) fn kimi(raw: &Value) -> Result<Vec<Reading>, Error> {
    check_code(raw)?;
    let body = object_or_self(raw, &["data"]);
    check_code(body)?;
    let mut session = None;
    let mut weekly = None;
    let mut other = Vec::new();
    let usage = &body["usage"];
    if let Some(percentage) = kimi_percent(usage) {
        let label = get(usage, &["name", "label", "title"])
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let minutes = kimi_duration(usage).or(match label.as_str() {
            "5-hour" | "5 hour" | "5 hours" | "5小时" | "5時間" | "5시간" => Some(FIVE_HOURS),
            "" | "feature_coding" | "weekly" => Some(WEEK),
            "monthly" => Some(MONTH),
            _ => None,
        });
        let entry = Window::new(percentage, minutes, get(usage, KIMI_RESETS));
        match minutes {
            Some(FIVE_HOURS) => session = Some(entry),
            Some(WEEK) => weekly = Some(entry),
            _ => other.push(entry),
        }
    }
    let limits = [
        "limits",
        "limitInfos",
        "limit_infos",
        "rateLimits",
        "rate_limits",
        "windows",
    ]
    .iter()
    .find_map(|name| body[*name].as_array());
    for entry in limits.into_iter().flatten().filter_map(kimi_entry) {
        match entry.minutes {
            Some(FIVE_HOURS) => {
                session.get_or_insert(entry);
            }
            Some(WEEK) => {
                weekly.get_or_insert(entry);
            }
            _ => other.push(entry),
        }
    }
    let pools = &body["usages"];
    if session.is_none()
        && let Some(used) = raw_ratio(&pools["limit_5h"])
    {
        session = Some(Window::new(
            used,
            Some(FIVE_HOURS),
            get(&pools["limit_5h"], KIMI_RESETS),
        ));
    }
    let mut rows = Vec::new();
    if let Some(session) = session {
        rows.push(session.meter("5-hour"));
    }
    if let Some(weekly) = weekly {
        rows.push(weekly.meter("Weekly"));
    }
    if let Some(used) = raw_ratio(&pools["limit_month_total"]) {
        other.retain(|entry| entry.minutes != Some(MONTH));
        let mut monthly =
            Window::new(used, None, get(&pools["limit_month_total"], KIMI_RESETS)).meter("Monthly");
        if let Some(code) = raw_ratio(&pools["limit_month_code"]) {
            let code = code.min(used);
            monthly.detail = Some(format!(
                "Kimi {}% · Code {}%",
                round_pct(used - code),
                round_pct(code)
            ));
        }
        rows.push(monthly);
    }
    rows.extend(other.into_iter().map(|entry| entry.meter(entry.label())));
    Ok(rows)
}

fn round_pct(value: f64) -> f64 {
    if value <= f64::MAX / 100.0 {
        (value * 100.0).round() / 100.0
    } else {
        value
    }
}

fn glm_percent(row: &Value) -> Option<f64> {
    let total = number(&row["usage"]).filter(|count| *count > 0.0);
    if let Some(total) = total {
        let used = numeric(row, &["currentValue", "current_value"]).filter(|used| *used >= 0.0);
        let implied = number(&row["remaining"])
            .filter(|remaining| (0.0..=total).contains(remaining))
            .map(|remaining| total - remaining);
        if let Some(used) = used.into_iter().chain(implied).reduce(f64::max) {
            return Some(used.clamp(0.0, total) / total * 100.0);
        }
    }
    numeric(row, &["percentage", "usedPercent", "used_percent"]).filter(|percent| *percent >= 0.0)
}

fn glm_window(row: &Value) -> Option<Window> {
    let factor = match number(&row["unit"]) {
        Some(5.0) => Some(1.0),
        Some(3.0) => Some(60.0),
        Some(1.0) => Some(MINUTES_PER_DAY),
        Some(6.0) => Some(WEEK),
        _ => None,
    };
    let minutes = factor
        .zip(number(&row["number"]))
        .map(|(a, b)| a * b)
        .filter(|minutes| minutes.is_finite() && *minutes > 0.0);
    Some(Window::new(
        glm_percent(row)?,
        minutes,
        get(row, &["nextResetTime", "next_reset_time"]),
    ))
}

pub(super) fn glm(body: &Value) -> Result<Vec<Reading>, Error> {
    check_code(body)?;
    let limits = body["data"]["limits"]
        .as_array()
        .ok_or(Error::Unavailable)?;
    let mut token = Vec::new();
    let mut mcp = None;
    for limit in limits {
        let kind = get(limit, &["type", "limit_type"])
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase();
        let Some(window) = glm_window(limit) else {
            continue;
        };
        match kind.as_str() {
            "TOKENS_LIMIT" | "CREDIT_LIMIT" => token.push(window),
            "TIME_LIMIT" => {
                let mut m = Window {
                    minutes: None,
                    ..window
                }
                .meter("MCP");
                m.detail = Some("Monthly tool allowance".into());
                mcp = Some(m);
            }
            _ => (),
        }
    }
    token.sort_by(|left, right| {
        left.minutes
            .unwrap_or(f64::MAX)
            .total_cmp(&right.minutes.unwrap_or(f64::MAX))
            .then_with(|| right.percentage.total_cmp(&left.percentage))
    });
    token.dedup_by(|left, right| left.minutes.is_some() && left.minutes == right.minutes);
    let mut rows: Vec<_> = token
        .into_iter()
        .map(|window| window.meter(window.label()))
        .collect();
    rows.extend(mcp);
    Ok(rows)
}
