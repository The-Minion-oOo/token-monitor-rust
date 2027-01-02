//! The limits this computer shares through a Hub, and those the Hub has from the others.
//! A reading goes out without a credential, an address or a name someone typed.

use super::currency;
use super::hub_receiver::{AccountIdentity, AccountProvider};
use super::limit_providers::OPENAI;
use super::limit_readings::{
    ANTIGRAVITY_WEEKLY_BLOCK, Account, AntigravityLane, Credits, ENDED, End, Foot, Kind, Origin,
    Provider, Quota, Spend, State, Status, TypeSafeUsage, Window, antigravity_group,
};
use super::tool_limits::OPENCODE_LOCAL;
use crate::hub::limits::{SharedLimits, instant};
use crate::hub::shared_settings::has_address;
use crate::hub::{Hub, LOCAL_DEVICE_ID};
use chrono::{DateTime, Local, SecondsFormat, TimeDelta, Utc};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A Hub takes a reading for old after ten minutes, so it hears again before that.
const AGAIN: Duration = Duration::from_secs(5 * 60);
/// How long a reading counts after the Hub last called it current.
const MAX_AGE: TimeDelta = TimeDelta::minutes(60);
const SOURCES: [&str; 6] = ["OAuth", "CLI", "Web", "RPC", "Local", "API"];
/// The checks of third-party services, here and in the desktop app.
const SERVICES: [(&str, &str); 4] = [
    ("newapi-account", "newapi-account"),
    ("newapi-key", "newapi-token"),
    ("sub2api", "sub2api"),
    ("custom-balance", "custom"),
];

#[derive(Default)]
pub(super) struct Shared {
    own: Option<Vec<State>>,
    written: Value,
    /// When a change was last reported.
    told: Option<Instant>,
    hosted: Feed,
    /// Whether the Hub of this app got what was spent.
    hosted_spend: bool,
    connected: Feed,
}

/// The limits of one Hub.
#[derive(Default)]
struct Feed {
    limits: SharedLimits,
    own: Vec<String>,
    rows: Vec<State>,
    notices: Vec<Notice>,
}

impl Feed {
    fn follow(&mut self, limits: Option<&SharedLimits>, own: &[&str]) {
        let none = SharedLimits::default();
        let limits = limits.unwrap_or(&none);
        if self.limits != *limits || self.own.iter().map(String::as_str).ne(own.iter().copied()) {
            self.limits = limits.clone();
            self.own = own.iter().map(|id| (*id).into()).collect();
            self.rows = read(limits, own);
            self.notices = others(limits, own)
                .filter_map(|row| Notice::read(row, limits))
                .collect();
        }
    }
}

/// An action on the computer that made a reading. These rows carry no quota.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Notice {
    pub provider: &'static str,
    pub text: &'static str,
    pub device: Option<String>,
}

impl Notice {
    fn read(row: &Value, limits: &SharedLimits) -> Option<Self> {
        let id = row["sourceDeviceId"].as_str().filter(|id| !id.is_empty())?;
        if row["stale"] == true {
            return None;
        }
        let (provider, text) = Self::action(row)?;
        Some(Self {
            provider,
            text,
            device: limits.devices.get(id).cloned(),
        })
    }

    fn action(row: &Value) -> Option<(&'static str, &'static str)> {
        Some(
            match (
                row["provider"].as_str()?,
                row["status"].as_str()?,
                row["actionRequired"].as_str()?,
                row["source"].as_str()?,
            ) {
                ("antigravity", "unauthorized", "accountVerification", "oauth") => {
                    ("antigravity", "Open Antigravity to verify")
                }
                ("workbuddy", "notConfigured", "appSessionEncrypted", "local" | "api") => {
                    ("workbuddy", "Encrypted by app")
                }
                _ => return None,
            },
        )
    }
}

impl Shared {
    /// Takes over what this computer read. Returns whether a Hub has to hear of it, which is after
    /// a change or before the last reading gets old there.
    pub(super) fn update(&mut self, own: &[State], computer: &str, interval: Duration) -> bool {
        if self.own.as_deref() == Some(own) {
            return false;
        }
        self.own = Some(own.to_vec());
        let written = write(own, computer, interval);
        let told = self.told.filter(|told| told.elapsed() < AGAIN);
        let changed = told.is_none() || timeless(&self.written) != timeless(&written);
        self.written = written;
        if changed {
            self.told = Some(Instant::now());
        }
        changed
    }

    /// The limits for an upload. A computer that read none yet doesn't say that it has none.
    /// What was spent goes along only with `spend`, which is a choice of its own for each Hub.
    pub(super) fn upload(&self, spend: bool) -> Option<Value> {
        self.own.as_ref()?;
        let mut limits = self.written.clone();
        let rows = limits["providers"].as_array_mut().into_iter().flatten();
        for row in rows.filter_map(Value::as_object_mut) {
            if !spend {
                row.shift_remove("balance");
            }
            if let Some(windows) = row.get_mut("windows").and_then(Value::as_array_mut) {
                if !spend {
                    windows.retain(|window| window["metric"] != "spend");
                }
                for window in windows.iter_mut().filter_map(Value::as_object_mut) {
                    if let Some(detail) = window.shift_remove("spendDetail")
                        && spend
                    {
                        window.insert("detail".into(), detail);
                    }
                }
            }
        }
        limits["updatedAt"] = stamp(Utc::now()).into();
        Some(limits)
    }

    /// Gives them to the Hub of this app when they changed or it needs them again.
    pub(super) fn host(&mut self, hub: Option<&mut Hub>, changed: bool, spend: bool) {
        let changed = std::mem::replace(&mut self.hosted_spend, spend) != spend || changed;
        let due = |hub: &Hub| hub.limits_at.is_none_or(|at| at.elapsed() >= AGAIN);
        if let Some(hub) = hub.filter(|hub| changed || due(hub))
            && let Some(limits) = self.upload(spend)
        {
            hub.share_limits(limits);
            hub.limits_at = Some(Instant::now());
        }
    }

    /// Adds the accounts of the other computers. `states` are this computer's.
    pub(super) fn add_others(
        &mut self,
        states: Vec<State>,
        hub: Option<&Hub>,
        connected: Option<&SharedLimits>,
        computer: &str,
    ) -> Vec<State> {
        self.hosted
            .follow(hub.map(Hub::limits).as_ref(), &[computer, LOCAL_DEVICE_ID]);
        // Another computer with this app calls itself by the same name in its own Hub.
        self.connected.follow(connected, &[computer]);
        let others = self.hosted.rows.iter().chain(&self.connected.rows);
        combine(states, others, Utc::now())
    }

    pub(super) fn dashboard_states(
        &self,
        scope: &super::dashboard_window::DeviceState,
        limits: Option<&SharedLimits>,
    ) -> Vec<State> {
        let remote = limits.into_iter().flat_map(|limits| {
            let rows = limits.rows.as_array().into_iter().flatten();
            rows.filter_map(|row| {
                let device = row["sourceDeviceId"].as_str()?;
                scope.peers().any(|peer| peer.id == device).then_some(())?;
                read_account(row, limits)
            })
        });
        let remote: Vec<_> = remote.collect();
        let own = if scope.local_usage() {
            self.own.as_deref().unwrap_or_default()
        } else {
            &[]
        };
        let mut states = combine(own.to_vec(), remote.iter(), Utc::now());
        states.extend(remote.into_iter().filter(|state| {
            own.iter()
                .all(|own| own.provider.entry().id != state.provider.entry().id)
        }));
        states.sort_by_key(|state| state.provider.entry().id);
        states
    }

