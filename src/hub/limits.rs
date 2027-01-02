//! The quota every device reads, and the one reading of each account that this Hub shows for
//! all of them. Only known fields are kept, and the choices follow the desktop app's Hub.

use super::devices::DEFAULT_STALE_MS;
use super::shared_settings::{PROVIDERS, account_label, has_address, trim, word};
use super::{LOCAL_DEVICE_ID, Published};
use chrono::{DateTime, NaiveDate, NaiveTime, SecondsFormat, TimeDelta, Utc};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

const REFRESH_MS: f64 = 300_000.0;
const MAX_ROWS: usize = 400;
const MAX_WINDOWS: usize = 64;
const MAX_KEY: usize = 256;
const MAX_ALIASES: usize = 8;
const KINDS: [&str; 4] = ["session", "daily", "weekly", "billing"];
const SOURCES: &[&str] = &["oauth", "cli", "web", "rpc", "local", "api"];
const STATUSES: &[&str] = &[
    "ok",
    "disabled",
    "notConfigured",
    "unauthorized",
    "rateLimited",
    "sourceRateLimited",
    "unavailable",
    "error",
];
/// Their account keys name an account on every device. The others name a credential on one.
const PORTABLE: &[&str] = &[
    "claude",
    "codex",
    "opencode",
    "hermes",
    "cursor",
    "cline",
    "factory",
    "mimo",
    "zaiteam",
    "deepseek",
    "openrouter",
    "volcengine",
    "alibaba",
    "notion",
    "manus",
    "hark",
    "opendesign",
    "vercel",
    "thirdparty",
];
/// A credential for these is saved in one app, so another on the same device can't revoke it.
const SAVED_IN_ONE_APP: &[&str] = &["copilot", "deepseek", "factory", "minimax"];
/// What an earlier desktop app sent for a WorkBuddy app without a known account.
const WORKBUDDY_PLACEHOLDERS: [&str; 2] = [
    "sha256:6ff2121c4f5c0196427ef836a66871994d1208557ff71d282c5ada1964378185",
    "sha256:89611f6e433217c45827d1bc99bcabe93a3dc58ff826efd996601ca74349348b",
];
/// The key that an earlier desktop app gave the first Qoder account of any device.
const QODER_FIRST_SLOT: &str =
    "sha256:c325fbf2f2b9a182e7edbdf6f2163efde2b6b8c460a7c93bcc607c8cf31a5b52";

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or_default()
}

/// The first of these fields that has a value.
fn first<'a>(input: &'a Value, keys: &[&str]) -> &'a Value {
    let mut values = keys.iter().map(|&key| &input[key]);
    values
        .find(|value| !value.is_null())
        .unwrap_or(&Value::Null)
}

/// The first of these fields with some text.
fn first_text<'a>(input: &'a Value, keys: &[&str]) -> &'a str {
    let mut values = keys.iter().map(|key| trim(text(input, key)));
    values.find(|value| !value.is_empty()).unwrap_or_default()
}

fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.replace(['%', ',', '$'], "").trim().parse().ok(),
        _ => None,
    };
    number.filter(|number| number.is_finite())
}

/// A whole number is written without a fraction, as in JavaScript.
fn written(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9.0e15 {
        return (number as i64).into();
    }
    json!(number)
}

fn number_of(input: &Value, keys: &[&str]) -> Value {
    number(first(input, keys)).map_or(Value::Null, written)
}

fn count_of(input: &Value, keys: &[&str]) -> Value {
    let count = number(first(input, keys));
    count.map_or(Value::Null, |count| written(count.max(0.0).trunc()))
}

/// A time as a number of seconds or milliseconds, a date, or RFC 3339.
pub(crate) fn instant(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(number) = value.as_f64() {
        let milliseconds = if number < 2.0e10 {
            number * 1000.0
        } else {
            number
        };
        return DateTime::from_timestamp_millis(milliseconds as i64);
    }
    let text = value.as_str()?.trim();
    let day = || text.parse::<NaiveDate>().ok();
    DateTime::parse_from_rfc3339(text)
        .map(|at| at.with_timezone(&Utc))
        .ok()
        .or_else(|| Some(day()?.and_time(NaiveTime::MIN).and_utc()))
}

fn time(at: Option<DateTime<Utc>>) -> Value {
    at.map_or(Value::Null, |at| {
        at.to_rfc3339_opts(SecondsFormat::Millis, true).into()
    })
}

fn stamp(value: &Value) -> Value {
    time(instant(value))
}

fn milliseconds(value: &Value) -> i64 {
    instant(value).map_or(0, |at| at.timestamp_millis())
}

/// One of the known words, or nothing.
fn known(value: &Value, words: &[&'static str]) -> Option<&'static str> {
    let value = value.as_str()?.trim();
    let mut words = words.iter();
    words.find(|word| value.eq_ignore_ascii_case(word)).copied()
}

/// Text on one line, no longer than this.
fn line(value: &str, limit: usize) -> String {
    let words = value.split(|ch: char| ch.is_control() || ch.is_whitespace());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ").chars().take(limit).collect()
}

fn currency(value: &str) -> Value {
    let code: String = line(value, 8).to_uppercase();
    if code.is_empty() {
        Value::Null
    } else {
        code.into()
    }
}

fn label(value: &Value) -> String {
    let label = value.as_str().and_then(account_label);
    label.unwrap_or_default()
}

fn person(value: &str) -> String {
    let raw: String = trim(value).nfc().collect();
    let link = raw.nfkc().collect::<String>().contains("://");
    if raw.chars().count() > 512 || link || has_address(&raw) {
        return String::new();
    }
    let clean: String = raw
        .chars()
        .filter(|&ch| ch.is_whitespace() || "._-".contains(ch) || word(ch))
        .collect();
    let clean = line(&clean, usize::MAX);
    if clean.chars().count() > 64 {
        return String::new();
    }
    clean
}

fn email(value: &str) -> String {
    let address = value.trim().to_lowercase();
    let whole = address.len() <= 254 && !address.contains(char::is_whitespace);
    let parts = address.split_once('@').filter(|_| whole);
    let valid = parts.is_some_and(|(name, domain)| {
        let dot = domain.trim_start_matches('.').rsplit_once('.');
        !name.is_empty() && !domain.contains('@') && dot.is_some_and(|(_, last)| !last.is_empty())
    });
    if valid { address } else { String::new() }
}

fn account_key(value: &Value) -> &str {
    let key = value.as_str().unwrap_or_default();
    if key.len() > MAX_KEY { "" } else { key }
}

fn aliases<'a>(keys: impl IntoIterator<Item = &'a str>, own: &str) -> Vec<String> {
    let keys = keys.into_iter().map(str::trim);
    let keys: BTreeSet<_> = keys
        .filter(|key| !key.is_empty() && *key != own.trim() && key.len() <= 128)
        .collect();
    keys.into_iter().take(MAX_ALIASES).map(Into::into).collect()
}

fn window(input: &Value) -> Option<Value> {
    let kind = first_text(input, &["kind", "type", "name", "window", "windowKind"]);
    let kind = kind.replace(['_', '-', ' '], "").to_ascii_lowercase();
    let kind = match kind.as_str() {
        "billingcycle" | "monthly" => "billing",
        kind => KINDS.into_iter().find(|known| *known == kind)?,
    };
    let [used, limit, remaining] =
        ["used", "limit", "remaining"].map(|key| number_of(input, &[key]));
    let percent = &["usedPercent", "used_percent", "utilization", "percent"];
    let share = || Some(number(&used)? / number(&limit).filter(|limit| *limit > 0.0)? * 100.0);
    let percent = number(first(input, percent)).or_else(share);
    let percent = percent.map(|percent| percent.clamp(0.0, 100.0));
    let named = first_text(input, &["label", "displayLabel", "title"]);
    let named = Some(named).filter(|named| named.chars().count() <= 32);
    let named = named.unwrap_or_default().replace(
        |ch: char| !(ch.is_ascii_alphanumeric() || ch.is_whitespace() || "+._/-".contains(ch)),
        "",
    );
    let mut window = json!({
        "kind": kind,
        "label": line(&named, 32),
        "used": used,
        "limit": limit,
        "remaining": remaining,
        "usedPercent": percent.map_or(Value::Null, written),
        "remainingPercent": percent.map_or(Value::Null, |percent| {
            written(((100.0 - percent) * 1000.0).round() / 1000.0)
        }),
        "resetsAt": stamp(first(input, &["resetsAt", "resets_at", "resetAt", "reset_at"])),
        "windowMinutes": number_of(input, &["windowMinutes", "window_minutes", "windowDurationMins"]),
        "resetDescription": line(text(input, "resetDescription"), 160),
        "detail": line(
            first(input, &["detail", "detailText", "detail_text"]).as_str().unwrap_or_default(),
            96,
        ),
        "currency": currency(text(input, "currency")),
        "showMeter": input["showMeter"] != false && input["meter"] != false,
    });
    let limit_id = first(input, &["limitId", "limit_id"]).as_str();
    let limit_id = limit_id.map(|id| line(id, MAX_KEY)).unwrap_or_default();
    if !limit_id.is_empty() && limit_id.chars().count() <= 128 {
        window["limitId"] = limit_id.into();
    }
    let product = text(input, "productId").trim().to_ascii_lowercase();
    let plain = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-';
    if product.starts_with(|ch: char| ch.is_ascii_lowercase())
        && product.len() <= 64
        && product.chars().all(plain)
    {
        window["productId"] = product.into();
    }
    let boundary = first(input, &["boundaryKind", "boundary_kind"]);
    for (key, value) in [
        ("metric", known(&input["metric"], &["credits", "spend"])),
        ("source", known(&input["source"], &["web", "local"])),
        (
            "boundaryKind",
            known(boundary, &["reset", "expiry", "mixed"]),
        ),
    ] {
        if let Some(value) = value {
            window[key] = value.into();
        }
    }
    if input["additional"] == true {
        window["additional"] = true.into();
    }
    Some(window)
}

fn blank(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(rows) => rows.is_empty(),
        _ => false,
    }
}

