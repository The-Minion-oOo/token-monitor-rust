use crate::desktop_look::rows;
use crate::hub::shared_settings::has_address;
use ::http::Uri;
use chrono::{DateTime, Datelike, Local, NaiveTime, TimeDelta, Utc};
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
mod tests;

use super::{
    AccountIdentity, AccountProvider, Error, Token, http, private_field,
    readings::{
        Amount, Reading, Snapshot, balance, identify, label, meter, money, number, shown, usd,
    },
    valid_key,
};
use crate::windows::currency::written;
use crate::windows::limit_readings::{LocalDetail, Spend};

#[derive(Clone, Copy)]
enum Period {
    Today,
    Week,
    Month,
    Total,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    NewApiAccount,
    NewApiKey,
    Sub2Api,
    Custom,
}

impl Mode {
    pub fn key_label(self) -> &'static str {
        match self {
            Self::NewApiAccount => "New API access token",
            Self::NewApiKey => "New API model key",
            Self::Sub2Api => "Sub2API access token",
            Self::Custom => "Balance API key",
        }
    }

    fn endpoint(self) -> &'static str {
        match self {
            Self::NewApiAccount => "/api/user/self",
            Self::NewApiKey => "/api/usage/token/",
            Self::Sub2Api => "/api/v1/auth/me",
            Self::Custom => "",
        }
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct Draft {
    server: String,
    user_id: String,
    endpoint: String,
    remaining: String,
    used: String,
    total: String,
    currency: String,
    divisor: String,
    api_key_header: bool,
    /// Sub2API's token for the next access token. It counts once.
    refresh: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            server: String::new(),
            user_id: String::new(),
            endpoint: "/user/balance".into(),
            remaining: String::new(),
            used: String::new(),
            total: String::new(),
            currency: "USD".into(),
            divisor: "1".into(),
            api_key_header: false,
            refresh: String::new(),
        }
    }
}

impl Draft {
    pub fn clear(&mut self) {
        for text in [
            &mut self.server,
            &mut self.user_id,
            &mut self.endpoint,
            &mut self.remaining,
            &mut self.used,
            &mut self.total,
            &mut self.refresh,
        ] {
            text.zeroize();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, mode: Mode) {
        input(ui, "HTTPS server address", &mut self.server, 256);
        if mode == Mode::NewApiAccount {
            input(ui, "Legacy user ID (optional)", &mut self.user_id, 20);
        }
        if mode == Mode::Sub2Api {
            let edit = eframe::egui::TextEdit::singleline(&mut self.refresh).password(true);
            private_field(
                ui,
                "limit-refresh",
                "Refresh token (optional)",
                edit,
                super::MAX_KEY_LENGTH,
            );
            let text = "It renews an ended access token and counts once, so don't use it in another app too.";
            rows::note(ui, text);
        }
        if mode == Mode::Custom {
            for (label, value, limit) in [
                ("Balance path", &mut self.endpoint, 256),
                ("JSON field for remaining balance", &mut self.remaining, 160),
                (
                    "JSON field for used balance (optional)",
                    &mut self.used,
                    160,
                ),
                (
                    "JSON field for total balance (optional)",
                    &mut self.total,
                    160,
                ),
                ("Balance currency", &mut self.currency, 8),
                ("Unit divisor", &mut self.divisor, 24),
            ] {
                input(ui, label, value, limit);
            }
            rows::switch_row(ui, "Use X-API-Key header", &mut self.api_key_header);
        }
    }

    pub fn renews(&self) -> bool {
        !self.refresh.trim().is_empty()
    }

    pub fn request(&self, mode: Mode) -> Option<Request> {
        if mode == Mode::Sub2Api && self.renews() && !valid_key(self.refresh.trim()) {
            return None;
        }
        let origin = Destination::parse(&self.server)?;
        let route = if mode == Mode::Custom {
            custom_route(&self.endpoint)?
        } else {
            mode.endpoint()
        };
        let base = match mode {
            Mode::Custom => origin.base.as_str(),
            Mode::Sub2Api => sub2api_base_path(&origin.base),
            _ => origin.base.strip_suffix("/v1").unwrap_or(&origin.base),
        };
        let route = format!("{base}{route}");
        let user_id = self.user_id.trim();
        let user_id = if mode == Mode::NewApiAccount && !user_id.is_empty() {
            positive_id(user_id).then(|| user_id.to_owned()).map(Some)?
        } else {
            None
        };
        let custom = if mode == Mode::Custom {
            let currency = self.currency.trim();
            let divisor: f64 = self.divisor.trim().parse().ok()?;
            if !(3..=8).contains(&currency.len())
                || !currency.bytes().all(|byte| byte.is_ascii_uppercase())
                || !(0.0 < divisor && divisor <= 1e15)
            {
                return None;
            }
            Some(Custom {
                field: field_path(&self.remaining)?,
                used: optional_field(&self.used)?,
                total: optional_field(&self.total)?,
                currency: currency.into(),
                divisor,
                api_key_header: self.api_key_header,
            })
        } else {
            None
        };
        Some(Request {
            origin,
            mode,
            route,
            user_id,
            custom,
        })
    }
}

fn input(ui: &mut Ui, name: &str, value: &mut String, limit: usize) {
    rows::field(ui, name, rows::text_edit(value).char_limit(limit));
}

#[derive(Debug)]
struct Destination {
    host: String,
    port: u16,
    base: String,
}

impl Destination {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() > 256
            || !text.starts_with("https://")
            || text.contains(['#', '?', '\\', '%', '@'])
        {
            return None;
        }
        let uri: Uri = text.parse().ok()?;
        let authority = uri.authority()?;
        let host = authority.host();
        if host.is_empty()
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        {
            return None;
        }
        let port = if authority.as_str().contains(':') {
            authority.port_u16().filter(|&port| port != 0)?
        } else {
            443
        };
        let base = uri.path().strip_suffix('/').unwrap_or(uri.path());
        if !base.is_empty() {
            custom_route(base)?;
        }
        Some(Self {
            host: host.into(),
            port,
            base: base.into(),
        })
    }
}