    /// The other computers with readings of a provider.
    pub(super) fn devices(&self, id: &str) -> Vec<&str> {
        let others = self.hosted.rows.iter().chain(&self.connected.rows);
        let own = others.filter(|state| state.provider.entry().id == id);
        let accounts = own.filter_map(|state| state.quota.as_ref()?.accounts.first());
        let names = accounts.filter_map(|account| account.origin.as_ref()?.device.as_deref());
        names
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub(super) fn notices(&self) -> Vec<&Notice> {
        let mut notices: Vec<_> = self
            .hosted
            .notices
            .iter()
            .chain(&self.connected.notices)
            .collect();
        notices.sort_unstable();
        notices.dedup();
        notices
    }
}

/// The limits without the times they were read at.
fn timeless(limits: &Value) -> Value {
    let mut limits = limits.clone();
    let rows = limits["providers"].as_array_mut().into_iter().flatten();
    for row in rows.filter_map(Value::as_object_mut) {
        row.shift_remove("updatedAt");
    }
    limits
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Text that is safe to share: short and without an address.
fn plain(text: &str, limit: usize) -> &str {
    if has_address(text) || text.chars().count() > limit {
        return "";
    }
    text
}

fn write(states: &[State], computer: &str, interval: Duration) -> Value {
    let mut rows = Vec::new();
    let mut several = Vec::new();
    for own in states.chunk_by(|a, b| a.provider.entry().id == b.provider.entry().id) {
        let id = own[0].provider.entry().id;
        if id == OPENAI {
            continue;
        }
        let first = rows.len();
        for state in own {
            let quotas: Vec<_> = state.quota.iter().flat_map(Quota::by_account).collect();
            let missing = quotas.is_empty().then_some(None);
            for (index, quota) in quotas.iter().map(Some).chain(missing).enumerate() {
                let Some(mut row) = write_account(state, quota) else {
                    continue;
                };
                // Which account it is isn't known, only that it is one of this computer.
                let place = format!("{:?}/{index}", state.account);
                let parts = ["device", id, computer, state.provider.id(), &place];
                row["ownKey"] = own_key(&parts).into();
                rows.push(row);
            }
        }
        let own = &mut rows[first..];
        let many = own.len() > 1;
        for row in own {
            let key = row
                .as_object_mut()
                .and_then(|row| row.shift_remove("ownKey"));
            if many && row["accountKey"] == "" && row["status"] != "notConfigured" {
                row["accountKey"] = key.unwrap_or_default();
            }
        }
        if many {
            several.push(id);
        }
    }
    json!({
        "refreshMs": interval.as_millis() as u64,
        "multiAccountProviders": several,
        "providers": rows,
    })
}

/// Accounts of WorkBuddy in China and elsewhere are told apart by their region.
const WORKBUDDY: [(&str, &str); 2] = [("workbuddy", "cn"), ("workbuddy-international", "ai")];

/// What the desktop app calls the two balances and the cap of a Vercel key.
const VERCEL: [(&str, &str); 3] = [
    ("Token Pass", "vercel-token-pass"),
    ("5-hour", "vercel-token-pass-5h"),
    ("Gateway Credits", "vercel-gateway-balance"),
];

pub(super) fn own_key(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    format!("sha256:{:x}", hash.finalize())
}

fn write_account(state: &State, quota: Option<&Quota>) -> Option<Value> {
    let status = match state.status {
        // The last good reading goes along with why there is no newer one.
        Status::Ready | Status::Idle | Status::Pending if quota.is_some() => "ok",
        Status::Ready | Status::Idle | Status::Pending => return None,
        Status::SignedOut | Status::ClineSignedOut | Status::Rejected => "unauthorized",
        Status::NotSetUp | Status::AppSessionEncrypted => "notConfigured",
        Status::RateLimited => "rateLimited",
        Status::Unavailable | Status::Locked => "unavailable",
    };
    let id = state.provider.id();
    let account = quota.and_then(|quota| quota.accounts.first());
    let key = account.and_then(|account| account.key.as_ref());
    let entry = state.provider.entry().id;
    let plan = account.and_then(|account| account.plan.as_deref());
    let mut windows: Vec<_> = quota
        .iter()
        .flat_map(|quota| &quota.windows)
        // That a plan ran out stays on this computer.
        .filter(|window| window.amount.as_deref() != Some(ENDED) && window.typesafe_usage.is_none())
        .map(|window| window_wire(window, entry))
        .collect();
    if let Some(credits) = account.and_then(|account| account.credits.as_deref()) {
        let mut window = json!({
            "kind":"billing", "metric":"credits", "label":"Credits", "currency":"CREDITS",
            "showMeter":false,
        });
        amount(&mut window, credits);
        windows.push(window);
    }
    let mut row = json!({
        "provider": state.provider.entry().id,
        "accountKey": key.map_or("", |key| &key.key),
        "accountLabel": plain(plan.unwrap_or_default(), 64),
        "status": status,
        "source": state.provider.source().to_lowercase(),
        "windows": windows,
    });
    if status == "notConfigured" && state.status == Status::AppSessionEncrypted {
        row["actionRequired"] = "appSessionEncrypted".into();
        row["source"] = "local".into();
    }
    if let Some(quota) = quota {
        row["updatedAt"] = stamp(quota.checked).into();
    }
    let mut spent = quota.iter().flat_map(|quota| &quota.windows);
    if let Some((own, spend)) = spent.find_map(|own| Some((own, own.spend.as_ref()?))) {
        let total = own.money.as_ref().map(|(_, total)| total.parse::<f64>());
        let month = Local::now().format("%Y-%m").to_string();
        let since = spend.since.map(|since| since.with_timezone(&Local));
        row["balance"] = json!({
            "amount": total.and_then(Result::ok),
            "currency": spend.currency.to_uppercase(),
            "todaySpend": spend.today,
            "weekSpend": spend.week,
            "monthSpend": spend.month,
            "allTimeSpend": spend.total,
            "trackingSince": spend.since.map(stamp),
            "monthSinceTracking": since.is_some_and(|own| own.format("%Y-%m").to_string() == month),
        });
    }
    if let Some((account, resets)) = account.and_then(|own| Some((own, own.reset_credits?))) {
        row["resetCredits"] = json!({"availableCount": resets});
        let ends: Vec<_> = account.reset_ends.iter().copied().map(stamp).collect();
        if let Some(first) = ends.first() {
            row["resetCredits"]["nextExpiresAt"] = first.as_str().into();
            row["resetCredits"]["expirations"] = ends.into();
        }
    }
    if id.ends_with("-cn") {
        row["region"] = "cn".into();
    }
    if let Some((_, region)) = WORKBUDDY.iter().find(|(own, _)| *own == id) {
        row["region"] = (*region).into();
    }
    if let Some((_, adapter)) = SERVICES.iter().find(|(own, _)| *own == id) {
        row["adapterId"] = (*adapter).into();
    }
    Some(row)
}

fn amount(window: &mut Value, text: &str) {
    match text.parse::<f64>() {
        Ok(amount) => window["remaining"] = json!(amount),
        Err(_) if text == "∞" => window["detail"] = "Unlimited".into(),
        Err(_) => (),
    }
}

#[cfg(test)]
fn write_window(window: &Window) -> Value {
    window_wire(window, "")
}

fn window_wire(window: &Window, provider: &str) -> Value {
    let kind = match window.kind {
        Kind::Session => "session",
        Kind::Daily => "daily",
        Kind::Weekly => "weekly",
        Kind::Billing | Kind::Other => "billing",
    };
    // The kind names a usual window of Codex or Claude, and its pool comes before that.
    let usual = matches!(window.minutes, 300 | 1440 | 10080 | 43200);
    let period = crate::tray_quota::duration_label(window.minutes);
    let label = if window.extra && window.minutes > 0 {
        window.additional_name().unwrap_or_default()
    } else {
        window
            .label
            .strip_suffix(&period)
            .filter(|_| usual)
            .map_or(window.label.as_str(), str::trim_end)
    };
    // A Hub drops a longer name, so the start of it is better.
    let label: String = label.replace(" · ", " ").chars().take(32).collect();
    let mut row = json!({"kind": kind, "label": plain(&label, 32)});
    if let Some(lane) = window
        .antigravity_lane
        .filter(|lane| *lane != AntigravityLane::Unreported)
    {
        row["showMeter"] = false.into();
        if lane == AntigravityLane::BlockedByWeekly {
            row["resetDescription"] = ANTIGRAVITY_WEEKLY_BLOCK.into();
        }
    } else if let Some(used) = window.used {
        row["usedPercent"] = json!(used);
    }
    if let Some(reset) = window.reset {
        row["resetsAt"] = stamp(reset).into();
        if window.end != End::Reset {
            row["boundaryKind"] = window.end.name().into();
        }
    }
    if let Some(length) = window.length {
        row["windowMinutes"] = json!(length.num_seconds() as f64 / 60.0);
    }
    if let Some(detail) = &window.detail {
        let key = if window.spend_detail {
            "spendDetail"
        } else {
            "detail"
        };
        row[key] = plain(detail, 96).into();
    }
    if window.extra {
        row["additional"] = true.into();
    }
    if window.note_only {
        row["showMeter"] = false.into();
    }
    if let Some(credits) = window.credits.filter(|_| provider != "trae") {
        row["metric"] = "credits".into();
        row["currency"] = "CREDITS".into();
        row["used"] = json!(credits.used);
        row["limit"] = json!(credits.limit);
        row["remaining"] = json!(credits.left);
    } else if let Some(balance) = window.credit_balance {
        row["metric"] = "credits".into();
        row["currency"] = "CREDITS".into();
        row["remaining"] = json!(balance);
    } else if let Some((currency, total)) = &window.money {
        row["currency"] = currency.to_uppercase().into();
        if window.spent {
            row["metric"] = "spend".into();
            row["used"] = json!(total.parse::<f64>().ok());
        } else {
            row["metric"] = "credits".into();
            amount(&mut row, total);
        }
    } else if let Some(text) = &window.amount {
        amount(&mut row, text);
    }
    let own = VERCEL.iter().find(|(name, _)| *name == window.label);
    if let Some((_, id)) = own.filter(|_| provider == "vercel") {
        row["limitId"] = (*id).into();
        if let Some(Foot::Money {
            used,
            limit,
            currency,
        }) = &window.foot
        {
            row["metric"] = "credits".into();
            row["currency"] = currency.as_str().into();
            row["used"] = json!(used);
            row["limit"] = json!(limit);
            row["remaining"] = json!((limit - used).max(0.0));
        } else if window.money.is_some() {
            row["showMeter"] = false.into();
        }
    }
    row
}

/// The readings of all devices but `own`, which are this computer.
fn read(limits: &SharedLimits, own: &[&str]) -> Vec<State> {
    others(limits, own)
        .filter_map(|row| read_account(row, limits))
        .collect()
}

fn others<'a>(limits: &'a SharedLimits, own: &[&str]) -> impl Iterator<Item = &'a Value> {
    let rows = limits.rows.as_array().into_iter().flatten();
    rows.filter(move |row| {
        let device = row["sourceDeviceId"].as_str().unwrap_or_default();
        !own.contains(&device)
    })
}