/// `None` when none of the fields says anything.
fn filled(fields: Vec<(&str, Value)>, optional: &[&str]) -> Option<Map<String, Value>> {
    fields.iter().any(|(_, value)| !blank(value)).then(|| {
        let fields = fields.into_iter();
        let kept = fields.filter(|(key, value)| !(optional.contains(key) && blank(value)));
        kept.map(|(key, value)| (key.to_owned(), value)).collect()
    })
}

fn day(input: &Value, keys: &[&str]) -> Value {
    let raw = first(input, keys).as_str().unwrap_or_default().trim();
    match instant(&raw.into()) {
        Some(at) => at.date_naive().to_string().into(),
        None if raw.chars().count() <= 32 => line(raw, 32).into(),
        None => "".into(),
    }
}

fn balance(input: &Value) -> Option<Value> {
    if !input.is_object() {
        return None;
    }
    let number = |key: &str, alias: &str| number_of(input, &[key, alias]);
    let words = |key: &str, alias: &str| -> Value {
        let value = first(input, &[key, alias]).as_str().unwrap_or_default();
        line(value, 64).into()
    };
    let status = first(input, &["planStatus", "plan_status"]);
    let status = known(status, &["active", "expired"]);
    let since = first(input, &["monthSinceTracking", "month_since_tracking"]);
    // The app takes any value for an answer. Even an empty one under the old name says something.
    let since = (!since.is_null() || input.get("month_since_tracking").is_some()).then(|| {
        !(since.is_null() || *since == false || *since == "" || since.as_f64() == Some(0.0))
    });
    let mut grants: Vec<_> = input["tranches"].as_array().map_or(Vec::new(), |grants| {
        let grants = grants.iter().take(MAX_WINDOWS).filter_map(|grant| {
            Some(json!({
                "amount": written(self::number(&grant["amount"])?),
                "currency": currency(text(grant, "currency")),
                "expiresAt": stamp(first(grant, &["expiresAt", "expires_at"])),
            }))
        });
        grants.collect()
    });
    grants.sort_by_key(|grant| instant(&grant["expiresAt"]).map_or(i64::MAX, |at| at.timestamp()));
    let amount = ["amount", "balance", "accountBalance", "account_balance"];
    let money = [
        "currency",
        "balanceCurrency",
        "balance_currency",
        "accountCurrency",
        "account_currency",
    ];
    let fields = vec![
        ("amount", number_of(input, &amount)),
        ("currency", currency(first_text(input, &money))),
        ("todaySpend", number("todaySpend", "today_spend")),
        ("weekSpend", number("weekSpend", "week_spend")),
        ("monthSpend", number("monthSpend", "month_spend")),
        ("allTimeSpend", number("allTimeSpend", "all_time_spend")),
        ("searchSpend", number("searchSpend", "search_spend")),
        ("fetchSpend", number("fetchSpend", "fetch_spend")),
        (
            "requestCount",
            count_of(input, &["requestCount", "request_count"]),
        ),
        ("quotaGroup", words("quotaGroup", "quota_group")),
        (
            "expiresAt",
            stamp(first(input, &["expiresAt", "expires_at"])),
        ),
        (
            "trackingSince",
            stamp(first(input, &["trackingSince", "tracking_since"])),
        ),
        ("monthSinceTracking", since.map_or(Value::Null, Value::from)),
        ("giftBalance", number("giftBalance", "gift_balance")),
        ("cashBalance", number("cashBalance", "cash_balance")),
        ("planUsed", number("planUsed", "plan_used")),
        ("planLimit", number("planLimit", "plan_limit")),
        ("planPercent", number("planPercent", "plan_percent")),
        ("planStatus", status.map_or(Value::Null, Value::from)),
        (
            "todayTokenTotal",
            number("todayTokenTotal", "today_token_total"),
        ),
        (
            "todayUsageDate",
            day(input, &["todayUsageDate", "today_usage_date"]),
        ),
        (
            "latestModelUsageDate",
            day(input, &["latestModelUsageDate", "latest_model_usage_date"]),
        ),
        (
            "todayUsageBasis",
            words("todayUsageBasis", "today_usage_basis"),
        ),
        (
            "snapshotDate",
            day(input, &["snapshotDate", "snapshot_date", "date"]),
        ),
        ("tranches", grants.into()),
    ];
    let mut balance = filled(fields, &["searchSpend", "fetchSpend", "tranches"])?;
    if balance["monthSinceTracking"].is_null() {
        balance.insert("monthSinceTracking".into(), false.into());
    }
    Some(balance.into())
}

fn usage_summary(input: &Value) -> Option<Value> {
    let counts = [
        ("requests", "requests"),
        ("todayTokens", "today_tokens"),
        ("weekTokens", "week_tokens"),
        ("inputTokens", "input_tokens"),
        ("outputTokens", "output_tokens"),
        ("cacheReadTokens", "cache_read_tokens"),
        ("cacheCreationTokens", "cache_creation_tokens"),
        ("totalTokens", "total_tokens"),
    ];
    let costs = [
        ("standardCost", "standard_cost"),
        ("actualCost", "actual_cost"),
        ("averageDurationMs", "average_duration_ms"),
    ];
    let periods = ["today", "week", "month", "allTime"];
    let period = known(&input["period"], &periods).unwrap_or_default();
    let mut fields = vec![("period", period.into())];
    fields.extend(counts.map(|(key, alias)| (key, count_of(input, &[key, alias]))));
    fields.extend(costs.map(|(key, alias)| {
        let cost = number(first(input, &[key, alias]));
        (key, cost.map_or(Value::Null, |cost| written(cost.max(0.0))))
    }));
    filled(fields, &[]).map(Value::Object)
}