fn custom_route(text: &str) -> Option<&str> {
    let text = text.trim();
    let route = text.strip_prefix('/')?;
    let path = route.strip_suffix('/').unwrap_or(route);
    (!path.is_empty()
        && text.len() <= 256
        && path.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..")
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        }))
    .then_some(text)
}

fn field_path(path: &str) -> Option<Vec<String>> {
    let path = path.trim();
    let parts: Vec<_> = path.split('.').collect();
    (path.len() <= 160
        && parts.len() <= 12
        && parts.iter().all(|part| {
            !matches!(*part, "" | "__proto__" | "prototype" | "constructor")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        }))
    .then(|| parts.into_iter().map(str::to_owned).collect())
}

fn positive_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.bytes().any(|byte| byte != b'0')
}

fn sub2api_base_path(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    let split = path.len().saturating_sub(3);
    if path
        .get(split..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("/v1"))
    {
        &path[..split]
    } else {
        path
    }
}

fn optional_field(path: &str) -> Option<Option<Vec<String>>> {
    if path.trim().is_empty() {
        Some(None)
    } else {
        field_path(path).map(Some)
    }
}

pub(super) struct Request {
    origin: Destination,
    mode: Mode,
    route: String,
    user_id: Option<String>,
    custom: Option<Custom>,
}

struct Custom {
    field: Vec<String>,
    used: Option<Vec<String>>,
    total: Option<Vec<String>>,
    currency: String,
    divisor: f64,
    api_key_header: bool,
}

#[derive(serde::Deserialize)]
pub(super) struct Sub2ApiAccountsFixture {
    sub2api: [Sub2ApiAccountFixture; 2],
}

#[derive(serde::Deserialize)]
struct Sub2ApiAccountFixture {
    server: String,
    quota: Value,
    #[serde(default)]
    month: Option<Value>,
}