fn read_account(row: &Value, limits: &SharedLimits) -> Option<State> {
    if Notice::action(row).is_some() {
        return None;
    }
    let text = |key: &str| row[key].as_str().filter(|text| !text.is_empty());
    let id = text("provider")?;
    let service = SERVICES
        .iter()
        .find(|(_, adapter)| Some(*adapter) == text("adapterId"));
    let provider = Provider::find(id).filter(|provider| provider.entry().id == id);
    let provider = match service {
        Some((own, _)) if id == "thirdparty" => Provider::find(own),
        _ if id == "workbuddy" && text("region") == Some("ai") => {
            Provider::find("workbuddy-international")
        }
        _ if id == "muse" && text("source") == Some("web") => Provider::find("muse-web"),
        _ => provider.or_else(|| {
            let entry = super::limit_providers::find(id).filter(|entry| entry.id == id)?;
            Provider::find(entry.adapters.first()?)
        }),
    }?;
    let mut account = Account {
        key: text("accountKey").and_then(|key| {
            Some(AccountIdentity {
                provider: AccountProvider::find(id)?,
                key: key.to_owned(),
            })
        }),
        plan: text("planLabel")
            .or_else(|| text("accountLabel"))
            .map(Into::into),
        credits: None,
        reset_credits: row["resetCredits"]["availableCount"].as_u64(),
        reset_ends: reset_ends(&row["resetCredits"]),
        name: None,
        origin: None,
    };
    let mut windows = Vec::new();
    let source = row["windows"].as_array().map_or(&[][..], Vec::as_slice);
    for window in source {
        if window["currency"] == "CREDITS" && window["label"] == "Credits" && id == "codex" {
            let left = remaining(window);
            account.credits = left.map(|left| left.replace("Credits ", ""));
        } else {
            let mut read = read_window(provider, window);
            if let Some(read) = &mut read
                && !read.spent
                && window["metric"] == "credits"
                && window["currency"] == row["balance"]["currency"]
            {
                read.spend = read_spend(&row["balance"]);
            }
            if let Some(read) = &mut read
                && read.antigravity_lane == Some(AntigravityLane::Unavailable)
                && antigravity_weekly_blocked(read, window, source)
            {
                read.antigravity_lane = Some(AntigravityLane::BlockedByWeekly);
                read.used = Some(100.0);
            }
            windows.extend(read);
        }
    }
    if row["balance"]["planStatus"] == "expired" {
        let ended = Some(ENDED.into());
        windows.insert(
            0,
            Window::named("Token Plan".into(), None, None, ended, None),
        );
    }
    if id == "typesafe"
        && !windows.is_empty()
        && let Some(usage) = typesafe_usage(&row["usageSummary"])
    {
        windows.push(Window::typesafe_tokens(Arc::new(usage)));
    }
    if windows.is_empty() && account.credits.is_none() {
        return None;
    }
    let source = text("source").unwrap_or_default();
    let source = SOURCES
        .into_iter()
        .find(|known| known.eq_ignore_ascii_case(source));
    let device = text("sourceDeviceId").unwrap_or_default();
    account.origin = Some(Origin {
        key: text("accountKey").map(Into::into),
        name: text("accountEmail")
            .or_else(|| text("accountName"))
            .map(Into::into),
        device: limits.devices.get(device).cloned(),
        source,
    });
    let age = if row["stale"] == true {
        TimeDelta::zero()
    } else {
        MAX_AGE
    };
    // The clock of the other computer can be ahead.
    let checked = instant(&row["updatedAt"])?.min(Utc::now());
    let mut quota = Quota::read(provider, checked, age, windows);
    quota.accounts.push(account);
    Some(State {
        provider,
        status: match text("status") {
            Some("ok") => Status::Ready,
            Some("rateLimited" | "sourceRateLimited") => Status::RateLimited,
            Some("unauthorized") => Status::SignedOut,
            Some("notConfigured" | "disabled") => return None,
            _ => Status::Unavailable,
        },
        quota: Some(quota),
        account: None,
        signed_in: false,
    })
}

fn typesafe_usage(row: &Value) -> Option<TypeSafeUsage> {
    if row["period"] != "month" {
        return None;
    }
    Some(TypeSafeUsage {
        today: row["todayTokens"].as_u64(),
        week: row["weekTokens"].as_u64(),
        month: row["totalTokens"].as_u64()?,
        input: row["inputTokens"].as_u64(),
        output: row["outputTokens"].as_u64(),
        requests: row["requests"].as_u64(),
        estimate: row["standardCost"].as_f64().filter(|amount| *amount >= 0.0),
    })
}

fn read_spend(balance: &Value) -> Option<Spend> {
    let amount = |key: &str| balance[key].as_f64();
    Some(Spend {
        currency: balance["currency"].as_str()?.into(),
        counter: None,
        today: amount("todaySpend"),
        week: amount("weekSpend"),
        month: amount("monthSpend"),
        total: amount("allTimeSpend"),
        since: instant(&balance["trackingSince"]),
    })
}

fn money(window: &Value, amount: f64) -> String {
    let currency = window["currency"].as_str().unwrap_or_default();
    match currency::price_digits(currency) {
        Some(digits) => currency::written(currency, &format!("{amount:.0$}", digits as usize)),
        None if currency == "CREDITS" => format!("Credits {amount}"),
        None => format!("{currency} {amount}").trim_start().to_owned(),
    }
}

/// What is left of a balance.
fn remaining(window: &Value) -> Option<String> {
    match window["remaining"].as_f64() {
        Some(amount) => Some(money(window, amount)),
        None => (window["detail"] == "Unlimited").then(|| "∞".into()),
    }
}

/// When saved resets expire, as `hub::limits` writes them. Some tell only the first one.
pub(super) fn reset_ends(resets: &Value) -> Vec<DateTime<Utc>> {
    let ends = resets["expirations"].as_array().into_iter().flatten();
    let ends: Vec<_> = ends.filter_map(instant).collect();
    if ends.is_empty() {
        return instant(&resets["nextExpiresAt"]).into_iter().collect();
    }
    ends
}

fn antigravity_weekly_blocked(read: &Window, input: &Value, source: &[Value]) -> bool {
    read.kind == Kind::Session
        && input["resetDescription"]
            .as_str()
            .is_some_and(|note| note.starts_with(ANTIGRAVITY_WEEKLY_BLOCK))
        && antigravity_group(&read.label, read.kind).is_some_and(|group| {
            source.iter().any(|weekly| {
                weekly["kind"] == "weekly"
                    && weekly["showMeter"] != false
                    && weekly["usedPercent"].as_f64() == Some(100.0)
                    && weekly["label"]
                        .as_str()
                        .and_then(|label| antigravity_group(label, Kind::Weekly))
                        == Some(group)
            })
        })
}

/// The providers that call their rolling window so.
const FIVE_HOURS: [&str; 8] = [
    "alibaba",
    "antigravity",
    "cline",
    "commandcode",
    "kimi",
    "volcengine",
    "zai",
    "zaiteam",
];

fn read_window(provider: Provider, window: &Value) -> Option<Window> {
    let kind = match window["kind"].as_str()? {
        "session" => Kind::Session,
        "daily" => Kind::Daily,
        "weekly" => Kind::Weekly,
        _ => Kind::Billing,
    };
    let label = window["label"].as_str().unwrap_or_default();
    let cline = provider.id() == "cline";
    if cline
        && label == "Credits"
        && window["metric"] == "credits"
        && window["currency"] == "CREDITS"
    {
        let balance = window["remaining"].as_f64().filter(|value| *value >= 0.0)?;
        return Some(Window::balance_in_credits(balance));
    }
    let used = window["usedPercent"].as_f64();
    let reset = instant(&window["resetsAt"]);
    let length = window["windowMinutes"].as_f64().filter(|m| *m > 0.0);
    if provider.id() == "antigravity"
        && antigravity_group(label, kind).is_some()
        && (used.is_none() || window["showMeter"] == false)
    {
        let mut read = Window::named(label.into(), length, None, None, reset);
        read.kind = kind;
        let lane = if window["showMeter"] == false {
            AntigravityLane::Unavailable
        } else {
            AntigravityLane::Unreported
        };
        read.antigravity_lane = Some(lane);
        return Some(read);
    }
    let whole = length.filter(|minutes| minutes.fract() == 0.0 && *minutes < 1.0e6);
    let timed = matches!(provider, Provider::CODEX | Provider::CLAUDE);
    let extra = window["additional"] == true;
    let [spent, limit] = ["used", "limit"].map(|key| window[key].as_f64());
    let spend = spent.map(|spent| match limit.filter(|limit| *limit > 0.0) {
        Some(limit) => format!("{} / {}", money(window, spent), money(window, limit)),
        None => money(window, spent),
    });
    let mut read = if let (true, Some(minutes), Some(used)) = (timed, whole, used)
        && (label.is_empty() || extra)
    {
        let pool = Some(label).filter(|label| !label.is_empty());
        Window::timed(minutes as u32, used, reset).pool(pool)
    } else {
        let label = match kind {
            _ if !label.is_empty() => label,
            Kind::Session if FIVE_HOURS.contains(&provider.entry().id) => "5-hour",
            Kind::Session => "Session",
            Kind::Daily => "Daily",
            Kind::Weekly => "Weekly",
            _ => "Monthly",
        };
        let left = remaining(window);
        let legacy_spend = window["metric"] == "credits"
            && matches!(
                (provider.entry().id, label),
                (
                    "openrouter",
                    "Key spend today"
                        | "Key spend this week"
                        | "Key spend this month"
                        | "Key spend all time"
                ) | ("cursor", "Team pool" | "On-demand spend")
                    | ("ollama", "Monthly credits used")
                    | ("typesafe", "Reported spend")
            );
        let spends = window["metric"] == "spend" || legacy_spend;
        let amount = if spends {
            spend.clone().or(left)
        } else {
            left.or_else(|| spend.clone())
        };
        let amount = amount.filter(|_| used.is_none());
        if used.is_none() && amount.is_none() {
            return None;
        }
        let balance = amount.is_some();
        let remaining = window["remaining"].as_f64();
        let number = if spends {
            spent.or(remaining)
        } else {
            remaining
        };
        let currency = window["currency"].as_str();
        let currency = currency.filter(|code| balance && currency::price_digits(code).is_some());
        let mut read = Window::named(label.into(), length, used, amount, reset);
        read.kind = if balance { Kind::Other } else { kind };
        read.money = currency
            .zip(number)
            .map(|(currency, number)| (currency.to_owned(), number.to_string()));
        read.spent = spends && balance;
        read
    };
    read.extra |= extra;
    let money_row = ["credits", "spend"]
        .iter()
        .any(|own| window["metric"] == *own);
    read.note_only = cline && label == "Usage credits" && read.spent
        || money_row && window["showMeter"] == false && label != "Token Pass";
    read.end = End::from_name(window["boundaryKind"].as_str());
    let whole = (window["currency"] == "CREDITS" && used.is_some()).then_some([
        spent,
        limit,
        window["remaining"].as_f64(),
    ]);
    if let Some([Some(used), Some(limit), Some(left)]) = whole {
        read.credits = Some(Credits { used, limit, left });
    }
    let detail = window["detail"]
        .as_str()
        .filter(|detail| !detail.is_empty());
    read.detail = detail
        .map(Into::into)
        .or_else(|| spend.filter(|_| used.is_some() && limit.is_some()));
    read.foot = read_foot(provider.entry().id, window, kind, label);
    Some(read)
}

