use crate::hub::shared_settings::has_address;
use crate::windows::limit_readings::Foot;
use chrono::{DateTime, NaiveDateTime, TimeDelta, Utc};
use serde_json::Value;
use std::cmp::Ordering;
use std::sync::Arc;

use super::{Error, Source};
use crate::windows::currency::written;
use crate::windows::hub_receiver::AccountIdentity;
use crate::windows::limit_readings::{
    ANTIGRAVITY_WEEKLY_BLOCK, Account, AntigravityLane, Counter, Credits, ENDED, End, Kind,
    LocalDetail, Provider, Quota, Spend, TypeSafeUsage, Window, lasting,
};

mod cloud;
mod coding;

pub(super) use coding::cline as cline_plan;
pub(super) use coding::kimi;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Amount {
    Used(f64),
    /// The used share of a window that is named by its length. The label is its model.
    Timed(f64),
    Unlimited,
    NoKeyCap,
    AntigravityLane(AntigravityLane),
    /// A plan that ran out, which has nothing left to count.
    Ended,
    QuotaUnits(String),
    CreditBalance(f64),
    TypeSafeTokens(Arc<TypeSafeUsage>),
    Balance {
        currency: String,
        total: String,
    },
    /// Money that is already used.
    Spent {
        currency: String,
        total: String,
    },
    /// A balance that is a known share of what there was.
    Share {
        used: f64,
        currency: String,
        total: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Reading {
    pub label: String,
    pub amount: Amount,
    pub resets_at: Option<DateTime<Utc>>,
    pub end: End,
    pub minutes: Option<f64>,
    pub detail: Option<String>,
    pub local_details: Vec<LocalDetail>,
    pub spend_detail: bool,
    pub note_only: bool,
    pub foot: Option<Foot>,
    pub credits: Option<Credits>,
    pub spend: Option<Spend>,
    pub account: Option<AccountIdentity>,
}

impl Reading {
    pub fn spending_detail(&mut self, detail: String) {
        self.detail = Some(detail);
        self.spend_detail = true;
    }

    pub fn window(&self) -> Window {
        let (used, amount) = match &self.amount {
            Amount::Used(used) => (Some(*used), None),
            Amount::Timed(used) => {
                let minutes = self.minutes.unwrap_or_default() as u32;
                let model = Some(&*self.label).filter(|model| !model.is_empty());
                return Window::timed(minutes, *used, self.resets_at).pool(model);
            }
            Amount::Unlimited => (None, Some("∞".into())),
            Amount::NoKeyCap => (None, None),
            Amount::AntigravityLane(lane) => (
                (*lane == AntigravityLane::BlockedByWeekly).then_some(100.0),
                None,
            ),
            Amount::Ended => (None, Some(ENDED.into())),
            Amount::QuotaUnits(total) => (None, Some(total.clone())),
            Amount::CreditBalance(credits) => return Window::balance_in_credits(*credits),
            Amount::TypeSafeTokens(usage) => return Window::typesafe_tokens(usage.clone()),
            Amount::Balance { currency, total } | Amount::Spent { currency, total } => {
                (None, Some(written(currency, total)))
            }
            Amount::Share {
                used,
                currency,
                total,
            } => (Some(*used), Some(written(currency, total))),
        };
        let mut window = Window::named(
            self.label.clone(),
            self.minutes,
            used,
            amount,
            self.resets_at,
        );
        if let Amount::Balance { currency, total }
        | Amount::Spent { currency, total }
        | Amount::Share {
            currency, total, ..
        } = &self.amount
        {
            window.money = Some((currency.clone(), total.clone()));
            window.spent = matches!(self.amount, Amount::Spent { .. });
        }
        if let Amount::AntigravityLane(lane) = self.amount {
            window.antigravity_lane = Some(lane);
        }
        window.end = self.end;
        window.spend_detail = self.spend_detail;
        window.note_only = self.note_only;
        window.foot = self.foot.clone();
        window
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Snapshot {
    pub rows: Vec<Reading>,
    pub observed: DateTime<Utc>,
    pub spending_enabled: Option<bool>,
    pub plan: Option<String>,
    pub notices: Vec<&'static str>,
    /// What is known about the accounts of the rows beside their plan.
    pub accounts: Vec<Account>,
    /// The address or the name of the account, only for this screen.
    pub name: Option<String>,
}

impl Snapshot {
    /// The reading in the shape the rest of the app shows, with its rows under their accounts.
    pub fn quota(&self, id: &str, max_age: TimeDelta) -> Quota {
        let mut accounts: Vec<Account> = Vec::new();
        let windows: Vec<_> = self
            .rows
            .iter()
            .map(|row| {
                let known = accounts.iter().position(|known| known.key == row.account);
                let owner = known.unwrap_or_else(|| {
                    let plan = self.plan.clone().or_else(|| {
                        if id != "volcengine" {
                            return None;
                        }
                        let (name, _) = row.label.split_once(" · ")?;
                        let same = self
                            .rows
                            .iter()
                            .filter(|other| other.account == row.account)
                            .all(|other| {
                                other
                                    .label
                                    .split_once(" · ")
                                    .is_some_and(|(label, _)| label == name)
                            });
                        (same && matches!(name, "Coding Plan" | "Agent Plan"))
                            .then(|| name.to_owned())
                    });
                    let mut known = self.accounts.iter();
                    let known = known.find(|own| own.key == row.account);
                    accounts.push(known.cloned().unwrap_or_else(|| Account {
                        key: row.account.clone(),
                        plan,
                        name: self.name.clone(),
                        ..Default::default()
                    }));
                    accounts.len() - 1
                });
                let mut window = row.window();
                window.length = window.length.or(usual_length(id, &row.label));
                window.owner = owner;
                window.detail.clone_from(&row.detail);
                if !row.local_details.is_empty() {
                    window.local_details = Some(row.local_details.as_slice().into());
                }
                window.credits = row.credits;
                window.spend.clone_from(&row.spend);
                window
            })
            .collect();
        let provider = Provider::find(id).expect("a known check");
        let mut quota = Quota::read(provider, self.observed, max_age, windows);
        quota.accounts = accounts;
        quota
    }
}

/// The length Javis gives a window whose name doesn't tell it. These providers count a month
/// as thirty days.
fn usual_length(provider: &str, label: &str) -> Option<TimeDelta> {
    let provider = Provider::find(provider)?.entry().id;
    match (provider, label) {
        ("alibaba" | "opencode" | "volcengine", "Monthly") | ("stepfun", "Credits") => {
            lasting(43_200.0)
        }
        ("notion", "Rolling") => lasting(360.0),
        _ => None,
    }
}

pub(super) fn parse(
    source: Source,
    bytes: &[u8],
    received: DateTime<Utc>,
) -> Result<Snapshot, Error> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    let (mut observed, mut spending_enabled, mut plan) = (received, None, None);
    let mut notices = Vec::new();
    let rows = match source {
        Source::OpenCode => {
            plan = Some("Go".into());
            opencode(&body)?
        }
        Source::Factory => factory(&body, received)?,
        Source::DeepSeek => {
            spending_enabled = Some(body["is_available"].as_bool().ok_or(Error::Invalid)?);
            plan = Some(PAY_AS_YOU_GO.into());
            deepseek(&body)?
        }
        Source::MimoBalance => {
            spending_enabled = Some(body["is_available"].as_bool().ok_or(Error::Invalid)?);
            mimo_balance(&body)?
        }
        Source::MimoPlanCn => mimo_plan(&body)?,
        Source::MiniMax | Source::MiniMaxCn => minimax(&body)?,
        Source::MiniMaxBalance => minimax_balance(&body, "USD")?,
        Source::MiniMaxBalanceCn => minimax_balance(&body, "CNY")?,
        Source::Kimi => coding::kimi(&body)?,
        Source::Cline => coding::cline(&body)?,
        Source::ZaiGlobal | Source::ZaiChina => {
            plan = zai_plan(&body);
            coding::glm(&body)?
        }
        Source::ZaiTeam => {
            plan = zai_plan(&body).or_else(|| Some("Team".into()));
            coding::glm(&body)?
        }
        Source::OpenRouterKey => {
            let key = &body["data"];
            plan = match (&key["is_management_key"], &key["is_free_tier"]) {
                (Value::Bool(true), _) => Some("Management".into()),
                (_, Value::Bool(true)) => Some("Free".into()),
                (_, Value::Bool(false)) => Some(PAY_AS_YOU_GO.into()),
                _ => None,
            };
            cloud::openrouter_key(&body, received)?
        }
        Source::OpenRouterCredits => cloud::openrouter_credits(&body)?,
        Source::Ollama => cloud::ollama(&body, &mut notices)?,
        Source::Vercel => cloud::vercel(&body)?,
        Source::Ark => cloud::ark(&body, &mut notices)?,
        Source::AlibabaToken(_) | Source::AlibabaCoding => {
            cloud::alibaba(&body, source == Source::AlibabaCoding)?
        }
        Source::Antigravity => antigravity(&body)?,
        Source::Grok => {
            plan = body["plan"].as_str().and_then(plan_name);
            vec![grok(&body)?]
        }
        Source::Muse => {
            let (rows, as_of) = muse(&body)?;
            observed = as_of.map_or(received, |at| at.min(received));
            plan = body["allowance"]["tier"].as_str().and_then(plan_name);
            rows
        }
        Source::Copilot
        | Source::OpenCodeLocal
        | Source::Hermes
        | Source::Kiro
        | Source::MiniMaxCode(_)
        | Source::AlibabaTeam
        | Source::KiroReport
        | Source::TypeSafeReport
        | Source::ThirdParty(_)
        | Source::Web(_) => {
            return Err(Error::Unavailable);
        }
    };
    if rows.is_empty() && spending_enabled != Some(false) {
        return Err(Error::Unavailable);
    }
    Ok(Snapshot {
        rows,
        observed,
        spending_enabled,
        plan,
        notices,
        accounts: Vec::new(),
        name: None,
    })
}

pub(super) fn typesafe_report(report: &str, observed: DateTime<Utc>) -> Result<Snapshot, Error> {
    #[derive(serde::Deserialize)]
    struct Report {
        billing: Billing,
    }

    #[derive(serde::Deserialize)]
    struct Billing {
        balance: f64,
        spent: f64,
        currency: Option<String>,
        #[serde(default)]
        credits: Value,
    }

    if report.len() > super::MAX_KEY_LENGTH {
        return Err(Error::TypeSafeReport);
    }
    let shape: Value = serde_json::from_str(report).map_err(|_| Error::TypeSafeReport)?;
    if !shape.get("billing").is_some_and(Value::is_object) {
        return Err(Error::TypeSafeReport);
    }
    let Report { billing } = serde_json::from_str(report).map_err(|_| Error::TypeSafeReport)?;
    if !billing.balance.is_finite()
        || !billing.spent.is_finite()
        || billing
            .currency
            .as_deref()
            .is_some_and(|value| !value.eq_ignore_ascii_case("USD"))
    {
        return Err(Error::TypeSafeReport);
    }
    // The first part of the credits that goes.
    let credits = billing.credits.as_array().into_iter().flatten();
    let left = credits.filter(|part| part["remaining"].as_f64().is_some_and(|left| left > 0.0));
    let ends = left.filter_map(|part| part["expiresAt"].as_str()?.parse().ok());
    let mut balance = usd("Credit balance", billing.balance);
    balance.resets_at = ends.filter(|end| *end > observed).min();
    balance.end = End::Expiry;
    Ok(Snapshot {
        rows: vec![balance, spent("Reported spend", billing.spent)],
        observed,
        spending_enabled: None,
        plan: None,
        notices: vec!["Imported from the pasted TypeSafe billing report."],
        accounts: Vec::new(),
        name: None,
    })
}

fn grok(body: &Value) -> Result<Reading, Error> {
    if body["status"] != "ok" {
        return Err(Error::Unavailable);
    }
    let label = match body["period"].as_str() {
        Some("weekly") => "Weekly",
        Some("monthly") => "Monthly",
        _ => return Err(Error::Invalid),
    };
    let used = body["usedPercent"].as_f64();
    let used = used.filter(|used| (0.0..=100.0).contains(used));
    let used = used.ok_or(Error::Invalid)?;
    Ok(meter(label, Amount::Used(used), iso(&body["resetsAt"])?))
}

/// Providers can report a little over 100% once a window is spent.
fn percentage(value: Option<f64>) -> Result<f64, Error> {
    value
        .filter(|n| n.is_finite())
        .map(|n| n.clamp(0.0, 100.0))
        .ok_or(Error::Invalid)
}

fn iso(value: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_str()
        .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
        .map(|time| Some(time.with_timezone(&Utc)))
        .ok_or(Error::Invalid)
}

fn epoch_ms(value: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    positive_epoch(value.as_i64()).map(Some)
}

fn positive_epoch(ms: Option<i64>) -> Result<DateTime<Utc>, Error> {
    ms.filter(|&time| time > 0)
        .and_then(DateTime::from_timestamp_millis)
        .ok_or(Error::Invalid)
}

pub(super) fn meter(
    label: impl Into<String>,
    amount: Amount,
    resets_at: Option<DateTime<Utc>>,
) -> Reading {
    Reading {
        label: label.into(),
        amount,
        resets_at,
        end: End::Reset,
        minutes: None,
        detail: None,
        local_details: Vec::new(),
        spend_detail: false,
        note_only: false,
        foot: None,
        credits: None,
        spend: None,
        account: None,
    }
}

pub(super) fn identify(mut rows: Vec<Reading>, account: Option<AccountIdentity>) -> Vec<Reading> {
    if let Some(account) = account {
        for row in &mut rows {
            row.account = Some(account.clone());
        }
    }
    rows
}

/// An amount as Javis writes it, with two decimals at most. Sums of fractions have more.
pub(super) fn shown(amount: f64) -> f64 {
    // Adding zero takes the sign from a negative one.
    (amount * 100.0).round() / 100.0 + 0.0
}

pub(in crate::windows) fn money(dollars: f64) -> String {
    let shown = format!("{dollars:.8}");
    if !shown.contains(|digit| matches!(digit, '1'..='9')) {
        return "0.00".into();
    }
    let trimmed = shown.trim_end_matches('0');
    let fraction = trimmed.split_once('.').map_or("", |(_, fraction)| fraction);
    if fraction.len() < 2 {
        format!("{dollars:.2}")
    } else {
        trimmed.into()
    }
}

pub(super) fn usd(label: &'static str, dollars: f64) -> Reading {
    balance(label, "USD", dollars)
}

pub(super) fn spent(label: &'static str, dollars: f64) -> Reading {
    let (currency, total) = ("USD".into(), money(dollars));
    meter(label, Amount::Spent { currency, total }, None)
}

pub(super) fn balance(label: &str, currency: &str, total: f64) -> Reading {
    let currency = currency.into();
    let total = money(total);
    meter(label, Amount::Balance { currency, total }, None)
}

pub(super) fn field<'a>(row: &'a Value, fields: &[&str]) -> &'a Value {
    fields
        .iter()
        .filter_map(|&field| row.get(field))
        .find(|value| !value.is_null() && *value != "")
        .unwrap_or(&Value::Null)
}

pub(super) fn epoch_seconds_or_millis(timestamp: f64) -> Option<DateTime<Utc>> {
    let milliseconds = if timestamp < 20_000_000_000.0 {
        timestamp * 1000.0
    } else {
        timestamp
    };
    (milliseconds > 0.0)
        .then(|| DateTime::from_timestamp_millis(milliseconds as i64))
        .flatten()
}

const WINDOWS: [(&str, &str); 3] = [
    ("fiveHour", "5-hour"),
    ("weekly", "Weekly"),
    ("monthly", "Monthly"),
];

fn opencode(body: &Value) -> Result<Vec<Reading>, Error> {
    ["rolling", "weekly", "monthly"]
        .into_iter()
        .zip(WINDOWS)
        .filter(|(name, _)| *name != "monthly" || !body["usage"]["monthly"].is_null())
        .map(|(name, (_, label))| {
            let row = &body["usage"][name];
            if !matches!(row["status"].as_str(), Some("ok" | "rate-limited")) {
                return Err(Error::Invalid);
            }
            let reset = iso(&row["resetsAt"])?.ok_or(Error::Invalid)?;
            Ok(meter(
                label,
                Amount::Used(percentage(row["percent"].as_f64())?),
                Some(reset),
            ))
        })
        .collect()
}

fn factory(body: &Value, received: DateTime<Utc>) -> Result<Vec<Reading>, Error> {
    match (
        body["usesTokenRateLimitsBilling"].as_bool(),
        body["hasActiveSubscription"].as_bool(),
    ) {
        (Some(false), _) | (_, Some(false)) => return Ok(Vec::new()),
        (Some(true), _) => (),
        _ => return Err(Error::Invalid),
    }
    let mut rows = Vec::new();
    for (pool, name) in [("standard", "Standard"), ("core", "Droid Core")] {
        if pool == "core" && body["limits"][pool].is_null() {
            continue;
        }
        for (window, label) in WINDOWS {
            let row = &body["limits"][pool][window];
            if row.is_null() {
                continue;
            }
            let amount = match row["unlimited"].as_bool() {
                Some(true) => Amount::Unlimited,
                _ => Amount::Used(percentage(row["usedPercent"].as_f64())?),
            };
            let reset = if let Some(absolute) = reset_at(&row["windowEnd"])? {
                Some(absolute)
            } else {
                row["secondsRemaining"]
                    .as_i64()
                    .filter(|seconds| *seconds > 0)
                    .and_then(chrono::TimeDelta::try_seconds)
                    .and_then(|seconds| received.checked_add_signed(seconds))
            };
            rows.push(meter(format!("{name} · {label}"), amount, reset));
        }
    }
    if body["canManageOverage"].as_bool() == Some(true)
        && let Some(cents) = body["extraUsageBalanceCents"].as_u64()
    {
        rows.push(meter(
            "Prepaid extra usage",
            Amount::Balance {
                currency: "USD".into(),
                total: format!("{}.{:02}", cents / 100, cents % 100),
            },
            None,
        ));
    }
    Ok(rows)
}

fn is_decimal(value: &str) -> bool {
    let value = value.strip_prefix('-').unwrap_or(value);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    value.len() <= 44
        && value.split_once('.').map_or_else(
            || digits(value),
            |(whole, fraction)| digits(whole) && digits(fraction),
        )
}

pub(super) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| {
            let text = value.as_str()?;
            is_decimal(text).then(|| text.parse().ok()).flatten()
        })
        .filter(|value| value.is_finite())
}