fn reset_grant(input: &Value) -> Option<Value> {
    if !input.is_object() {
        return None;
    }
    let mut clears = Vec::new();
    for name in input["clears"].as_array().into_iter().flatten() {
        let name = line(name.as_str().unwrap_or_default(), 64);
        if !name.is_empty() && clears.len() < 16 && !clears.contains(&name) {
            clears.push(name);
        }
    }
    let flag = |keys: &[&str]| {
        first(input, keys)
            .as_bool()
            .map_or(Value::Null, Value::from)
    };
    let whole = |keys: &[&str]| count_of(input, keys);
    let fields = [
        ("id", line(text(input, "id"), 128).into()),
        ("label", line(text(input, "label"), 128).into()),
        ("resetsLeft", whole(&["resetsLeft", "resets_left"])),
        ("resetsTotal", whole(&["resetsTotal", "resets_total"])),
        ("startsAt", stamp(first(input, &["startsAt", "starts_at"]))),
        ("endsAt", stamp(first(input, &["endsAt", "ends_at"]))),
        ("clears", clears.into()),
        ("usableNow", flag(&["usableNow", "usable_now"])),
        (
            "useRequiresLimit",
            flag(&["useRequiresLimit", "use_requires_limit"]),
        ),
        ("paused", flag(&["paused"])),
    ];
    let fields = fields.into_iter().filter(|(_, value)| !blank(value));
    let fields = fields.map(|(key, value)| (key.to_owned(), value));
    Some(Value::Object(fields.collect()))
}

pub(crate) fn reset_credits(input: &Value) -> Option<Value> {
    if !input.is_object() {
        return None;
    }
    let available = [
        "availableCount",
        "available_count",
        "available",
        "remainingCount",
        "remaining_count",
    ];
    let next = [
        "nextExpiresAt",
        "next_expires_at",
        "nextExpirationAt",
        "next_expiration_at",
        "expiresAt",
        "expires_at",
    ];
    let lists = [
        "expirations",
        "expirationTimes",
        "expiresAtList",
        "expires_at_list",
        "credits",
    ];
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let ends = rows(first(input, &lists));
    let ends = ends.iter().take(MAX_WINDOWS).filter_map(|entry| {
        let status = text(entry, "status");
        let keys = [
            "expiresAt",
            "expires_at",
            "nextExpiresAt",
            "next_expires_at",
        ];
        let at = if entry.is_object() {
            first(entry, &keys)
        } else {
            entry
        };
        (status.is_empty() || status.eq_ignore_ascii_case("available"))
            .then(|| instant(at))
            .flatten()
    });
    let ends: BTreeSet<_> = ends.collect();
    let next = instant(first(input, &next)).into_iter();
    let next = next.chain(ends.first().copied()).min();
    let grants = rows(&input["grants"]);
    let grants = grants.iter().take(MAX_WINDOWS).filter_map(reset_grant);
    let fields = vec![
        ("availableCount", count_of(input, &available)),
        ("nextExpiresAt", time(next)),
        (
            "expirations",
            ends.into_iter().map(|at| time(Some(at))).collect(),
        ),
        ("grants", grants.collect()),
    ];
    filled(fields, &["expirations", "grants"]).map(Value::Object)
}

/// The place of a window on its card. Equal places keep the order they came in.
fn window_rank(provider: &str, window: &Value) -> usize {
    let kind = text(window, "kind");
    let kind = KINDS.iter().position(|known| *known == kind).unwrap_or(0);
    let name = text(window, "label");
    match provider {
        "codex" => usize::from(window["additional"] == true) * KINDS.len() + kind,
        "cursor" if window["metric"] == "spend" => 4,
        "cursor" => match name {
            "Requests" | "Cursor Models" => 0,
            "Other Models" => 1,
            "Grok Bot" => 2,
            _ => 3,
        },
        "antigravity" => {
            let name = name.to_lowercase();
            let group = [" 5-hour", " weekly"]
                .iter()
                .find_map(|period| name.strip_suffix(period));
            let Some(group) = group else {
                let group = match name.as_str() {
                    name if name.contains("gemini") => 0,
                    name if name.contains("claude") || name.contains("gpt") => 1,
                    _ => 2,
                };
                return group * KINDS.len() + kind;
            };
            let groups = ["gemini", "gemini 4 argon", "claude/gpt"];
            match groups.iter().position(|known| *known == group) {
                Some(group) => group * KINDS.len() + kind,
                None => groups.len() * KINDS.len(),
            }
        }
        _ => kind,
    }
}

fn row(input: &Value) -> Option<Value> {
    let provider = known(&input["provider"], PROVIDERS)?;
    let key = account_key(&input["accountKey"]);
    let source = known(&input["source"], SOURCES).unwrap_or_default();
    let windows = input["windows"].as_array().into_iter().flatten();
    let mut windows: Vec<_> = windows.take(MAX_WINDOWS).filter_map(window).collect();
    windows.sort_by_key(|window| window_rank(provider, window));
    let balance = balance(&input["balance"]);
    let amount = balance.as_ref().map(|balance| &balance["amount"]);
    if let Some(amount) = amount.filter(|amount| !amount.is_null())
        && !windows.iter().any(|window| window["metric"] == "credits")
    {
        // An older device sends a balance without a window, and only windows are shown.
        let currency = &balance.as_ref()?["currency"];
        windows.extend(window(&json!({
            "kind": "billing", "metric": "credits", "label": "Balance",
            "remaining": amount, "currency": currency,
        })));
    }
    let status = text(input, "status").trim();
    let status = STATUSES.iter().find(|known| **known == status);
    let details = ["app", "cli", "ide", "managed", "unknown"];
    let detail = known(first(input, &["sourceDetail", "source_detail"]), &details);
    let updated = instant(&input["updatedAt"]).or_else(|| instant(&input["checkedAt"]));
    let region = text(input, "region").trim().to_lowercase();
    let region = Some(region).filter(|region| region.chars().count() <= 16);
    let resets = [
        "resetCredits",
        "rateLimitResetCredits",
        "rate_limit_reset_credits",
    ];
    let mut row = json!({
        "provider": provider,
        "accountKey": key,
        "accountLabel": label(&input["accountLabel"]),
        "planLabel": label(&input["planLabel"]),
        "accountName": person(first_text(input, &["accountName", "accountLogin", "login"])),
        "accountEmail": email(first_text(input, &["accountEmail", "email"])),
        "workspaceKind": known(&input["workspaceKind"], &["personal"]).unwrap_or_default(),
        "status": status.unwrap_or(&"error"),
        "source": source,
        "sourceDetail": detail.unwrap_or_default(),
        "updatedAt": time(updated),
        "windows": windows,
        "balanceUsd": number_of(input, &["balanceUsd"]),
        "balance": balance,
        "resetCredits": reset_credits(first(input, &resets)),
        "region": line(&region.unwrap_or_default(), 16),
    });
    let adapter = first(input, &["adapterId", "adapter_id"]).as_str();
    let adapter = adapter.unwrap_or_default().trim().to_ascii_lowercase();
    let plain = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-';
    if provider == "thirdparty" && (1..=32).contains(&adapter.len()) && adapter.chars().all(plain) {
        row["adapterId"] = adapter.into();
    }
    if provider == "qoder" && !key.is_empty() && input["accountKeyPortable"] == true {
        row["accountKeyPortable"] = true.into();
    }
    let related = text(input, "relatedAccountKey");
    let digest = related.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    });
    if provider == "minimax" && source == "api" && digest && related != key {
        row["relatedAccountKey"] = related.into();
    }
    let web = account_key(&input["webAccountKey"]);
    if provider == "opencode" && !web.is_empty() {
        row["webAccountKey"] = web.into();
    }
    let other = input["accountKeyAliases"].as_array().into_iter().flatten();
    let other = aliases(other.filter_map(Value::as_str), key);
    if !other.is_empty() {
        row["accountKeyAliases"] = other.into();
    }
    let actions = ["accountVerification", "appSessionEncrypted"];
    if let Some(action) = known(&input["actionRequired"], &actions) {
        row["actionRequired"] = action.into();
    }
    let usage = first(input, &["usageSummary", "usage_summary"]);
    if let Some(usage) = usage_summary(usage) {
        row["usageSummary"] = usage;
    }
    Some(row)
}