/// What a key of OpenRouter has left.
pub(super) fn key_limit(left: f64, limit: f64) -> Foot {
    Foot::Text(format!("${left:.2} left · ${limit:.2} total"))
}

/// The amount of a limit as its own computer has it.
fn read_foot(provider: &str, window: &Value, kind: Kind, label: &str) -> Option<Foot> {
    let billing = kind == Kind::Billing;
    if provider == "kimi" {
        let text = window["detail"].as_str().filter(|_| billing)?;
        return Some(Foot::Text(text.into()));
    }
    let number = |key: &str| window[key].as_f64();
    let limit = number("limit").filter(|limit| *limit > 0.0)?;
    let left = number("remaining");
    let used = number("used").or(left.map(|left| (limit - left).max(0.0)))?;
    if window["metric"] == "spend" {
        let [used, limit] = [used, limit].map(|amount| money(window, amount));
        return Some(Foot::Lead(format!("{used} / {limit}")));
    }
    let currency = window["currency"].as_str().unwrap_or("USD").to_owned();
    let predictions = label == "Edit Predictions";
    let team = matches!(label, "Standard" | "Select");
    let pool = window["limitId"].is_string();
    let daily = kind == Kind::Daily;
    let (money_of, count) = (
        Foot::Money {
            used,
            limit,
            currency,
        },
        Foot::Count { used, limit },
    );
    match provider {
        "ollama" | "openrouter" if window["metric"] == "credits" => {
            Some(Foot::Lead(money(window, left?)))
        }
        "openrouter" => Some(key_limit(left?, limit)),
        "vercel" if window["metric"] == "credits" => Some(money_of),
        "commandcode" | "mistral" if billing => Some(money_of),
        "zed" if billing && !predictions => Some(money_of),
        "kiro" | "qoder" | "zed" if billing => Some(count),
        "notion" if billing && team => Some(count),
        "minimax" if label == "Video" => Some(count),
        "hark" if billing || daily => Some(Foot::Tokens { used, limit }),
        "zai" | "zaiteam" if daily || pool && billing => Some(Foot::Tokens { used, limit }),
        _ => None,
    }
}

fn key_of(state: &State) -> Option<&str> {
    let account = state.quota.as_ref()?.accounts.first()?;
    let origin = account.origin.as_ref();
    let own = account.key.as_ref().map(|key| key.key.as_str());
    own.or_else(|| origin?.key.as_deref())
}

/// Whether two readings belong to one account. `None` when nothing tells.
fn same_account(a: &State, b: &State, now: DateTime<Utc>) -> Option<bool> {
    if let (Some(a), Some(b)) = (key_of(a), key_of(b)) {
        return Some(a == b);
    }
    a.quota.as_ref()?.resets_with(b.quota.as_ref()?, now)
}

/// One account is shown once. What this computer read itself comes first while it is current,
/// then the newest reading. An account that only another computer has comes after those of this
/// one, unless it could be one of them.
fn combine<'a>(
    states: Vec<State>,
    others: impl Iterator<Item = &'a State>,
    now: DateTime<Utc>,
) -> Vec<State> {
    let others: Vec<_> = others.collect();
    if others.is_empty() {
        return states;
    }
    let mut shown = Vec::new();
    for own in states.chunk_by(|a, b| a.provider.entry().id == b.provider.entry().id) {
        let id = own[0].provider.entry().id;
        let mut own: Vec<State> = own.iter().flat_map(by_account).collect();
        let of_provider = others
            .iter()
            .filter(|other| other.provider.entry().id == id);
        // What messages on one computer cost says less than a reading from opencode.ai.
        let reads = |state: &State| {
            let quota = state.quota.as_ref();
            !estimated(state) && quota.is_some_and(|quota| quota.expires() > now)
        };
        let real = own.iter().any(reads) || of_provider.clone().any(|other| reads(other));
        own.retain(|state| !real || !estimated(state));
        let of_provider = of_provider.filter(|state| !real || !estimated(state));
        for other in of_provider {
            let known = own
                .iter()
                .enumerate()
                .filter(|(_, own)| own.quota.is_some());
            let known = known.map(|(index, own)| (index, same_account(own, other, now)));
            let known: Vec<_> = known.filter(|(_, same)| *same != Some(false)).collect();
            let sure = known.iter().find(|(_, same)| *same == Some(true));
            match sure.or(known.first()) {
                Some(&(index, _)) => take_newer(&mut own[index], other, now),
                None => own.push((*other).clone()),
            }
        }
        // Why there is no reading here doesn't matter beside one from another computer. A
        // saved account that needs attention stays.
        let found = own.iter().any(|state| state.quota.is_some());
        own.retain(|state| {
            let quiet = matches!(state.status, Status::Idle | Status::Pending);
            !found || state.quota.is_some() || state.account.is_some() && !quiet
        });
        shown.extend(own);
    }
    shown
}

fn estimated(state: &State) -> bool {
    let account = || state.quota.as_ref()?.accounts.first();
    let origin = || account()?.origin.as_ref()?.source;
    state.provider.id() == OPENCODE_LOCAL
        || state.provider.entry().id == "opencode" && origin() == Some("Local")
}

/// Gives the account the other reading when that is newer. One that this computer took itself
/// stays while it is current.
fn take_newer(known: &mut State, other: &State, now: DateTime<Utc>) {
    let rank = |state: &State| {
        let quota = state.quota.as_ref()?;
        let running = |window: &Window| window.reset.is_none_or(|reset| reset > now);
        let counts = quota.windows.is_empty() || quota.windows.iter().any(running);
        let current = counts && quota.expires() > now;
        let account = quota.accounts.first();
        let own = account.is_none_or(|account| account.origin.is_none());
        Some((current, current && own, quota.checked))
    };
    if rank(other) > rank(known) {
        known.quota = other.quota.clone();
        known.status = other.status;
        known.provider = other.provider;
    }
}