impl Sub2ApiAccountsFixture {
    pub(super) fn read(self) -> Result<Snapshot, Error> {
        let [first, second] = self.sub2api;
        let check = |fixture: Sub2ApiAccountFixture| {
            let request = Draft {
                server: fixture.server,
                ..Draft::default()
            }
            .request(Mode::Sub2Api)
            .ok_or(Error::Invalid)?;
            request.check_with(
                "fixture-key",
                fixture.month.is_some(),
                &AtomicBool::new(false),
                |_, _, route, _| {
                    let value = if route == request.route {
                        &fixture.quota
                    } else if route.ends_with("/api/v1/usage/stats?period=month") {
                        fixture.month.as_ref().ok_or(http::Error::Status(404))?
                    } else {
                        return Err(http::Error::Status(404));
                    };
                    Ok(value.to_string().into_bytes())
                },
            )
        };
        let mut snapshot = check(first)?;
        snapshot.rows.extend(check(second)?.rows);
        Ok(snapshot)
    }
}

impl Request {
    pub fn origin(&self) -> String {
        if self.origin.port == 443 {
            self.origin.host.clone()
        } else {
            format!("{}:{}", self.origin.host, self.origin.port)
        }
    }

    pub fn check(&self, key: &str, spend: bool, cancel: &AtomicBool) -> Result<Snapshot, Error> {
        self.check_with(key, spend, cancel, |host, port, route, auth| {
            http::get_at(host, port, route, auth)
        })
    }