/// The limits of all devices as a Hub gives them, with the names of the devices.
#[cfg(desktop)]
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SharedLimits {
    pub(crate) rows: Value,
    pub(crate) devices: BTreeMap<String, String>,
}

#[cfg(desktop)]
impl SharedLimits {
    /// Reads the parts of `/api/stats`.
    pub(crate) fn read(limits: &Value, devices: &Value) -> Self {
        let devices = devices.as_array().into_iter().flatten();
        let name = |device: &Value| {
            let name = line(text(device, "hostname"), 120);
            (!name.is_empty()).then(|| (text(device, "deviceId").to_owned(), name))
        };
        Self {
            rows: limits["providers"].clone(),
            devices: devices.filter_map(name).collect(),
        }
    }
}

/// The limits one device sent, without any field this Hub doesn't know.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Summary(Value);

impl Summary {
    pub(super) fn read(input: &Value) -> Self {
        let rows = input["providers"].as_array().into_iter().flatten();
        let rows: Vec<_> = rows.take(MAX_ROWS).filter_map(row).collect();
        let refresh = number(&input["refreshMs"]).filter(|refresh| *refresh > 0.0);
        let mut summary = json!({
            "updatedAt": stamp(&input["updatedAt"]),
            "refreshMs": written(refresh.unwrap_or(REFRESH_MS).round()),
            "providers": rows,
        });
        let several = input["multiAccountProviders"].as_array();
        let several = |id: &&&str| several.is_some_and(|several| several.iter().any(|v| v == **id));
        let several: Vec<_> = PROVIDERS.iter().filter(several).collect();
        if !several.is_empty() {
            summary["multiAccountProviders"] = json!(several);
        }
        Self(summary)
    }