fn by_account(state: &State) -> Vec<State> {
    let quotas = state.quota.iter().flat_map(Quota::by_account);
    let states: Vec<_> = quotas
        .map(|quota| State {
            quota: Some(quota),
            ..state.clone()
        })
        .collect();
    if states.is_empty() {
        return vec![state.clone()];
    }
    states
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::LOCAL_DEVICE_ID;

    const PC: &str = "this-computer";

    fn provider(id: &str) -> Provider {
        Provider::find(id).unwrap()
    }

    fn state(id: &str, status: Status, windows: Vec<Window>, minutes: i64) -> State {
        let checked = Utc::now() - TimeDelta::minutes(minutes);
        let checked = instant(&stamp(checked).into()).unwrap();
        let quota = Quota::read(provider(id), checked, MAX_AGE, windows);
        State {
            provider: provider(id),
            status,
            quota: (!quota.windows.is_empty()).then_some(quota),
            account: None,
            signed_in: false,
        }
    }

    fn session(used: f64) -> Vec<Window> {
        vec![Window::timed(300, used, None)]
    }

    fn keyed(mut state: State, account: &str) -> State {
        let key = AccountIdentity::from_verified_parts(AccountProvider::Codex, &[account]);
        state.quota.as_mut().unwrap().accounts = vec![Account {
            key: Some(key),
            ..Default::default()
        }];
        state
    }

    /// What another computer gets from a Hub that has these.
    fn received(states: &[State], stale: bool) -> Vec<State> {
        let mut shared = Shared::default();
        shared.update(states, "laptop", MAX_AGE.to_std().unwrap());
        let mut rows = shared.upload(true).unwrap()["providers"].take();
        for row in rows.as_array_mut().unwrap() {
            row["sourceDeviceId"] = "laptop".into();
            row["stale"] = stale.into();
        }
        let devices = json!([{"deviceId":"laptop", "hostname":"Laptop"}]);
        read(
            &SharedLimits::read(&json!({"providers":rows}), &devices),
            &[PC],
        )
    }

    fn used(states: &[State]) -> Vec<Option<f64>> {
        let quotas = states.iter().map(|state| state.quota.as_ref());
        quotas.map(|quota| quota?.windows[0].used).collect()
    }

    #[test]
    fn a_limit_of_another_computer_has_its_amount() {
        let foot = |check: &str, window: Value| {
            let provider = Provider::find(check).unwrap();
            let read = read_window(provider, &window).unwrap();
            let quota = Quota::read(provider, Utc::now(), MAX_AGE, [read]);
            let foot = quota.windows[0].foot.clone()?;
            Some(match foot {
                Foot::Lead(text) => format!("top {text}"),
                foot => foot.text(false, |count| format!("{}M", count / 1_000_000)),
            })
        };
        let window = |kind: &str, label: &str, used: f64, limit: f64| {
            json!({"kind": kind, "label": label, "used": used, "limit": limit,
                "remaining": limit - used, "usedPercent": used / limit * 100.0, "currency": "USD"})
        };
        let kiro = foot("kiro", window("billing", "Credits", 120.0, 500.0));
        assert_eq!(kiro.as_deref(), Some("380/500"));
        let zai = window("daily", "Daily", 181e6, 305e6);
        assert_eq!(foot("zai", zai).as_deref(), Some("124M / 305M"));
        let month = window("billing", "Monthly", 22.58, 70.0);
        let month = foot("commandcode", month);
        assert_eq!(month.as_deref(), Some("$47.42 / $70.00"));
        let mut spend = window("billing", "Usage credits", 2.35, 20.0);
        spend["metric"] = json!("spend");
        let spend = foot("claude-web", spend);
        assert_eq!(spend.as_deref(), Some("top $2.35 / $20.00"));
        // Its percentage says enough.
        let hours = window("session", "5-hour", 1.0, 14.0);
        assert_eq!(foot("commandcode", hours), None);
    }

    #[test]
    fn antigravity_hub_keeps_disabled_periods_and_requires_an_exact_same_group_weekly_block() {
        let reset = Some(instant(&stamp(Utc::now() + TimeDelta::hours(2)).into()).unwrap());
        let expected = AntigravityLane::Unavailable;
        let lane = |label: &str, kind: Kind, used| {
            let mut window = Window::named(label.into(), None, used, None, reset);
            window.kind = kind;
            window
        };
        let mut session = lane("Gemini · 5h", Kind::Session, Some(100.0));
        session.antigravity_lane = Some(AntigravityLane::BlockedByWeekly);
        let mut disabled_weekly = lane("Gemini · Weekly", Kind::Weekly, None);
        disabled_weekly.antigravity_lane = Some(expected);
        let mut unreported = lane("Claude/GPT · 5h", Kind::Session, None);
        unreported.antigravity_lane = Some(AntigravityLane::Unreported);
        let states = [state(
            "antigravity",
            Status::Ready,
            vec![
                unreported,
                lane("Gemini · Weekly", Kind::Weekly, Some(40.0)),
            ],
            0,
        )];
        let read = received(&states, false);
        let windows = &read[0].quota.as_ref().unwrap().windows;
        let unreported = windows
            .iter()
            .find(|window| window.kind == Kind::Session)
            .unwrap();
        assert_eq!(
            unreported.antigravity_lane,
            Some(AntigravityLane::Unreported)
        );
        assert!(!unreported.shows_meter());
        let row = write_window(&session);
        assert_eq!(row["label"], "Gemini 5h");
        assert_eq!(row["showMeter"], false);
        assert_eq!(row["resetDescription"], ANTIGRAVITY_WEEKLY_BLOCK);
        assert!(row.get("usedPercent").is_none());
        assert!(
            write_window(&disabled_weekly)
                .get("resetDescription")
                .is_none()
        );

        for (weekly, blocked) in [
            (lane("Gemini · Weekly", Kind::Weekly, Some(100.0)), true),
            (lane("Gemini · Weekly", Kind::Weekly, Some(99.9996)), false),
            (lane("Claude/GPT Weekly", Kind::Weekly, Some(100.0)), false),
            (disabled_weekly, false),
        ] {
            let states = [state(
                "antigravity",
                Status::Ready,
                vec![session.clone(), weekly],
                0,
            )];
            let read = received(&states, false);
            let windows = &read[0].quota.as_ref().unwrap().windows;
            let session = windows
                .iter()
                .find(|window| window.kind == Kind::Session)
                .unwrap();
            let lane = if blocked {
                AntigravityLane::BlockedByWeekly
            } else {
                expected
            };
            assert_eq!(session.antigravity_lane, Some(lane));
            assert_eq!(session.used, blocked.then_some(100.0));
            assert_eq!(session.reset, reset);
            assert_eq!(windows.len(), 2);
        }
    }

    #[test]
    fn a_window_that_ends_says_so_on_another_computer() {
        let reset = Some(Utc::now() + TimeDelta::days(3));
        let window = |end| {
            let mut window = Window::timed(300, 10.0, reset);
            window.end = end;
            window
        };
        for (end, name) in [
            (End::Reset, None),
            (End::Expiry, Some("expiry")),
            (End::Mixed, Some("mixed")),
        ] {
            let row = write_window(&window(end));
            // A plain reset goes as before.
            assert_eq!(row["boundaryKind"].as_str(), name);
            let states = [state("kiro", Status::Ready, vec![window(end)], 0)];
            let read = received(&states, false);
            assert_eq!(read[0].quota.as_ref().unwrap().windows[0].end, end);
        }
        // Another version can add a kind.
        assert_eq!(End::from_name(Some("later")), End::Reset);
    }

    #[test]
    fn money_already_spent_is_no_balance_on_another_computer() {
        let money = |label: &str, spent| {
            let amount = Some("$3.50".into());
            let mut window = Window::named(label.into(), None, None, amount, None);
            window.money = Some(("USD".into(), "3.5".into()));
            window.spent = spent;
            window
        };
        let windows = vec![money("Key spend today", true), money("Credits", false)];
        let own = [state("openrouter", Status::Ready, windows, 1)];
        let mut shared = Shared::default();
        shared.update(&own, "laptop", MAX_AGE.to_std().unwrap());
        let offered = shared.upload(true).unwrap();
        let private = shared.upload(false).unwrap();
        let private_windows = private["providers"][0]["windows"].as_array().unwrap();
        assert_eq!(private_windows.len(), 1);
        assert_eq!(private_windows[0]["metric"], "credits");
        assert_eq!(private_windows[0]["remaining"], 3.5);
        let sent = &offered["providers"][0]["windows"];
        assert_eq!(
            (&sent[0]["metric"], &sent[0]["used"]),
            (&json!("spend"), &json!(3.5))
        );
        assert!(sent[0]["remaining"].is_null());
        assert_eq!(
            (&sent[1]["metric"], &sent[1]["remaining"]),
            (&json!("credits"), &json!(3.5))
        );
        let there = received(&own, false);
        let windows = &there[0].quota.as_ref().unwrap().windows;
        let kept: Vec<_> = windows
            .iter()
            .map(|own| (own.amount.clone(), own.spent))
            .collect();
        assert_eq!(
            kept,
            [(Some("$3.50".into()), true), (Some("$3.50".into()), false)]
        );
        assert!(windows.iter().all(|own| own.money.is_some()));
    }

    #[test]
    fn a_vercel_key_is_the_same_on_another_computer() {
        let mut pass = Window::named("Token Pass".into(), None, Some(37.5), None, None);
        pass.kind = Kind::Billing;
        pass.foot = Some(Foot::Money {
            used: 7.5,
            limit: 20.0,
            currency: "USD".into(),
        });
        let mut wallet = Window::named(
            "Gateway Credits".into(),
            None,
            None,
            Some("$-1.25".into()),
            None,
        );
        wallet.money = Some(("USD".into(), "-1.25".into()));
        wallet.note_only = true;
        let row = window_wire(&pass, "vercel");
        assert_eq!(row["limitId"], "vercel-token-pass");
        assert_eq!(
            (&row["metric"], &row["remaining"]),
            (&json!("credits"), &json!(12.5))
        );
        assert!(window_wire(&pass, "").get("limitId").is_none());
        let sent = window_wire(&wallet, "vercel");
        assert_eq!(sent["limitId"], "vercel-gateway-balance");
        assert_eq!(
            (&sent["showMeter"], &sent["remaining"]),
            (&json!(false), &json!(-1.25))
        );

        let there = received(
            &[state(
                "vercel",
                Status::Ready,
                vec![pass.clone(), wallet],
                1,
            )],
            false,
        );
        let windows = &there[0].quota.as_ref().unwrap().windows;
        assert_eq!(
            (windows[0].used, &windows[0].foot),
            (Some(37.5), &pass.foot)
        );
        assert!(!windows[0].note_only && windows[1].note_only);
        assert_eq!(windows[1].money, Some(("USD".into(), "-1.25".into())));
    }

    #[test]
    fn older_hub_spend_rows_remain_distinct_from_credits() {
        for (id, label, spends) in [
            ("openrouter", "Key spend today", true),
            ("openrouter", "Key spend this week", true),
            ("openrouter", "Key spend this month", true),
            ("openrouter", "Key spend all time", true),
            ("cursor", "Team pool", true),
            ("cursor", "On-demand spend", true),
            ("ollama", "Monthly credits used", true),
            ("typesafe", "Reported spend", true),
            ("openrouter", "Reported spend", false),
            ("typesafe", "Credit balance", false),
        ] {
            let row = json!({
                "kind": "billing",
                "metric": "credits",
                "label": label,
                "currency": "USD",
                "remaining": 3.5,
            });
            let read = read_window(provider(id), &row).unwrap();
            assert_eq!(read.spent, spends, "{id} {label}");
            assert_eq!(read.amount.as_deref(), Some("$3.50"));
            assert_eq!(read.money, Some(("USD".into(), "3.5".into())));
        }
    }

    #[test]
    fn a_plan_that_ran_out_is_read_from_a_hub_and_not_sent() {
        let ended = Some(ENDED.into());
        let ended = Window::named("Token Plan".into(), None, None, ended, None);
        let daily = Window::timed(1440, 10.0, None);
        let own = state("mimo", Status::Ready, vec![ended, daily], 1);
        let mut rows = write(&[own], "laptop", MAX_AGE.to_std().unwrap())["providers"].clone();
        assert_eq!(rows[0]["windows"].as_array().unwrap().len(), 1);
        // The desktop app sends it in the balance.
        rows[0]["balance"] = json!({"planStatus": "expired"});
        let states = read(
            &SharedLimits::read(&json!({"providers": rows}), &json!([])),
            &[PC],
        );
        let windows = &states[0].quota.as_ref().unwrap().windows;
        assert_eq!(
            (windows.len(), &windows[0].amount),
            (2, &Some(ENDED.to_owned()))
        );
    }

    #[test]
    fn paired_device_actions_have_no_quota_and_clear_with_the_feed() {
        let verify = json!({
            "provider": "antigravity", "status": "unauthorized", "source": "oauth",
            "actionRequired": "accountVerification", "sourceDeviceId": "paired",
            "updatedAt": stamp(Utc::now()),
            "windows": [{"kind": "weekly", "usedPercent": 24, "label": "Gemini"}]
        });
        let mut sealed = write_account(
            &state("workbuddy", Status::AppSessionEncrypted, vec![], 0),
            None,
        )
        .unwrap();
        sealed["sourceDeviceId"] = "paired".into();
        assert_eq!(sealed["status"], "notConfigured");
        assert_eq!(sealed["source"], "local");
        let mut own = verify.clone();
        own["sourceDeviceId"] = PC.into();
        let mut stale = verify.clone();
        stale["stale"] = true.into();
        let mut wrong_source = verify.clone();
        wrong_source["source"] = "cli".into();
        wrong_source["windows"] = json!([]);
        let mut healthy = verify.clone();
        healthy["status"] = "ok".into();
        healthy["windows"] = json!([{"kind": "weekly", "usedPercent": 24, "label": "Gemini"}]);
        let limits = SharedLimits::read(
            &json!({"providers": [verify, own, stale, wrong_source, healthy, sealed]}),
            &json!([{"deviceId": "paired", "hostname": "Fixture laptop"}]),
        );
        let mut feed = Feed::default();
        feed.follow(Some(&limits), &[PC]);
        let notices: Vec<_> = feed
            .notices
            .iter()
            .map(|row| (row.provider, row.text, row.device.as_deref()))
            .collect();
        assert_eq!(
            notices,
            [
                (
                    "antigravity",
                    "Open Antigravity to verify",
                    Some("Fixture laptop")
                ),
                ("workbuddy", "Encrypted by app", Some("Fixture laptop")),
            ]
        );
        assert_eq!(feed.rows.len(), 1);
        assert_eq!(feed.rows[0].status, Status::Ready);
        assert!(read_account(&limits.rows[0], &limits).is_none());
        feed.follow(Some(&limits), &[PC, "paired"]);
        assert!(feed.notices.is_empty() && feed.rows.is_empty());
        feed.follow(Some(&limits), &[PC]);
        assert_eq!(feed.notices.len(), 2);
        feed.follow(None, &[PC]);
        assert!(feed.notices.is_empty() && feed.rows.is_empty());
    }

    #[test]
    fn a_codex_pool_keeps_its_name_and_period_through_a_hub() {
        let windows = [90, 43_200, 1_111].map(|minutes| {
            let name = if minutes == 1_111 {
                "Spark 1111m"
            } else {
                "Spark"
            };
            Window::timed(minutes, 25.0, None).pool(Some(name))
        });
        let remote = received(&[state("codex", Status::Ready, windows.to_vec(), 0)], false);
        let remote = &remote[0].quota.as_ref().unwrap().windows;
        assert_eq!(
            remote
                .iter()
                .map(Window::additional_name)
                .collect::<Vec<_>>(),
            [Some("Spark"), Some("Spark"), Some("Spark 1111m"),]
        );
        for (peer, local) in remote.iter().zip(&windows) {
            assert_eq!(peer.label, local.label);
            assert_eq!(peer.minutes, local.minutes);
            assert_eq!(peer.used, local.used);
            assert!(peer.extra);
        }
    }

    #[test]
    fn provider_details_do_not_go_to_the_hub_with_or_without_spending() {
        use super::super::limit_readings::LocalDetail;
        let reading = |label: &str, detail| {
            let mut window = Window::named(label.into(), None, None, Some("$4.00".into()), None);
            window.money = Some(("USD".into(), "4.00".into()));
            window.spend = Some(Spend {
                currency: "USD".into(),
                month: Some(2.50),
                ..Spend::default()
            });
            window.local_details = Some([detail].as_slice().into());
            window
        };
        let rows = [
            state(
                "newapi-account",
                Status::Ready,
                vec![reading(
                    "Account balance",
                    LocalDetail::Text("Quota group", "local-group-fixture".into()),
                )],
                0,
            ),
            state(
                "sub2api",
                Status::Ready,
                vec![reading(
                    "Account balance",
                    LocalDetail::Text("Standard cost", "$18.51".into()),
                )],
                0,
            ),
        ];
        let mut shared = Shared::default();
        shared.update(&rows, PC, Duration::from_secs(300));
        for spend in [false, true] {
            let upload = shared.upload(spend).unwrap();
            assert_eq!(
                !upload["providers"][0]["balance"]["monthSpend"].is_null(),
                spend
            );
            let payload = upload.to_string();
            assert!(!payload.contains("local-group-fixture") && !payload.contains("18.51"));
        }
        for own in received(&rows, false) {
            assert!(own.quota.unwrap().windows[0].local_details.is_none());
        }
    }

    #[test]
    fn cline_credit_balance_and_paid_usage_keep_different_units() {
        let credits = Window::balance_in_credits(0.5);
        let mut spend = Window::named(
            "Usage credits".into(),
            None,
            None,
            Some("$1.25".into()),
            None,
        );
        spend.money = Some(("USD".into(), "1.25".into()));
        spend.note_only = true;
        spend.spent = true;
        let reading = state(
            "cline",
            Status::Ready,
            vec![Window::timed(300, 25.0, None), credits, spend],
            0,
        );
        let mut shared = Shared::default();
        shared.update(std::slice::from_ref(&reading), PC, Duration::from_secs(300));
        for include_spend in [false, true] {
            let upload = shared.upload(include_spend).unwrap();
            let windows = upload["providers"][0]["windows"].as_array().unwrap();
            assert_eq!(windows.len(), if include_spend { 3 } else { 2 });
            assert_eq!(windows[1]["currency"], "CREDITS");
            assert_eq!(windows[1]["remaining"], 0.5);
            assert_eq!(windows[1]["showMeter"], false);
            assert!(windows[1].get("limit").is_none());
            if include_spend {
                assert_eq!(windows[2]["currency"], "USD");
                assert_eq!(windows[2]["used"], 1.25);
                assert_eq!(windows[2]["showMeter"], false);
            }
        }
        let received = received(&[reading], false);
        let windows = &received[0].quota.as_ref().unwrap().windows;
        assert_eq!(windows[1].credit_balance, Some(0.5));
        assert!(!windows[1].shows_meter() && !windows[2].shows_meter());
        assert_eq!(windows[2].money, Some(("USD".into(), "1.25".into())));
    }

    #[test]
    fn typesafe_local_usage_is_omitted_from_uploads_and_paired_usage_still_reads() {
        let balance = || {
            let mut row = Window::named(
                "Credit balance".into(),
                None,
                None,
                Some("$4.98".into()),
                None,
            );
            row.money = Some(("USD".into(), "4.98".into()));
            row
        };
        let tokens = Window::typesafe_tokens(Arc::new(TypeSafeUsage {
            month: 314159,
            input: Some(310000),
            estimate: Some(0.032456),
            ..Default::default()
        }));
        let mut shared = Shared::default();
        shared.update(
            &[state("typesafe", Status::Ready, vec![balance(), tokens], 0)],
            PC,
            Duration::from_secs(300),
        );
        for spend in [false, true] {
            let payload = shared.upload(spend).unwrap();
            assert_eq!(
                payload["providers"][0]["windows"].as_array().unwrap().len(),
                1
            );
            assert!(payload["providers"][0].get("usageSummary").is_none());
            let text = payload.to_string();
            assert!(!text.contains("314159") && !text.contains("0.032456"));
        }
        let remote = json!({
            "provider": "typesafe", "status": "ok", "source": "web", "sourceDeviceId": "paired",
            "updatedAt": stamp(Utc::now()), "windows": [write_window(&balance())],
            "usageSummary": {"period": "month", "totalTokens": 3147, "requests": 0}
        });
        let limits = SharedLimits {
            rows: json!([remote]),
            ..Default::default()
        };
        let quota = read(&limits, &[PC]).remove(0).quota.unwrap();
        let usage = quota.windows[1].typesafe_usage.as_ref().unwrap();
        assert_eq!(
            (usage.today, usage.month, usage.requests, usage.estimate),
            (None, 3147, Some(0), None)
        );
        assert!(!quota.windows[1].shows_meter());
    }

    #[test]
    fn a_reading_looks_the_same_on_another_computer() {
        let reset = instant(&"2026-12-24T15:00:00.000Z".into());
        let mut balance = Window::named("Balance".into(), None, None, Some("¥12.50".into()), None);
        balance.money = Some(("CNY".into(), "12.50".into()));
        balance.spend = Some(Spend {
            currency: "CNY".into(),
            today: Some(0.25),
            month: Some(3.125),
            total: Some(4.0),
            since: reset,
            ..Spend::default()
        });
        let mut spend = Window::named("On-demand".into(), None, Some(25.0), None, reset);
        spend.detail = Some("$5.00 used of $20.00".into());
        spend.spend_detail = true;
        balance.detail = Some("Available until renewal".into());
        let mut codex = state(
            "codex",
            Status::Ready,
            vec![
                Window::timed(300, 40.0, reset),
                Window::timed(10080, 12.5, None).pool(Some("Spark")),
            ],
            1,
        );
        codex.quota.as_mut().unwrap().accounts = vec![Account {
            plan: Some("Pro 200".into()),
            credits: Some("12.5".into()),
            reset_credits: Some(2),
            reset_ends: vec![Utc::now() + TimeDelta::days(3)],
            ..Default::default()
        }];
        let own = [
            codex,
            state("cursor", Status::Ready, vec![spend, balance], 1),
        ];
        let mut shared = Shared::default();
        shared.update(&own, "laptop", Duration::from_secs(300));
        let balances = |spend| {
            let rows = shared.upload(spend).unwrap()["providers"].take();
            let sent = |row: &Value| row.get("balance").is_some();
            rows.as_array()
                .unwrap()
                .iter()
                .filter(|row| sent(row))
                .count()
        };
        assert_eq!([balances(false), balances(true)], [0, 1]);
        let windows = |spend| shared.upload(spend).unwrap()["providers"][1]["windows"].take();
        assert!(windows(false)[0].get("detail").is_none());
        assert_eq!(windows(false)[1]["detail"], "Available until renewal");
        assert_eq!(windows(true)[0]["detail"], "$5.00 used of $20.00");
        assert!(windows(true)[0].get("spendDetail").is_none());
        for include_spend in [false, true] {
            let wire = windows(include_spend);
            assert!(wire[1].get("usedPercent").is_none());
            assert!(wire[1].get("remainingPercent").is_none());
            assert_eq!(wire[1]["remaining"], 12.5);
        }
        let rows = received(&own, false);
        assert_eq!(rows.len(), 2);
        let spent = |state: &State| state.quota.as_ref().unwrap().windows[1].spend.clone();
        assert_eq!((spent(&rows[0]), spent(&rows[1])), (None, spent(&own[1])));
        let remote = &rows[1].quota.as_ref().unwrap().windows[1];
        assert_eq!(remote.meter_share(false), 0.8);
        assert_eq!(remote.left(), None);
        for (own, row) in own.iter().zip(&rows) {
            let [own, row] = [own, row].map(|state| state.quota.as_ref().unwrap());
            assert_eq!(own.checked, row.checked);
            let shown = |quota: &Quota| {
                let shown = quota.windows.iter().map(|window| {
                    let language = crate::desktop_locale::Language::English;
                    let title = window.title(language, false);
                    (
                        title,
                        window.value(crate::desktop_locale::Language::English, false),
                        window.reset,
                        window.detail.clone(),
                    )
                });
                shown.collect::<Vec<_>>()
            };
            assert_eq!(shown(own), shown(row));
        }
        let account = &rows[0].quota.as_ref().unwrap().accounts[0];
        assert_eq!(account.plan.as_deref(), Some("Pro 200"));
        assert_eq!(account.credits.as_deref(), Some("12.5"));
        assert_eq!(account.reset_credits, Some(2));
        let sent = own[0].quota.as_ref().unwrap().accounts[0].reset_ends[0];
        assert_eq!(account.reset_ends.len(), 1);
        assert_eq!(
            account.reset_ends[0].timestamp_millis(),
            sent.timestamp_millis()
        );
        let origin = account.origin.as_ref().unwrap();
        assert_eq!(origin.device.as_deref(), Some("Laptop"));
        assert_eq!(origin.source, Some("RPC"));
    }

    #[test]
    fn plan_names_are_shared_but_trae_credit_components_are_not() {
        for (id, title) in [
            ("claude", "Ultra"),
            ("volcengine", "Agent Plan"),
            ("zaiteam", "GLM Team Plus"),
        ] {
            let mut own = state(id, Status::Ready, session(20.0), 1);
            own.quota.as_mut().unwrap().accounts = vec![Account {
                plan: Some(title.into()),
                ..Default::default()
            }];
            let wire = write(&[own], PC, AGAIN);
            assert_eq!(wire["providers"][0]["accountLabel"], title, "{id}");
            assert_eq!(wire["providers"][0]["windows"][0]["usedPercent"], 20.0);
        }
        let mut trae = state("trae", Status::Ready, session(100.0), 1);
        trae.quota.as_mut().unwrap().windows[0].credits = Some(Credits {
            used: 285.0,
            limit: 260.0,
            left: 0.0,
        });
        let wire = write(&[trae], PC, AGAIN);
        let window = &wire["providers"][0]["windows"][0];
        assert_eq!(window["usedPercent"], 100.0);
        assert!(window.get("limit").is_none());
        assert!(window.get("remaining").is_none());
    }

    #[test]
    fn nothing_that_names_a_person_or_a_saved_account_is_shared() {
        let mut one = state("deepseek", Status::Ready, session(10.0), 1);
        let quota = one.quota.as_mut().unwrap();
        quota.windows[0].detail = Some("Paid by person@example.com".into());
        quota.accounts = vec![Account {
            plan: Some("person@example.com".into()),
            ..Default::default()
        }];
        one.account = Some(1);
        let alone = write(std::slice::from_ref(&one), PC, AGAIN);
        assert_eq!(alone["providers"][0]["accountKey"], "");
        let mut two = one.clone();
        two.account = Some(2);
        let missing = state("kimi", Status::NotSetUp, vec![], 0);
        let pending = state("zed", Status::Pending, vec![], 0);
        let both = write(&[one, two, missing, pending], PC, AGAIN);
        assert!(!both.to_string().contains('@'), "{both}");
        let rows = both["providers"].as_array().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[2]["status"], "notConfigured");
        // Two accounts stay two on the Hub, though it can't know whose they are.
        assert_ne!(rows[0]["accountKey"], rows[1]["accountKey"]);
        assert_eq!(both["multiAccountProviders"], json!(["deepseek"]));
    }

    #[test]
    fn one_account_on_two_computers_is_shown_once() {
        let codex = |used, minutes| state("codex", Status::Ready, session(used), minutes);
        let show = |own: Vec<State>, other: &[State], stale| {
            combine(own, received(other, stale).iter(), Utc::now())
        };
        let (old, new) = (keyed(codex(10.0, 9), "a"), keyed(codex(30.0, 1), "a"));
        // What this computer read itself stays while it is current.
        let shown = show(vec![old.clone()], std::slice::from_ref(&new), false);
        assert_eq!(used(&shown), [Some(10.0)]);
        let expired = keyed(codex(10.0, 90), "a");
        let shown = show(vec![expired], std::slice::from_ref(&new), false);
        assert_eq!(used(&shown), [Some(30.0)]);
        let shown = show(vec![new.clone()], std::slice::from_ref(&old), false);
        assert_eq!(used(&shown), [Some(30.0)]);
        // An offline computer has nothing newer to say.
        let shown = show(vec![old.clone()], std::slice::from_ref(&new), true);
        assert_eq!(used(&shown), [Some(10.0)]);
        let second = keyed(codex(50.0, 1), "b");
        let shown = show(vec![old.clone()], std::slice::from_ref(&second), false);
        assert_eq!(used(&shown), [Some(10.0), Some(50.0)]);
        // A reading without an account can be the same one.
        let shown = show(vec![codex(20.0, 1)], std::slice::from_ref(&second), false);
        assert_eq!(used(&shown), [Some(20.0)]);
        // Signed out here, the other computer still knows.
        let missing = state("codex", Status::NotSetUp, vec![], 0);
        let shown = show(vec![missing.clone()], std::slice::from_ref(&second), true);
        assert_eq!(used(&shown), [Some(50.0)]);
        assert!(shown[0].quota.as_ref().unwrap().expires() <= Utc::now());
        // A provider that is off here stays off.
        assert!(show(vec![], &[second], false).is_empty());
        assert_eq!(
            show(vec![missing.clone()], std::slice::from_ref(&missing), false),
            [missing]
        );
    }

    #[test]
    fn a_reading_from_opencode_counts_more_than_an_estimate() {
        let read = |id, used| state(id, Status::Ready, session(used), 1);
        let show = |own: State, other: State| {
            let others = received(&[other], false);
            used(&combine(vec![own], others.iter(), Utc::now()))
        };
        let estimate = || read(OPENCODE_LOCAL, 20.0);
        assert_eq!(show(estimate(), read("opencode", 40.0)), [Some(40.0)]);
        assert_eq!(show(read("opencode", 40.0), estimate()), [Some(40.0)]);
        assert_eq!(show(estimate(), read(OPENCODE_LOCAL, 30.0)), [Some(20.0)]);
    }

    #[test]
    fn workbuddy_credits_and_their_region_reach_another_computer() {
        for (id, region) in WORKBUDDY {
            let mut windows = session(25.0);
            let credits = Credits {
                used: 5.0,
                limit: 20.0,
                left: 15.0,
            };
            windows[0].credits = Some(credits);
            let own = [state(id, Status::Ready, windows, 1)];
            let written = write(&own, "laptop", MAX_AGE.to_std().unwrap());
            assert_eq!(written["providers"][0]["region"], region);
            let other = received(&own, false).remove(0);
            assert_eq!(other.provider.id(), id);
            assert_eq!(other.quota.unwrap().windows[0].credits, Some(credits));
        }
    }

    /// The Codex session quota of a sign-in that doesn't say whose it is.
    fn resets_in(used: f64, minutes: i64) -> State {
        let reset = Utc::now() + TimeDelta::minutes(minutes);
        state(
            "codex",
            Status::Ready,
            vec![Window::timed(300, used, Some(reset))],
            1,
        )
    }

    #[test]
    fn a_reading_from_the_future_is_as_old_as_its_arrival() {
        let ahead = keyed(state("codex", Status::Ready, session(30.0), -600), "a");
        let theirs = received(std::slice::from_ref(&ahead), false);
        let own = keyed(state("codex", Status::Ready, session(10.0), 9), "a");
        let shown = combine(vec![own], theirs.iter(), Utc::now());
        assert_eq!(used(&shown), [Some(10.0)]);
        // Without a reading here it is shown, and grows old like any other.
        let missing = state("codex", Status::NotSetUp, vec![], 0);
        let shown = combine(vec![missing], theirs.iter(), Utc::now());
        let soon = Utc::now() + TimeDelta::minutes(1);
        assert_eq!(
            super::super::limit_readings::current(shown.clone(), soon).len(),
            1
        );
        assert!(shown[0].quota.as_ref().unwrap().checked <= Utc::now());
    }

    #[test]
    fn another_account_is_shown_beside_one_without_a_name() {
        let show = |own: State, other: State| {
            let theirs = received(std::slice::from_ref(&other), false);
            used(&combine(vec![own], theirs.iter(), Utc::now()))
        };
        // Its quota resets at another time, so it is another account.
        let other = keyed(resets_in(50.0, 200), "b");
        assert_eq!(show(resets_in(10.0, 100), other), [Some(10.0), Some(50.0)]);
        let same = keyed(resets_in(12.0, 100), "b");
        assert_eq!(show(resets_in(10.0, 100), same), [Some(10.0)]);
        // The other way round, only this computer knows the account.
        let own = || keyed(resets_in(10.0, 100), "a");
        assert_eq!(show(own(), resets_in(50.0, 200)), [Some(10.0), Some(50.0)]);
        assert_eq!(show(own(), resets_in(12.0, 100)), [Some(10.0)]);
        // An unused quota has no fixed reset, so it can't tell them apart.
        assert_eq!(show(resets_in(0.0, 100), resets_in(5.0, 200)), [Some(0.0)]);
    }

    #[test]
    fn the_last_reading_of_an_offline_computer_reaches_every_surface() {
        use super::super::limit_readings::{Choice, current, leading, lowest_account};
        let stale = |quotas: &[Quota]| quotas.iter().map(|quota| quota.stale).collect::<Vec<_>>();
        let missing = state("codex", Status::NotSetUp, vec![], 0);
        let last = |used, id| keyed(state(id, Status::Ready, session(used), 30), "b");
        let theirs = received(&[last(95.0, "codex")], true);
        let own = state("claude", Status::Ready, session(10.0), 1);
        let shown = combine(vec![missing.clone(), own], theirs.iter(), Utc::now());
        let quotas = current(shown.clone(), Utc::now());
        assert_eq!(stale(&quotas), [true, false]);
        assert!(quotas[0].until > Utc::now());
        assert!(
            quotas[0]
                .summary(crate::desktop_locale::Language::Korean, false)
                .ends_with(" · 오래된 데이터")
        );
        // An old reading is never the lowest or the first beside a current one.
        let (lowest, _) = lowest_account(&quotas, None, Choice::Primary).unwrap();
        assert!(!lowest.stale && !leading(&quotas)[0].stale);
        // It is left out once there is a current one of the provider.
        let mut two = received(&[last(20.0, "codex")], false);
        two[0].quota.as_mut().unwrap().accounts[0].key = None;
        two[0].quota.as_mut().unwrap().accounts[0]
            .origin
            .as_mut()
            .unwrap()
            .key = Some("c".into());
        let shown = combine(vec![missing], theirs.iter().chain(&two), Utc::now());
        assert_eq!(shown.len(), 2);
        assert_eq!(stale(&current(shown, Utc::now())), [false]);
    }

    #[test]
    fn an_address_in_any_letters_stays_on_this_computer() {
        for name in [
            "ada@example.com",
            "ada\u{ff20}example.com",
            "ada\u{fe6b}example.com",
        ] {
            let mut own = keyed(state("codex", Status::Ready, session(10.0), 1), "a");
            let quota = own.quota.as_mut().unwrap();
            quota.accounts[0].plan = Some(name.into());
            quota.windows[0].detail = Some(name.into());
            let row = &write(&[own], "desk", Duration::from_secs(300))["providers"][0];
            assert_eq!(row["accountLabel"], "", "{name}");
            assert_eq!(row["windows"][0]["detail"], "", "{name}");
            assert_eq!(super::super::limit_readings::codex_plan(name), None);
        }
        assert_eq!(plain("Pro 200", 64), "Pro 200");
    }

    #[test]
    fn a_check_that_found_nothing_new_is_sent_only_before_the_hub_forgets_the_last() {
        let mut shared = Shared::default();
        let mut update = |used, minutes| {
            let states = [state("codex", Status::Ready, session(used), minutes)];
            shared.update(&states, "here", Duration::from_secs(60))
        };
        assert!(update(20.0, 5));
        assert!(!update(20.0, 4) && !update(20.0, 3));
        assert!(update(21.0, 2) && !update(21.0, 1));
        shared.told = Instant::now().checked_sub(AGAIN);
        let states = [state("codex", Status::Ready, session(21.0), 0)];
        assert!(shared.update(&states, "here", AGAIN));
    }

    #[test]
    fn a_date_is_read_as_the_hub_reads_it() {
        for at in [
            json!("2026-12-24T12:00:00Z"),
            json!(1_798_113_600_000_i64),
            json!("2026-12-24"),
        ] {
            assert!(instant(&at).is_some(), "{at}");
        }
    }

    #[test]
    fn a_computer_does_not_take_its_own_reading_for_another() {
        let mut limits = SharedLimits::default();
        let mut rows = Vec::new();
        for device in [PC, LOCAL_DEVICE_ID, "laptop"] {
            let own = [state("codex", Status::Ready, session(10.0), 1)];
            let mut row = write(&own, device, AGAIN)["providers"][0].clone();
            row["sourceDeviceId"] = device.into();
            rows.push(row);
        }
        limits.rows = rows.into();
        assert_eq!(read(&limits, &[PC, LOCAL_DEVICE_ID]).len(), 1);
        assert_eq!(read(&limits, &[PC]).len(), 2);
    }

    #[test]
    fn dashboard_peer_limits_only_use_the_selected_device() {
        use crate::windows::dashboard_window::{DeviceFeed, DeviceSource, DeviceState};

        let now = Utc::now();
        let mut shared = Shared::default();
        shared.update(
            &[state("codex", Status::Ready, session(5.0), 0)],
            "local",
            AGAIN,
        );
        let devices = json!([
            {"deviceId": "local", "hostname": "Desk"},
            {"deviceId": "first", "hostname": "Workstation"},
            {"deviceId": "second", "hostname": "Workstation"}
        ]);
        let mut scope = DeviceState::default();
        scope.sync(Some(DeviceFeed {
            source: DeviceSource::Hosted,
            local_id: Some("local".into()),
            devices: crate::hub::DeviceSummary::read(&devices, now).into(),
            published_at: Some(now),
            ready: true,
        }));
        let rows: Vec<_> = [("first", 20.0), ("second", 60.0)]
            .into_iter()
            .map(|(device, value)| {
                let own = [state("codex", Status::Ready, session(value), 1)];
                let mut row = write(&own, device, AGAIN)["providers"][0].clone();
                row["sourceDeviceId"] = device.into();
                row
            })
            .collect();
        let limits = SharedLimits::read(&json!({"providers": rows}), &devices);
        assert!(scope.select(2));
        assert_eq!(
            used(&shared.dashboard_states(&scope, Some(&limits))),
            [Some(20.0)]
        );
        assert!(shared.dashboard_states(&scope, None).is_empty());
        assert!(scope.select(3));
        assert_eq!(
            used(&shared.dashboard_states(&scope, Some(&limits))),
            [Some(60.0)]
        );
        assert!(scope.select(1));
        assert_eq!(
            used(&shared.dashboard_states(&scope, Some(&limits))),
            [Some(5.0)]
        );
    }
}