fn deepseek(body: &Value) -> Result<Vec<Reading>, Error> {
    let balances = body["balance_infos"].as_array().ok_or(Error::Invalid)?;
    if balances.len() > 16 {
        return Err(Error::Invalid);
    }
    // Only the currency with the most money in it, as in Token Monitor.
    let rank = |row: &&Value| {
        let total = number(&row["total_balance"]).unwrap_or(0.0).max(0.0);
        (total, row["currency"] == "USD")
    };
    let funded = balances
        .iter()
        .rev()
        .max_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap_or(Ordering::Equal));
    funded
        .into_iter()
        .map(|row| {
            let total = &row["total_balance"];
            let mut balance = balance_row("Available balance", &row["currency"], total)?;
            // A gift can run out without being used.
            balance.spend = number(&row["topped_up_balance"]).map(|paid| Spend {
                currency: row["currency"].as_str().unwrap_or_default().into(),
                counter: Some(Counter::Left(paid)),
                ..Spend::default()
            });
            Ok(balance)
        })
        .collect()
}

/// The money beside a GLM plan, and everything spent from it.
pub(super) fn cash(body: &Value, currency: &str) -> Option<Reading> {
    let data = &body["data"];
    let mut row = balance(
        "Balance",
        currency,
        number(&data["availableBalance"])?.max(0.0),
    );
    row.spend = number(&data["totalSpendAmount"]).map(|spent| Spend {
        currency: currency.into(),
        counter: Some(Counter::Spent(spent)),
        ..Spend::default()
    });
    Some(row)
}