    /// The clock of a device can be ahead of this one. `sent` is when it sent this by its own, so
    /// its readings are that much older, and none is newer than its arrival.
    pub(super) fn received(mut self, sent: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Self {
        let ahead = sent.map_or_else(TimeDelta::zero, |sent| (sent - now).max(TimeDelta::zero()));
        let clamp = |at: &mut Value| {
            if let Some(read) = instant(at)
                && (read > now || !ahead.is_zero())
            {
                let read = read.checked_sub_signed(ahead).unwrap_or(read);
                *at = time(Some(read.min(now)));
            }
        };
        clamp(&mut self.0["updatedAt"]);
        let rows = self.0["providers"].as_array_mut();
        rows.into_iter()
            .flatten()
            .for_each(|row| clamp(&mut row["updatedAt"]));
        self
    }

    /// What a file keeps of them, without an address, a name or what was spent.
    pub(super) fn retained(&self) -> Value {
        let mut kept = self.0.clone();
        for row in kept["providers"].as_array_mut().into_iter().flatten() {
            let Some(row) = row.as_object_mut() else {
                continue;
            };
            row.retain(|name, _| {
                !["accountEmail", "accountName", "usageSummary"].contains(&name.as_str())
            });
            if let Some(windows) = row.get_mut("windows").and_then(Value::as_array_mut) {
                windows.retain(|window| window["metric"] != "spend");
                for window in windows.iter_mut().filter_map(Value::as_object_mut) {
                    window.shift_remove("detail");
                }
            }
            if let Some(balance) = row.get_mut("balance").and_then(Value::as_object_mut) {
                balance.retain(|name, _| ["amount", "currency"].contains(&name.as_str()));
            }
        }
        kept
    }

    fn rows(&self) -> &[Value] {
        self.0["providers"].as_array().map_or(&[], Vec::as_slice)
    }

    fn several(&self) -> impl Iterator<Item = &str> {
        let several = self.0["multiAccountProviders"].as_array();
        several.into_iter().flatten().filter_map(Value::as_str)
    }

    pub(super) fn size(&self) -> usize {
        self.0.to_string().len()
    }

    /// Two apps can send for one device. One without the credential for an account doesn't
    /// remove what the other read with it. `apps` are the earlier one and this one.
    pub(super) fn keep_saved(&mut self, earlier: &Self, apps: [Option<&str>; 2]) {
        let account = |row: &Value| {
            let key = text(row, "accountKey");
            (!key.is_empty()).then(|| (text(row, "provider").to_owned(), key.to_owned()))
        };
        let sent: BTreeSet<_> = self.rows().iter().filter_map(account).collect();
        let [before, now] = apps;
        let keeps = |row: &&Value| {
            let managed = row["provider"] == "copilot" && row["sourceDetail"] == "managed";
            let app = if managed {
                now == Some("headless-agent")
            } else {
                before.zip(now).is_some_and(|(before, now)| before != now)
            };
            app && configured(row) && account(row).is_none_or(|account| !sent.contains(&account))
        };
        let mut kept = BTreeSet::new();
        let mut rows = Vec::new();
        for row in self.rows() {
            let provider = text(row, "provider");
            if row["status"] != "notConfigured" || !SAVED_IN_ONE_APP.contains(&provider) {
                rows.push(row.clone());
            } else if !kept.contains(provider) {
                let own = earlier
                    .rows()
                    .iter()
                    .filter(|row| row["provider"] == provider);
                let own: Vec<_> = own.filter(keeps).cloned().collect();
                if own.is_empty() {
                    rows.push(row.clone());
                } else {
                    kept.insert(provider.to_owned());
                    rows.extend(own);
                }
            }
        }
        if kept.is_empty() {
            return;
        }
        let several: BTreeSet<_> = self.several().map(str::to_owned).collect();
        let earlier = earlier.several().filter(|id| kept.contains(*id));
        let several: Vec<_> = several.into_iter().chain(earlier.map(Into::into)).collect();
        rows.truncate(MAX_ROWS);
        self.0["providers"] = rows.into();
        self.0["multiAccountProviders"] = several.into();
        *self = Self::read(&self.0);
    }

    fn stale(&self, row: &Value, interval_ms: i64, now: DateTime<Utc>) -> bool {
        let at = Some(milliseconds(&row["updatedAt"])).filter(|at| *at > 0);
        let at = at.unwrap_or_else(|| milliseconds(&self.0["updatedAt"]));
        let refresh = self.0["refreshMs"].as_i64().unwrap_or(REFRESH_MS as i64);
        let age = refresh
            .saturating_mul(2)
            .max(DEFAULT_STALE_MS)
            .max(interval_ms * 2);
        at > 0 && now.timestamp_millis() - at > age
    }

    /// Whether a reading grew old between these times.
    pub(super) fn aged(&self, interval_ms: i64, [from, to]: [DateTime<Utc>; 2]) -> bool {
        let stale = |row, now| self.stale(row, interval_ms, now);
        self.rows()
            .iter()
            .any(|row| stale(row, from) != stale(row, to))
    }
}

fn placeholder(row: &Value) -> bool {
    row["provider"] == "workbuddy"
        && row["status"] != "ok"
        && text(row, "accountName").is_empty()
        && text(row, "accountEmail").is_empty()
        && WORKBUDDY_PLACEHOLDERS.contains(&text(row, "accountKey"))
}

fn set_up(row: &Value) -> bool {
    !matches!(text(row, "status"), "notConfigured" | "disabled")
}

/// Whether the row belongs to an account someone signed in to.
fn configured(row: &Value) -> bool {
    keyed(row) && set_up(row) && !placeholder(row)
}

fn keyed(row: &Value) -> bool {
    !text(row, "accountKey").is_empty()
}

fn windows(row: &Value) -> &[Value] {
    row["windows"].as_array().map_or(&[], Vec::as_slice)
}

fn has_quota(row: &Value) -> bool {
    !windows(row).is_empty() || !row["balanceUsd"].is_null()
}

fn is_stale(row: &Value) -> bool {
    row["stale"] == true
}

/// Rows with the same key are readings of one account.
fn account_of(row: &Value) -> String {
    let provider = text(row, "provider");
    let account = Some(text(row, "accountKey")).filter(|key| !key.is_empty());
    let key = format!("{provider}:{}", account.unwrap_or(text(row, "status")));
    let device = text(row, "sourceDeviceId");
    match provider {
        "alibaba" => format!("{key}:{}", text(row, "region")),
        "antigravity" => {
            let missing =
                row["status"] == "notConfigured" && !keyed(row) && windows(row).is_empty();
            // The keys of other sources can stand for a plan when there is no address. This app
            // leaves the address out, and its CLI reading has a key of the account or device.
            let known = !text(row, "accountEmail").is_empty() || row["source"] == "cli";
            let named = known && configured(row);
            if missing || named {
                key
            } else {
                format!("{key}:device:{device}")
            }
        }
        "muse" if row["source"] == "web" => format!("{key}:source:web"),
        "muse" => format!("{key}:source:{}:device:{device}", text(row, "source")),
        "qoder" => {
            let site = format!("{key}:site:{}", text(row, "region"));
            if account == Some(QODER_FIRST_SLOT) {
                format!("{site}:device:{device}")
            } else {
                site
            }
        }
        _ => key,
    }
}

/// Rows with the same key share one place in the list.
fn place_of(row: &Value, several: bool) -> String {
    let provider = text(row, "provider");
    let own = match provider {
        _ if several && keyed(row) => true,
        "copilot" | "minimax" | "workbuddy" => keyed(row),
        "antigravity" => true,
        "muse" if row["source"] == "web" => return "muse:source:web".into(),
        "muse" => true,
        "qoder" => keyed(row) && set_up(row),
        _ => PORTABLE.contains(&provider) && configured(row),
    };
    if own {
        account_of(row)
    } else {
        provider.into()
    }
}

/// A stale row of one of these isn't replaced by the reading of another account.
fn outlives(row: &Value) -> bool {
    match text(row, "provider") {
        "copilot" | "minimax" => true,
        "qoder" => keyed(row) && set_up(row),
        "workbuddy" => !placeholder(row),
        _ => false,
    }
}

/// What a current reading makes older ones of the same provider unnecessary for.
fn lane(row: &Value, account: bool) -> String {
    let provider = text(row, "provider");
    match provider {
        "minimax" | "muse" => format!("{provider}:{}", text(row, "source")),
        "opendesign" if account && keyed(row) => {
            format!("{provider}:{}", text(row, "accountKey"))
        }
        _ => provider.into(),
    }
}

fn status_rank(row: &Value) -> u8 {
    match text(row, "status") {
        "ok" => 3,
        "rateLimited" => 2,
        "disabled" | "notConfigured" => 0,
        _ => 1,
    }
}

fn detail_rank(row: &Value) -> usize {
    match text(row, "provider") {
        "codex" => windows(row).len().min(1),
        "opencode" => windows(row).len(),
        _ => 0,
    }
}

fn updated(row: &Value) -> i64 {
    milliseconds(&row["updatedAt"])
}

/// The better reading of the two, and the other one.
fn better(current: Value, next: Value) -> [Value; 2] {
    let order = is_stale(&current)
        .cmp(&is_stale(&next))
        .then_with(|| status_rank(&next).cmp(&status_rank(&current)))
        .then_with(|| detail_rank(&next).cmp(&detail_rank(&current)))
        .then_with(|| updated(&next).cmp(&updated(&current)));
    if order == Ordering::Less {
        [current, next]
    } else {
        [next, current]
    }
}

/// Puts two readings together. The better one takes over what only the other knows.
fn pick(current: Option<Value>, next: Value, several: bool) -> Value {
    let Some(current) = current else {
        return next;
    };
    let [mut best, other] = better(current, next);
    let same = best["accountKey"] == other["accountKey"];
    if several && !same {
        return best;
    }
    // One device can be the only one that sees a prepaid balance.
    if best["balance"].is_null() && !other["balance"].is_null() && !is_stale(&other) {
        let credits = |row: &Value| {
            let mut windows = windows(row).iter();
            windows
                .find(|window| window["metric"] == "credits")
                .cloned()
        };
        let missing = credits(&other).filter(|_| credits(&best).is_none());
        if let Some(windows) = best["windows"].as_array_mut() {
            windows.extend(missing);
        }
        best["balance"] = other["balance"].clone();
    }
    let same = same && best["region"] == other["region"];
    match text(&best, "provider") {
        "minimax" if same && keyed(&best) && !text(&best, "region").is_empty() => {
            let related = |row: &Value| row.get("relatedAccountKey").cloned();
            if related(&best).is_none()
                && let Some(related) = related(&other)
            {
                best["relatedAccountKey"] = related;
            }
        }
        "qoder" if same => {
            let portable = |row: &Value| row["accountKeyPortable"] == true;
            if portable(&best) || portable(&other) {
                best["accountKeyPortable"] = true.into();
                let names = [&best, &other].into_iter().flat_map(alias_list);
                let names = aliases(names, text(&best, "accountKey"));
                if !names.is_empty() {
                    best["accountKeyAliases"] = names.into();
                }
            }
        }
        _ => (),
    }
    best
}

fn alias_list(row: &Value) -> impl Iterator<Item = &str> {
    let names = row["accountKeyAliases"].as_array();
    names.into_iter().flatten().filter_map(Value::as_str)
}

/// The rows of a provider that another of its rows already stands for.
fn superseded(rows: &[&Value], row: &Value, several: bool) -> bool {
    match text(row, "provider") {
        "minimax" if !keyed(row) => rows.iter().any(|known| {
            keyed(known) && (known["source"] == row["source"] || text(row, "source").is_empty())
        }),
        "opendesign" => {
            !(several && keyed(row)) && !set_up(row) && rows.iter().any(|row| configured(row))
        }
        "workbuddy" => placeholder(row) && rows.iter().any(|row| keyed(row) && !placeholder(row)),
        "qoder" => {
            let key = text(row, "accountKey");
            if row["accountKeyPortable"] == true || key.is_empty() || key == QODER_FIRST_SLOT {
                return false;
            }
            let mut known = rows.iter().filter(|known| {
                known["accountKeyPortable"] == true
                    && configured(known)
                    && known["region"] == row["region"]
                    && alias_list(known).any(|alias| alias == key)
            });
            let (only, more) = (known.next(), known.next());
            only.filter(|_| more.is_none())
                .is_some_and(|known| known["status"] == "ok" && (!is_stale(known) || is_stale(row)))
        }
        _ => false,
    }
}

/// What one device, or this computer, contributes.
pub(super) struct Source<'a> {
    pub(super) device: &'a str,
    pub(super) stale: bool,
    pub(super) interval_ms: i64,
    pub(super) limits: &'a Summary,
}