    fn check_with(
        &self,
        key: &str,
        spend: bool,
        cancel: &AtomicBool,
        mut get: impl FnMut(&str, u16, &str, Option<http::Auth<'_>>) -> Result<Vec<u8>, http::Error>,
    ) -> Result<Snapshot, Error> {
        if !valid_key(key) {
            return Err(Error::Unauthorized);
        }
        let mut read = |route: &str, auth| {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Unavailable);
            }
            let bytes = get(&self.origin.host, self.origin.port, route, auth)?;
            serde_json::from_slice::<Value>(&bytes).map_err(|_| Error::Invalid)
        };
        let mut exports = true;
        let unit = if matches!(self.mode, Mode::NewApiAccount | Mode::NewApiKey) {
            let base = self
                .origin
                .base
                .strip_suffix("/v1")
                .unwrap_or(&self.origin.base);
            read(&format!("{base}/api/status"), None)
                .ok()
                .filter(|body| body["success"] != false && body["code"] != false)
                .inspect(|body| exports = body["data"]["enable_data_export"] != false)
                .and_then(|body| number(&body["data"]["quota_per_unit"]))
                .filter(|&unit| unit > 0.0)
        } else {
            None
        };
        let auth = if self
            .custom
            .as_ref()
            .is_some_and(|custom| custom.api_key_header)
        {
            http::Auth::ApiKey(key)
        } else {
            http::Auth::Bearer(key, self.user_id.as_deref())
        };
        let data = read(&self.route, Some(auth))?;
        let mut rows = self.parse(&data, unit)?;
        if spend
            && let Some(row) = rows.first_mut()
            && let Some(spend) = &mut row.spend
        {
            // The balance stands without them.
            let deadline = Instant::now() + Duration::from_secs(10);
            for (route, period) in self.spend_routes(exports, Local::now()) {
                if Instant::now() < deadline
                    && let Ok(answer) = read(&route, Some(auth))
                {
                    self.add_spend(spend, period, &answer, unit);
                    if self.mode == Mode::Sub2Api
                        && matches!(period, Period::Month)
                        && number(&answer["code"]) == Some(0.0)
                    {
                        row.local_details.extend(sub2api_details(&answer["data"]));
                    }
                }
            }
        }
        let rows = identify(rows, self.sub2api_identity(&data["data"]["id"]));
        let notices =
            if unit.is_none() && matches!(self.mode, Mode::NewApiAccount | Mode::NewApiKey) {
                vec!["The server did not supply a conversion rate. Amounts use its quota units."]
            } else {
                Vec::new()
            };
        Ok(Snapshot {
            rows,
            observed: Utc::now(),
            spending_enabled: None,
            plan: None,
            notices,
            accounts: Vec::new(),
            name: None,
        })
    }

    /// Where the server says what was spent, and for how long.
    fn spend_routes(&self, exports: bool, now: DateTime<Local>) -> Vec<(String, Period)> {
        let Some(base) = self.route.strip_suffix(self.mode.endpoint()) else {
            return Vec::new();
        };
        match self.mode {
            Mode::NewApiAccount if exports => {
                let today = now.date_naive();
                let days = [
                    (today, Period::Today),
                    (today - TimeDelta::days(6), Period::Week),
                    (today - TimeDelta::days(today.day0().into()), Period::Month),
                ];
                let starts = days.into_iter().filter_map(|(day, period)| {
                    let start = day.and_time(NaiveTime::MIN).and_local_timezone(Local);
                    Some((start.earliest()?.timestamp(), period))
                });
                // The server counts whole hours in UTC, so a day that begins within one
                // can't be told apart from the day before.
                let whole = starts.filter(|(start, _)| start % 3600 == 0);
                let end = now.timestamp();
                let route = |(start, period)| {
                    let days = format!("start_timestamp={start}&end_timestamp={end}");
                    (
                        format!("{base}/api/data/self?{days}&default_time=day"),
                        period,
                    )
                };
                whole.map(route).collect()
            }
            Mode::Sub2Api => vec![
                (
                    format!("{base}/api/v1/usage/stats?period=month"),
                    Period::Month,
                ),
                (
                    format!("{base}/api/v1/usage/dashboard/stats"),
                    Period::Total,
                ),
            ],
            _ => Vec::new(),
        }
    }

    fn add_spend(&self, spend: &mut Spend, period: Period, answer: &Value, unit: Option<f64>) {
        let data = &answer["data"];
        let amount = match self.mode {
            Mode::NewApiAccount if answer["success"] != false && answer["code"] != false => {
                let amounts = data.as_array().into_iter().flatten();
                let amounts = amounts.map(|row| number(&row["quota"]).filter(|own| *own >= 0.0));
                let sum: Option<f64> = amounts.sum();
                let sum = sum.filter(|_| data.is_array());
                sum.zip(unit).and_then(|(sum, unit)| scaled(sum, unit))
            }
            Mode::Sub2Api if number(&answer["code"]) == Some(0.0) => {
                number(&data["total_actual_cost"])
            }
            _ => None,
        };
        let field = match period {
            Period::Today => &mut spend.today,
            Period::Week => &mut spend.week,
            Period::Month => &mut spend.month,
            Period::Total => &mut spend.total,
        };
        *field = amount.or(*field);
    }

    /// The next access token, and the fields with the next refresh token.
    pub fn renew(
        &self,
        draft: &Draft,
        post: impl FnOnce(&str, u16, &str, &[u8]) -> Result<Vec<u8>, http::Error>,
    ) -> Result<(String, Draft), Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            refresh_token: &'a str,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Tokens {
            access_token: Token,
            refresh_token: Token,
        }
        #[derive(Deserialize)]
        struct Answer {
            #[serde(default)]
            code: Value,
            #[serde(default)]
            data: Option<Tokens>,
        }
        let base = self.route.strip_suffix(self.mode.endpoint());
        let route = format!("{}/api/v1/auth/refresh", base.ok_or(Error::Invalid)?);
        let refresh_token = draft.refresh.trim();
        let body = serde_json::to_vec(&Body { refresh_token }).map_err(|_| Error::Invalid)?;
        let body = Zeroizing::new(body);
        let answer = post(&self.origin.host, self.origin.port, &route, &body)?;
        let answer = Zeroizing::new(answer);
        let answer: Answer = serde_json::from_slice(&answer).map_err(|_| Error::Invalid)?;
        let tokens = answer.data.filter(|tokens| {
            number(&answer.code) == Some(0.0)
                && valid_key(&tokens.access_token.0)
                && valid_key(&tokens.refresh_token.0)
        });
        let tokens = tokens.ok_or(Error::Unauthorized)?;
        let mut next = draft.clone();
        next.refresh.zeroize();
        next.refresh.push_str(&tokens.refresh_token.0);
        Ok((tokens.access_token.0.to_string(), next))
    }

    fn sub2api_identity(&self, id: &Value) -> Option<AccountIdentity> {
        if self.mode != Mode::Sub2Api {
            return None;
        }
        let id = if let Some(id) = id.as_str().filter(|id| positive_id(id)) {
            id.trim_start_matches('0').to_owned()
        } else {
            const JS_MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
            id.as_u64()
                .filter(|id| (1..=JS_MAX_SAFE_INTEGER).contains(id))?
                .to_string()
        };
        let host = self.origin.host.to_ascii_lowercase();
        // JavaScript URL normalization also accepts shorthand IPv4 addresses.
        // Only link a numeric host when Rust can verify the same canonical address.
        let last = host.rsplit('.').next()?;
        let numeric_host = last.bytes().all(|byte| byte.is_ascii_digit())
            || last.strip_prefix("0x").is_some_and(|hex| {
                !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
        if numeric_host && host.parse::<std::net::Ipv4Addr>().is_err() {
            return None;
        }
        let base = self.route.strip_suffix(Mode::Sub2Api.endpoint())?;
        let authority = self.origin().to_ascii_lowercase();
        let url = format!("https://{authority}{base}");
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::ThirdParty,
            &["sub2api", &url, &id],
        ))
    }

    fn parse(&self, payload: &Value, unit: Option<f64>) -> Result<Vec<Reading>, Error> {
        if payload["success"] == false || payload["code"] == false {
            return Err(Error::Unavailable);
        }
        let data = &payload["data"];
        let result = match self.mode {
            Mode::NewApiAccount => {
                let remaining = number(&data["quota"]);
                let mut row = if data["unlimited_quota"] == true || remaining == Some(-1.0) {
                    meter("Account quota", Amount::Unlimited, None)
                } else {
                    quota_row(
                        "Account balance",
                        remaining,
                        number(&data["used_quota"]),
                        unit,
                    )?
                };
                if let Some(requests) = count(&data["request_count"]) {
                    row.local_details
                        .push(LocalDetail::Count("Requests", requests));
                }
                if let Some(group) = label(&data["group"])
                    .map(str::trim)
                    .filter(|group| !has_address(group))
                {
                    row.local_details.push(LocalDetail::Text(
                        "Quota group",
                        group.chars().take(64).collect(),
                    ));
                }
                vec![row]
            }
            Mode::NewApiKey => {
                let mut row = if data["unlimited_quota"] == true {
                    meter("Token quota", Amount::NoKeyCap, None)
                } else {
                    quota_row(
                        "Token balance",
                        number(&data["total_available"]),
                        number(&data["total_used"]),
                        unit,
                    )?
                };
                if let Some(expires) = data["expires_at"]
                    .as_i64()
                    .filter(|&time| time > 0)
                    .and_then(|time| DateTime::<Utc>::from_timestamp(time, 0))
                {
                    let expires = format!("Key expires {}", expires.format("%Y-%m-%d %H:%M UTC"));
                    row.detail =
                        Some(row.detail.as_ref().map_or_else(
                            || expires.clone(),
                            |detail| format!("{detail} · {expires}"),
                        ));
                }
                let mut rows = vec![row];
                if let Some(remaining) = number(&data["user_quota"]["total_available"]) {
                    rows.push(quota_row(
                        "Account balance",
                        Some(remaining),
                        number(&data["user_quota"]["total_used"]),
                        unit,
                    )?);
                }
                rows
            }
            Mode::Sub2Api if number(&payload["code"]) == Some(0.0) && account_id(&data["id"]) => {
                vec![quota_row(
                    "Account balance",
                    number(&data["balance"]),
                    None,
                    Some(1.0),
                )?]
            }
            Mode::Sub2Api => return Err(Error::Invalid),
            Mode::Custom => {
                let custom = self.custom.as_ref().ok_or(Error::Invalid)?;
                let amount = |parts: &[String]| {
                    parts
                        .iter()
                        .try_fold(payload, |value, part| {
                            if value.is_array() {
                                value.get(part.parse::<usize>().ok()?)
                            } else {
                                value.get(part)
                            }
                        })
                        .and_then(number)
                        .and_then(|value| scaled(value, custom.divisor))
                };
                let remaining = amount(&custom.field).ok_or(Error::Invalid)?;
                let mut row = balance("Available balance", &custom.currency, remaining);
                let total = custom
                    .total
                    .as_deref()
                    .map(|path| {
                        amount(path)
                            .filter(|&total| total >= remaining)
                            .ok_or(Error::Invalid)
                    })
                    .transpose()?;
                let used = custom
                    .used
                    .as_deref()
                    .and_then(amount)
                    .or_else(|| total.map(|total| total - remaining));
                row.detail = match (used.map(shown), total.map(shown)) {
                    (Some(used), Some(total)) => {
                        Some(format!("{used} of {total} {} used", custom.currency))
                    }
                    (Some(used), None) => Some(format!("{used} {} used", custom.currency)),
                    _ => None,
                };
                row.spend_detail = row.detail.is_some();
                vec![row]
            }
        };
        Ok(result)
    }
}