fn balance_row(label: &str, currency: &Value, total: &Value) -> Result<Reading, Error> {
    let currency = currency
        .as_str()
        .filter(|code| code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()))
        .ok_or(Error::Invalid)?;
    let total = total
        .as_str()
        .filter(|value| is_decimal(value))
        .ok_or(Error::Invalid)?;
    Ok(meter(
        label,
        Amount::Balance {
            currency: currency.into(),
            total: total.into(),
        },
        None,
    ))
}

fn mimo_balance(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["object"] != "balance" {
        return Err(Error::Invalid);
    }
    let [balance] = body["balance_infos"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid)?
    else {
        return Err(Error::Invalid);
    };
    let currency = &balance["currency"];
    Ok(vec![
        balance_row(
            "Balance before frozen funds",
            currency,
            &balance["total_available"],
        )?,
        balance_row("Frozen balance", currency, &balance["frozen_balance"])?,
    ])
}

fn mimo_plan(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["object"] != "token_plan" {
        return Err(Error::Invalid);
    }
    let period = &body["period"];
    let date = |key| {
        period[key]
            .as_str()
            .and_then(|value| NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").ok())
            .map(|date| date.and_utc())
            .ok_or(Error::Invalid)
    };
    let start = date("start_at")?;
    let end = date("end_at")?;
    let quota = &body["quota"];
    let total = quota["total_credits"].as_u64().ok_or(Error::Invalid)?;
    let used = quota["used_credits"].as_u64().ok_or(Error::Invalid)?;
    let remaining = quota["remaining_credits"].as_u64().ok_or(Error::Invalid)?;
    if start >= end || remaining != total.saturating_sub(used) {
        return Err(Error::Invalid);
    }
    let amount = if total == 0 {
        Amount::Balance {
            currency: "Credits".into(),
            total: remaining.to_string(),
        }
    } else {
        Amount::Used((used.min(total) as f64 / total as f64) * 100.0)
    };
    let mut row = meter("Token Plan credits", amount, Some(end));
    row.detail = Some(format!(
        "{used} of {total} credits used · {remaining} remaining"
    ));
    Ok(vec![row])
}

fn minimax_status(body: &Value) -> Result<(), Error> {
    let status = &body["base_resp"]["status_code"];
    match integer(status) {
        Some(0) => Ok(()),
        None if status.is_null() => Ok(()),
        Some(1004) => Err(Error::Unauthorized),
        _ => Err(Error::Unavailable),
    }
}

/// What can still be spent, which includes vouchers.
fn minimax_balance(body: &Value, currency: &str) -> Result<Vec<Reading>, Error> {
    minimax_status(body)?;
    let total = number(&body["available_amount"]).ok_or(Error::Invalid)?;
    Ok(vec![balance("Balance", currency, total)])
}

fn minimax(body: &Value) -> Result<Vec<Reading>, Error> {
    minimax_status(body)?;
    let Some(items) = body["data"]["model_remains"]
        .as_array()
        .or_else(|| body["model_remains"].as_array())
    else {
        return Err(Error::Invalid);
    };
    let Some(general) = items.iter().find(|row| row["model_name"] == "general") else {
        return Ok(Vec::new());
    };
    let mut rows = Vec::new();
    let number = |value: &Value| value.as_f64().or_else(|| value.as_str()?.parse().ok());
    for (prefix, label, reset_field) in [
        ("current_interval", "5-hour", "end_time"),
        ("current_weekly", "Weekly", "weekly_end_time"),
    ] {
        let remaining = &general[format!("{prefix}_remaining_percent")];
        if remaining.is_null() {
            continue;
        }
        let remaining = percentage(number(remaining))?;
        if number(&general[format!("{prefix}_status")]) == Some(3.0) && remaining == 100.0 {
            continue;
        }
        let reset = reset_at(&general[reset_field])?;
        rows.push(meter(label, Amount::Used(100.0 - remaining), reset));
    }
    Ok(rows)
}

fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn reset_at(value: &Value) -> Result<Option<DateTime<Utc>>, Error> {
    let Some(seconds_or_ms) = integer(value) else {
        return iso(value);
    };
    let ms = if seconds_or_ms < 1_000_000_000_000 {
        seconds_or_ms.checked_mul(1000)
    } else {
        Some(seconds_or_ms)
    };
    positive_epoch(ms).map(Some)
}

const PAY_AS_YOU_GO: &str = "Pay-as-you-go";

/// The answer about the limits names the plan in one of these fields.
fn zai_plan(body: &Value) -> Option<String> {
    let fields = [
        "planName",
        "plan_name",
        "packageName",
        "package_name",
        "plan",
        "plan_type",
        "planType",
        "level",
    ];
    let mut names = fields.iter().filter_map(|key| body["data"][key].as_str());
    let name = names.find_map(plan_name)?;
    let words = name.split_whitespace();
    let words = words.map(|word| match word.to_ascii_lowercase().as_str() {
        "glm" => "GLM",
        "zai" | "z.ai" => "Z.ai",
        _ => word,
    });
    Some(words.collect::<Vec<_>>().join(" "))
}

/// `pro_trial` as `Pro Trial`. A name from a provider is shown, so it has to be short.
pub(super) fn plan_name(name: &str) -> Option<String> {
    let words = name.split(['_', '-', ' ']).filter(|word| !word.is_empty());
    let words = words.map(|word| {
        let mut letters = word.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        first.chain(letters).collect::<String>()
    });
    let name = words.collect::<Vec<_>>().join(" ");
    let shown = !name.is_empty() && name.len() <= 80 && !has_address(&name);
    let shown = shown && !name.chars().any(char::is_control);
    shown.then_some(name)
}

/// The address or the name of an account from an answer.
pub(super) fn person(value: &Value) -> Option<String> {
    let name = value.as_str()?.trim();
    let shown = !name.is_empty() && name.len() <= 254 && !name.chars().any(char::is_control);
    shown.then(|| name.to_owned())
}

pub(super) fn label(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.trim().is_empty() && value.len() <= 160 && !value.chars().any(char::is_control)
    })
}