fn aggregate(sources: &[Source], now: DateTime<Utc>) -> Vec<Value> {
    let several: BTreeSet<_> = sources
        .iter()
        .flat_map(|own| own.limits.several())
        .collect();
    let several = |row: &Value| several.contains(text(row, "provider"));
    let observed: Vec<_> = sources
        .iter()
        .flat_map(|source| {
            source.limits.rows().iter().map(|row| {
                let stale = source.stale || source.limits.stale(row, source.interval_ms, now);
                let mut row = row.clone();
                row["sourceDeviceId"] = source.device.into();
                row["stale"] = stale.into();
                row
            })
        })
        .collect();
    // The last quota of a device that is offline now.
    let retained = |row: &&Value| {
        is_stale(row) && has_quota(row) && matches!(text(row, "status"), "ok" | "rateLimited")
    };
    let retained: Vec<_> = observed.iter().filter(retained).collect();
    let mut accounts: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut opencode = Vec::new();
    let mut lanes = BTreeSet::new();
    let [mut known, mut current, mut known_now] = [const { BTreeSet::new() }; 3];
    for row in &observed {
        let own_lane = lane(row, false);
        // Turned off or not set up on one device says nothing about another one's quota.
        let elsewhere: Vec<_> = if set_up(row) || has_quota(row) {
            Vec::new()
        } else {
            let other = retained.iter().filter(|kept| {
                lane(kept, false) == own_lane && kept["sourceDeviceId"] != row["sourceDeviceId"]
            });
            other.collect()
        };
        let account = account_of(row);
        if !elsewhere.is_empty() {
            let place = place_of(row, several(row));
            let covered = |kept: &&&&Value| {
                account_of(kept) == account || place_of(kept, several(kept)) == place
            };
            if !keyed(row) || elsewhere.iter().any(|kept| covered(&kept)) {
                continue;
            }
        }
        let freshness = lane(row, true);
        if configured(row) {
            known.insert(freshness.clone());
            lanes.insert(own_lane);
        }
        if !is_stale(row) && elsewhere.is_empty() {
            if configured(row) {
                known_now.insert(freshness.clone());
            }
            current.insert(freshness);
        }
        if row["provider"] == "opencode" && configured(row) {
            opencode.push(row.clone());
        } else {
            accounts.entry(account).or_default().push(row.clone());
        }
    }
    let mut best: BTreeMap<String, Value> = BTreeMap::new();
    for (key, rows) in accounts {
        let plan = newest_plan(&rows);
        let several = rows.first().is_some_and(several);
        let rows = rows.into_iter();
        let mut row = rows.fold(None, |best, row| Some(pick(best, row, several)));
        if let Some(row) = &mut row
            && let Some(plan) = plan
            && !text(row, "accountEmail").is_empty()
            && keyed(row)
        {
            row["accountLabel"] = plan;
            row["planLabel"] = "".into();
        }
        best.extend(row.map(|row| (key, row)));
    }
    for rows in opencode::groups(opencode) {
        let row = opencode::merged(rows);
        best.insert(account_of(&row), row);
    }
    let mut siblings: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
    for row in best.values() {
        siblings.entry(text(row, "provider")).or_default().push(row);
    }
    let mut shown: BTreeMap<String, Value> = BTreeMap::new();
    for row in best.values() {
        let several = several(row);
        if superseded(&siblings[text(row, "provider")], row, several)
            || several && !keyed(row) && lanes.contains(&lane(row, false))
        {
            continue;
        }
        let freshness = lane(row, true);
        let fresh = current.contains(&freshness);
        let signed_in = if fresh { &known_now } else { &known };
        let stays = keyed(row) && (several || outlives(row));
        let replaced = is_stale(row) && fresh;
        if !stays && (replaced || !configured(row) && signed_in.contains(&freshness)) {
            continue;
        }
        let place = place_of(row, several);
        let earlier = shown.remove(&place);
        shown.insert(place, pick(earlier, row.clone(), several));
    }
    let mut rows: Vec<_> = shown.into_values().collect();
    let name = |row: &Value| {
        let names = ["accountEmail", "accountName", "accountLabel", "accountKey"];
        first_text(row, &names).to_lowercase()
    };
    rows.sort_by_cached_key(|row| (text(row, "provider").to_owned(), name(row)));
    rows
}

/// Antigravity's newest quota can come from its CLI, which doesn't know the plan.
fn newest_plan(rows: &[Value]) -> Option<Value> {
    let rows = rows.iter().filter(|row| {
        row["provider"] == "antigravity"
            && !is_stale(row)
            && !text(row, "accountLabel").is_empty()
            && matches!(text(row, "source"), "oauth" | "rpc")
    });
    let newest = rows.reduce(|best, row| {
        if updated(row) > updated(best) {
            row
        } else {
            best
        }
    });
    newest.map(|row| row["accountLabel"].clone())
}

/// OpenCode reads its quota in parts, and one device can know a part that another doesn't.
mod opencode {
    use super::*;

    fn names(row: &Value) -> BTreeSet<&str> {
        let own = [text(row, "accountKey"), text(row, "webAccountKey")];
        let names = own.into_iter().chain(alias_list(row)).map(str::trim);
        names.filter(|name| !name.is_empty()).collect()
    }

    /// The rows of each account. An account can have several names.
    pub(super) fn groups(rows: Vec<Value>) -> Vec<Vec<Value>> {
        let mut groups: Vec<(BTreeSet<String>, Vec<Value>)> = Vec::new();
        for row in rows {
            let mut known: BTreeSet<_> = names(&row).into_iter().map(str::to_owned).collect();
            let mut own = vec![row];
            groups.retain_mut(|(names, rows)| {
                let same = !names.is_disjoint(&known);
                if same {
                    known.append(names);
                    own.append(rows);
                }
                !same
            });
            groups.push((known, own));
        }
        groups.into_iter().map(|(_, rows)| rows).collect()
    }

    fn tie(row: &Value) -> String {
        let fields = [
            "sourceDeviceId",
            "source",
            "accountLabel",
            "windows",
            "balanceUsd",
        ];
        json!(fields.map(|key| &row[key])).to_string()
    }

    fn row_order(a: &Value, b: &Value) -> Ordering {
        is_stale(b)
            .cmp(&is_stale(a))
            .then_with(|| status_rank(a).cmp(&status_rank(b)))
            .then_with(|| updated(a).cmp(&updated(b)))
            .then_with(|| detail_rank(a).cmp(&detail_rank(b)))
            .then_with(|| tie(a).cmp(&tie(b)))
    }

    fn source_rank(window: &Value) -> u8 {
        match text(window, "source") {
            "web" => 2,
            "local" => 1,
            _ => 0,
        }
    }