fn account_id(value: &Value) -> bool {
    match value {
        Value::String(value) => positive_id(value),
        _ => value.as_u64().is_some_and(|id| id != 0),
    }
}

fn quota_row(
    label: &'static str,
    remaining: Option<f64>,
    used: Option<f64>,
    unit: Option<f64>,
) -> Result<Reading, Error> {
    let divisor = unit.unwrap_or(1.0);
    let total = remaining
        .and_then(|value| scaled(value, divisor))
        .ok_or(Error::Invalid)?;
    let mut row = if unit.is_some() {
        usd(label, total)
    } else {
        meter(label, Amount::QuotaUnits(shown(total).to_string()), None)
    };
    let used = used.and_then(|value| scaled(value, divisor));
    if unit.is_some() {
        row.spend = Some(Spend {
            currency: "USD".into(),
            total: used,
            ..Spend::default()
        });
    }
    if let Some(used) = used {
        let unit_label = if unit.is_some() { "USD" } else { "quota units" };
        row.detail = Some(format!("{} {unit_label} used", shown(used)));
        row.spend_detail = unit.is_some();
        let limit = total + used;
        if limit.is_finite() {
            let value = if unit.is_some() {
                written("USD", &money(limit))
            } else {
                shown(limit).to_string()
            };
            let label = if unit.is_some() {
                "Total quota"
            } else {
                "Total quota units"
            };
            row.local_details.push(LocalDetail::Text(label, value));
        }
    }
    Ok(row)
}