fn bucket_kind(bucket: &Value) -> Kind {
    ["window", "id"]
        .into_iter()
        .filter_map(|key| bucket[key].as_str())
        .map(|name| {
            let name = name.trim().to_ascii_lowercase().replace('_', "-");
            let name = name.strip_suffix(" limit").unwrap_or(&name);
            let kind = Kind::from_name(name);
            if kind != Kind::Other {
                kind
            } else if name.ends_with("-weekly") {
                Kind::Weekly
            } else if ["session", "5h", "5-hour", "five hour", "five-hour"]
                .into_iter()
                .any(|alias| {
                    name == alias
                        || name
                            .strip_suffix(alias)
                            .is_some_and(|base| base.ends_with('-'))
                })
            {
                Kind::Session
            } else {
                Kind::Other
            }
        })
        .find(|kind| *kind != Kind::Other)
        .unwrap_or(Kind::Other)
}

fn antigravity(body: &Value) -> Result<Vec<Reading>, Error> {
    if body["status"] != "SUCCESS"
        || body["num_turns"].as_u64() != Some(0)
        || !matches!(&body["conversation_id"], Value::Null | Value::String(_))
        || body["conversation_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    {
        return Err(Error::Invalid);
    }
    let groups = body["command"]["data"]["groups"]
        .as_array()
        .ok_or(Error::Invalid)?;
    let mut rows = Vec::new();
    let disabled = |bucket: &Value| bucket["disabled"].as_bool() == Some(true);
    for group in groups {
        let name = label(&group["name"]).ok_or(Error::Invalid)?;
        let buckets = group["buckets"].as_array().ok_or(Error::Invalid)?;
        // While the weekly quota is spent, the service turns the five-hour one off and says so.
        let spent = buckets.iter().any(|bucket| {
            bucket_kind(bucket) == Kind::Weekly
                && !disabled(bucket)
                && bucket["remaining_fraction"].as_f64() == Some(0.0)
        });
        for bucket in buckets {
            let kind = bucket_kind(bucket);
            let blocked = spent
                && disabled(bucket)
                && kind == Kind::Session
                && bucket["description"]
                    .as_str()
                    .is_some_and(|note| note.starts_with(ANTIGRAVITY_WEEKLY_BLOCK));
            let amount = match bucket["remaining_fraction"]
                .as_f64()
                .filter(|_| !disabled(bucket))
            {
                Some(remaining) => Amount::Used(100.0 - percentage(Some(remaining * 100.0))?),
                None if blocked => Amount::AntigravityLane(AntigravityLane::BlockedByWeekly),
                None if matches!(kind, Kind::Session | Kind::Weekly) => {
                    Amount::AntigravityLane(AntigravityLane::Unavailable)
                }
                None => continue,
            };
            if rows.len() == 64 {
                return Err(Error::Invalid);
            }
            let window = label(&bucket["window"])
                .or_else(|| label(&bucket["id"]))
                .ok_or(Error::Invalid)?;
            let window = match kind {
                Kind::Session if Kind::from_name(window) != kind => "5-hour",
                Kind::Weekly if Kind::from_name(window) != kind => "Weekly",
                _ => window,
            };
            // A bad timestamp leaves this reading without a reset date.
            let reset = iso(&bucket["reset_time"]).ok().flatten();
            rows.push(meter(format!("{name} · {window}"), amount, reset));
        }
    }
    if !rows.iter().any(|row| matches!(row.amount, Amount::Used(_))) {
        rows.clear();
    }
    Ok(rows)
}

fn muse(body: &Value) -> Result<(Vec<Reading>, Option<DateTime<Utc>>), Error> {
    if body["schemaVersion"].as_u64() != Some(1) {
        return Err(Error::Invalid);
    }
    let allowance = body.get("allowance").ok_or(Error::Invalid)?;
    if allowance.is_null() {
        return Ok((Vec::new(), None));
    }
    if !allowance.is_object() {
        return Err(Error::Invalid);
    }
    let mut rows = Vec::new();
    for (key, label) in [("window", "Session"), ("weekly", "Weekly")] {
        let row = &allowance[key];
        if row.is_null() {
            continue;
        }
        let used = row["usedPercent"]
            .as_f64()
            .filter(|n| (0.0..=100.0).contains(n))
            .ok_or(Error::Invalid)?;
        let mut reading = meter(label, Amount::Used(used), epoch_ms(&row["resetsAtMs"])?);
        if !row["windowDurationMins"].is_null() {
            reading.minutes = Some(
                row["windowDurationMins"]
                    .as_f64()
                    .filter(|n| *n > 0.0)
                    .ok_or(Error::Invalid)?,
            );
        }
        rows.push(reading);
    }
    Ok((rows, epoch_ms(&allowance["asOfMs"])?))
}