    pub(super) fn merged(rows: Vec<Value>) -> Value {
        let best = rows.iter().max_by(|a, b| row_order(a, b));
        let best = best.expect("a group has a row");
        let counts = |row: &&Value| {
            !(is_stale(row) && !is_stale(best) || row["status"] != "ok" && best["status"] == "ok")
        };
        let used: Vec<_> = rows.iter().filter(counts).collect();
        let mut parts: BTreeMap<(&str, &str, &str), (&Value, &Value)> = BTreeMap::new();
        for &row in &used {
            for window in windows(row) {
                let part = ["kind", "metric", "label"].map(|key| text(window, key));
                let next = (row, window);
                let known = parts.entry(part.into()).or_insert(next);
                let ranks = [known.1, window].map(source_rank);
                let same_row = std::ptr::eq(known.0, row) && ranks == [0, 0];
                let newer = ranks[1]
                    .cmp(&ranks[0])
                    .then_with(|| updated(row).cmp(&updated(known.0)))
                    .then_with(|| {
                        let tie = |(row, window): (&Value, &Value)| {
                            json!([row["sourceDeviceId"], window]).to_string()
                        };
                        tie(next).cmp(&tie(*known))
                    });
                if !same_row && newer == Ordering::Greater {
                    *known = next;
                }
            }
        }
        let mut shown: Vec<_> = parts
            .values()
            .map(|(_, window)| (*window).clone())
            .collect();
        shown.sort_by_key(|window| {
            let kind = KINDS.iter().position(|kind| *kind == text(window, "kind"));
            (kind, text(window, "label").to_lowercase())
        });
        let balances = used.iter().filter(|row| !row["balanceUsd"].is_null());
        let balance = balances.max_by(|a, b| {
            let newer = updated(a).cmp(&updated(b));
            newer.then_with(|| tie(a).cmp(&tie(b)))
        });
        let balance = balance.map_or(Value::Null, |row| row["balanceUsd"].clone());
        let from = |source: &str| shown.iter().any(|window| window["source"] == source);
        let sources: BTreeSet<_> = parts.values().map(|(row, _)| text(row, "source")).collect();
        let only = sources.first().filter(|_| sources.len() == 1);
        let source = match only {
            _ if from("local") => "local",
            Some(&only @ ("api" | "oauth")) => only,
            _ if from("web") || !balance.is_null() => "web",
            _ => text(best, "source"),
        };
        // The web account names the local ones it took over.
        let webs: BTreeSet<_> = rows.iter().map(|row| text(row, "webAccountKey")).collect();
        let webs: Vec<_> = webs.into_iter().filter(|key| !key.is_empty()).collect();
        let claimed = |key: &str| {
            rows.iter().any(|row| {
                let web = text(row, "webAccountKey");
                !web.is_empty() && web != key && alias_list(row).any(|alias| alias == key)
            })
        };
        let roots: Vec<_> = webs.iter().filter(|key| !claimed(key)).collect();
        let web = match roots.as_slice() {
            [root] => **root,
            _ => webs.first().copied().unwrap_or_default(),
        };
        let mut row = best.clone();
        if !web.is_empty() {
            row["accountKey"] = web.into();
            row["webAccountKey"] = web.into();
        }
        let names = aliases(rows.iter().flat_map(names), text(&row, "accountKey"));
        if !names.is_empty() {
            row["accountKeyAliases"] = names.into();
        }
        row["source"] = source.into();
        row["windows"] = shown.into();
        row["balanceUsd"] = balance;
        row
    }
}

/// Fills in the plan a person gave an Antigravity account, where the provider names none.
fn label_plans(rows: &mut [Value], aggregate: bool, accounts: &Value) {
    let labels = &accounts["antigravity"]["planLabels"];
    let rows = rows
        .iter_mut()
        .filter(|row| row["provider"] == "antigravity");
    for row in rows.filter(|row| keyed(row)) {
        let applies = if aggregate && !text(row, "accountEmail").is_empty() {
            is_stale(row) || text(row, "accountLabel").is_empty()
        } else {
            row["source"] == "cli"
        };
        let label = labels.get(text(row, "accountKey"));
        if let Some(label) = label.filter(|_| applies) {
            row["planLabel"] = label.clone();
        }
    }
}

/// The limits of all devices, as `/api/stats` and `/api/devices` carry them.
pub(super) struct Combined {
    all: Option<Value>,
    devices: BTreeMap<String, Value>,
}

impl Combined {
    /// `accounts` are the names and plans the devices share.
    pub(super) fn new(sources: &[Source], accounts: &Value, now: DateTime<Utc>) -> Self {
        let mut all = aggregate(sources, now);
        label_plans(&mut all, true, accounts);
        let devices = sources.iter().map(|source| {
            let mut limits = source.limits.0.clone();
            if let Some(rows) = limits["providers"].as_array_mut() {
                label_plans(rows, false, accounts);
            }
            (source.device.to_owned(), limits)
        });
        Self {
            all: (!sources.is_empty()).then_some(all.into()),
            devices: devices.collect(),
        }
    }

    fn of(&self, device: &Value) -> Option<&Value> {
        self.devices.get(text(device, "deviceId"))
    }

    pub(super) fn is_in(&self, stats: &Value) -> bool {
        let limits = stats.get("limits");
        let mut devices = stats["devices"].as_array().into_iter().flatten();
        limits.map(|limits| &limits["providers"]) == self.all.as_ref()
            && limits.is_none_or(|limits| limits["updatedAt"] == stats["updatedAt"])
            && devices.all(|row| row.get("limits") == self.of(row))
    }

    pub(super) fn write(&self, wire: &mut Published) {
        let set = |record: &mut Value, limits: Option<Value>| {
            if let Some(record) = record.as_object_mut() {
                match limits {
                    Some(limits) => _ = record.insert("limits".into(), limits),
                    None => _ = record.shift_remove("limits"),
                }
            }
        };
        let at = wire.stats["updatedAt"].clone();
        let all = self.all.clone();
        let all = all.map(|rows| json!({"updatedAt": at, "providers": rows}));
        set(&mut wire.stats, all);
        for devices in [&mut wire.stats["devices"], &mut wire.devices["devices"]] {
            for device in devices.as_array_mut().into_iter().flatten() {
                let limits = self.of(device).cloned();
                set(device, limits);
            }
        }
    }
}

/// What the app on this computer read itself.
#[derive(Clone, Default)]
pub(super) struct Local(Option<Arc<Summary>>);

impl Local {
    #[cfg(desktop)]
    pub(super) fn new(limits: &Value) -> Self {
        Self(Some(Arc::new(
            Summary::read(limits).received(None, Utc::now()),
        )))
    }