fn count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str()?.parse().ok())
        .or_else(|| {
            number(value)
                .filter(|n| (0.0..u64::MAX as f64).contains(n))
                .map(|n| n as u64)
        })
}

fn sub2api_details(data: &Value) -> impl Iterator<Item = LocalDetail> {
    let counters = [
        ("Month requests", "total_requests"),
        ("Month tokens", "total_tokens"),
        ("Input tokens", "total_input_tokens"),
        ("Output tokens", "total_output_tokens"),
    ];
    let counts = counters.into_iter().filter_map(move |(label, field)| {
        count(&data[field]).map(|number| LocalDetail::Count(label, number))
    });
    let cache = count(&data["total_cache_read_tokens"])
        .unwrap_or_default()
        .checked_add(count(&data["total_cache_creation_tokens"]).unwrap_or_default())
        .filter(|total| *total > 0)
        .map(|total| LocalDetail::Count("Cache tokens", total));
    let nonnegative = |field: &str| number(&data[field]).filter(|amount| *amount >= 0.0);
    let duration = nonnegative("average_duration_ms").map(|ms| {
        let value = match ms {
            ms if ms < 1_000.0 => format!("{ms:.0} ms"),
            ms if ms < 10_000.0 => format!("{:.1} s", ms / 1_000.0),
            ms => format!("{:.0} s", ms / 1_000.0),
        };
        LocalDetail::Text("Average response time", value)
    });
    let standard = nonnegative("total_cost")
        .map(|amount| LocalDetail::Text("Standard cost", written("USD", &money(amount))));
    counts.chain(cache).chain(duration).chain(standard)
}

fn scaled(value: f64, divisor: f64) -> Option<f64> {
    let result = value / divisor;
    result.is_finite().then_some(result)
}