    pub(super) fn source(&self, stale: bool) -> Option<Source<'_>> {
        self.0.as_deref().map(|limits| Source {
            device: LOCAL_DEVICE_ID,
            stale,
            interval_ms: 0,
            limits,
        })
    }

    pub(super) fn aged(&self, between: [DateTime<Utc>; 2]) -> bool {
        self.0
            .as_ref()
            .is_some_and(|limits| limits.aged(0, between))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-24T12:00:00.000Z";

    fn key(letter: &str) -> String {
        format!("sha256:{}", letter.repeat(64))
    }

    fn reading(provider: &str, account: &str, at: &str, used: u32) -> Value {
        json!({
            "provider":provider, "accountKey":account, "status":"ok", "source":"oauth",
            "updatedAt":format!("2026-12-24T{at}:00Z"),
            "windows":[{"kind":"session","usedPercent":used}],
        })
    }

    fn off(provider: &str) -> Value {
        json!({"provider":provider, "status":"notConfigured", "updatedAt":NOW})
    }

    /// Combines `(device, whether it is offline, its limits)`.
    fn all(devices: &[(&str, bool, Value)]) -> Vec<Value> {
        let devices: Vec<_> = devices
            .iter()
            .map(|(id, stale, limits)| (id, *stale, Summary::read(limits)))
            .collect();
        let sources = devices.iter().map(|(id, stale, limits)| Source {
            device: id,
            stale: *stale,
            interval_ms: 0,
            limits,
        });
        aggregate(&sources.collect::<Vec<_>>(), instant(&NOW.into()).unwrap())
    }

    fn one(rows: Vec<Value>) -> Value {
        json!({"updatedAt":NOW, "providers":rows})
    }

    /// The device, use and age of each shown reading.
    fn shown(rows: &[Value]) -> Vec<(&str, i64, bool)> {
        let rows = rows.iter().map(|row| {
            let used = row["windows"][0]["usedPercent"].as_i64();
            (
                text(row, "sourceDeviceId"),
                used.unwrap_or(-1),
                is_stale(row),
            )
        });
        rows.collect()
    }

    #[test]
    fn a_file_keeps_no_address_and_nothing_that_was_spent() {
        let kept = Summary::read(&json!({"providers": [{
            "provider": "deepseek", "status": "ok", "accountEmail": "private@example.com",
            "balance": {"amount": 12.5, "currency": "CNY", "todaySpend": 77.25},
            "windows": [
                {"kind": "billing", "metric": "spend", "used": 77.25, "currency": "CNY"},
                {"kind": "billing", "metric": "credits", "remaining": 12.5, "detail": "77.25 used"},
            ],
        }]}))
        .retained();
        let row = &kept["providers"][0];
        assert_eq!(row["windows"][0]["remaining"], 12.5);
        assert_eq!(row["balance"]["amount"], 12.5);
        let text = kept.to_string();
        assert!(
            !text.contains("77.25") && !text.contains("private"),
            "{text}"
        );
    }

    #[test]
    fn one_account_on_two_devices_is_shown_once_with_its_newest_reading() {
        let (first, second) = (key("a"), key("b"));
        let desk = one(vec![
            reading("claude", &first, "11:50", 40),
            reading("codex", &first, "11:58", 10),
        ]);
        let laptop = one(vec![
            reading("claude", &first, "11:58", 55),
            reading("codex", &second, "11:57", 20),
        ]);
        let rows = all(&[("desk", false, desk), ("laptop", false, laptop.clone())]);
        assert_eq!(
            shown(&rows),
            [
                ("laptop", 55, false),
                ("desk", 10, false),
                ("laptop", 20, false)
            ]
        );
        // A newer reading of an offline device is still the older one.
        let desk = one(vec![reading("claude", &first, "11:50", 40)]);
        let rows = all(&[("desk", false, desk), ("laptop", true, laptop)]);
        assert_eq!(shown(&rows)[0], ("desk", 40, false));
    }

    #[test]
    fn a_keyed_antigravity_account_is_one_on_every_device() {
        let row = |at, used, source: &str, email: &str| {
            let mut row = reading("antigravity", &key("a"), at, used);
            row["source"] = source.into();
            row["accountEmail"] = email.into();
            one(vec![row])
        };
        let both = |desk, laptop| {
            let rows = all(&[("desk", false, desk), ("laptop", false, laptop)]);
            let used = rows
                .iter()
                .map(|row| row["windows"][0]["usedPercent"].as_i64());
            used.flatten().collect::<Vec<_>>()
        };
        // This app leaves the address out, and the desktop app sends it.
        let own = |at, used| row(at, used, "cli", "");
        assert_eq!(both(own("11:57", 10), own("11:58", 20)), [20]);
        let theirs = row("11:59", 30, "oauth", "ada@example.com");
        assert_eq!(both(own("11:57", 10), theirs), [30]);
        // Without an address the key of the desktop app's local reading is only that of a plan.
        let plan = |at, used| row(at, used, "rpc", "");
        assert_eq!(both(plan("11:57", 10), plan("11:58", 20)).len(), 2);
    }

    #[test]
    fn an_offline_device_keeps_its_last_quota_when_another_has_the_provider_off() {
        let last = one(vec![reading("claude", &key("a"), "11:58", 40)]);
        let laptop = one(vec![off("claude")]);
        let rows = all(&[("desk", true, last.clone()), ("laptop", false, laptop)]);
        assert_eq!(shown(&rows), [("desk", 40, true)]);
        // Without an account it is the last thing known about the provider.
        let last = one(vec![reading("kimi", "", "11:58", 40)]);
        let laptop = one(vec![off("kimi")]);
        let rows = all(&[("desk", true, last), ("laptop", false, laptop)]);
        assert_eq!(shown(&rows), [("desk", 40, true)]);
        // Another account that someone uses now replaces it.
        let last = one(vec![reading("claude", &key("a"), "11:58", 40)]);
        let laptop = one(vec![reading("claude", &key("b"), "11:59", 5)]);
        let rows = all(&[("desk", true, last), ("laptop", false, laptop)]);
        assert_eq!(shown(&rows), [("laptop", 5, false)]);
        // An old reading is stale on a device that is still there.
        let old = one(vec![reading("claude", &key("a"), "11:40", 40)]);
        assert_eq!(shown(&all(&[("desk", false, old)])), [("desk", 40, true)]);
    }

    #[test]
    fn the_parts_of_one_opencode_account_are_put_together() {
        let (web, local) = (key("a"), key("b"));
        let part = |account: &str, source: &str, label: &str, used: u32| {
            let mut row = reading("opencode", account, "11:58", used);
            row["source"] = source.into();
            row["windows"][0]["source"] = source.into();
            row["windows"][0]["label"] = label.into();
            row
        };
        let mut online = part(&web, "web", "Go", 30);
        online["webAccountKey"] = web.clone().into();
        online["accountKeyAliases"] = json!([local]);
        online["balanceUsd"] = "$12.50".into();
        let rows = all(&[
            ("desk", false, one(vec![online])),
            (
                "laptop",
                false,
                one(vec![
                    part(&local, "local", "Go", 90),
                    part(&local, "local", "Zen", 7),
                ]),
            ),
        ]);
        let [row] = rows.as_slice() else {
            panic!("{rows:?}");
        };
        let parts: Vec<_> = windows(row)
            .iter()
            .map(|part| (text(part, "label"), part["usedPercent"].as_i64()))
            .collect();
        assert_eq!(parts, [("Go", Some(30)), ("Zen", Some(7))]);
        assert_eq!(row["accountKey"], web);
        assert_eq!(row["balanceUsd"], 12.5);
    }

    #[test]
    fn only_known_fields_are_kept() {
        let mut row = reading("claude", &key("a"), "11:58", 40);
        row["accessToken"] = "generated secret".into();
        row["accountEmail"] = " Person@Example.com ".into();
        row["accountName"] = "https://example.com/?token=1".into();
        row["windows"][0]["raw"] = json!({"cookie":"generated secret"});
        let limits = Summary::read(&json!({
            "updatedAt":NOW, "secret":"generated secret", "multiAccountProviders":["claude", "x"],
            "providers":[row, {"provider":"unknown","status":"ok"}, 7],
        }));
        let written = limits.0.to_string();
        assert!(
            !written.contains("secret") && !written.contains("https"),
            "{written}"
        );
        assert_eq!(limits.rows().len(), 1);
        assert_eq!(limits.rows()[0]["accountEmail"], "person@example.com");
        assert_eq!(limits.0["multiAccountProviders"], json!(["claude"]));
        assert_eq!(limits, Summary::read(&limits.0));
        for wrong in [json!(null), json!([]), json!({"providers":{"a":1}})] {
            assert!(Summary::read(&wrong).rows().is_empty());
        }
    }

    #[test]
    fn an_app_without_the_credential_keeps_what_the_other_app_read() {
        let app = Summary::read(&one(vec![reading("deepseek", &key("a"), "11:58", 40)]));
        let agent = Summary::read(&one(vec![off("deepseek")]));
        let after = |apps: [Option<&str>; 2]| {
            let mut next = agent.clone();
            next.keep_saved(&app, apps);
            next.rows()[0]["status"].clone()
        };
        assert_eq!(
            after([Some("electron-widget"), Some("headless-agent")]),
            "ok"
        );
        // The app that had it can turn it off.
        assert_eq!(
            after([Some("electron-widget"), Some("electron-widget")]),
            "notConfigured"
        );
        assert_eq!(after([None, Some("headless-agent")]), "notConfigured");
    }

    #[test]
    fn a_month_since_tracking_began_is_read_as_the_app_reads_it() {
        let read =
            |input: Value| balance(&input).map(|balance| balance["monthSinceTracking"].clone());
        for (value, since) in [
            (json!(true), true),
            (json!(false), false),
            (json!(1), true),
            (json!("false"), true),
            (json!({}), true),
            (json!(0), false),
            (json!(0.0), false),
            (json!(""), false),
        ] {
            let old = json!({"month_since_tracking": value});
            assert_eq!(read(old), Some(since.into()), "{value}");
            let both = json!({"monthSinceTracking": value, "month_since_tracking": !since});
            assert_eq!(read(both), Some(since.into()), "{value}");
        }
        assert_eq!(read(json!({"monthSinceTracking": null})), None);
        let null = json!({"monthSinceTracking": null, "month_since_tracking": null});
        assert_eq!(read(null), Some(false.into()));
    }
}
