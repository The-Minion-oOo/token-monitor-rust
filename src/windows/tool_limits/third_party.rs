use ::http::Uri;
use chrono::{DateTime, Utc};
use eframe::egui::{TextEdit, Ui};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroize;

#[cfg(test)]
mod tests;

use super::{
    AccountIdentity, AccountProvider, Error, http,
    readings::{Amount, Reading, Snapshot, identify, meter, number},
    valid_key,
};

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
        ] {
            text.zeroize();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, mode: Mode) -> bool {
        let mut changed = input(ui, "HTTPS server address", &mut self.server, 256);
        if mode == Mode::NewApiAccount {
            changed |= input(ui, "Legacy user ID (optional)", &mut self.user_id, 20);
        }
        if mode == Mode::Custom {
            changed |= input(ui, "Balance path", &mut self.endpoint, 256);
            changed |= input(
                ui,
                "JSON field for remaining balance",
                &mut self.remaining,
                160,
            );
            changed |= input(
                ui,
                "JSON field for used balance (optional)",
                &mut self.used,
                160,
            );
            changed |= input(
                ui,
                "JSON field for total balance (optional)",
                &mut self.total,
                160,
            );
            changed |= input(ui, "Balance currency", &mut self.currency, 8);
            changed |= input(ui, "Unit divisor", &mut self.divisor, 24);
            changed |= ui
                .checkbox(&mut self.api_key_header, "Use X-API-Key header")
                .changed();
        }
        changed
    }

    pub fn request(&self, mode: Mode) -> Option<Request> {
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

fn input(ui: &mut Ui, name: &str, value: &mut String, limit: usize) -> bool {
    let label = ui.label(name);
    ui.add(TextEdit::singleline(value).char_limit(limit))
        .labelled_by(label.id)
        .changed()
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
            let payload = serde_json::to_vec(&fixture.quota).map_err(|_| Error::Invalid)?;
            request.check_with("fixture-key", &AtomicBool::new(false), |_, _, _, _| {
                Ok(payload.clone())
            })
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

    pub fn check(&self, key: &str, cancel: &AtomicBool) -> Result<Snapshot, Error> {
        self.check_with(key, cancel, |host, port, route, auth| {
            http::get_at(host, port, route, auth)
        })
    }

    fn check_with(
        &self,
        key: &str,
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
        let unit = if matches!(self.mode, Mode::NewApiAccount | Mode::NewApiKey) {
            let base = self
                .origin
                .base
                .strip_suffix("/v1")
                .unwrap_or(&self.origin.base);
            read(&format!("{base}/api/status"), None)
                .ok()
                .filter(|body| body["success"] != false && body["code"] != false)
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
        let rows = self.parse(&data, unit)?;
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
        })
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
                if data["unlimited_quota"] == true || remaining == Some(-1.0) {
                    vec![meter("Account quota", Amount::Unlimited, None)]
                } else {
                    vec![quota_row(
                        "Account balance",
                        remaining,
                        number(&data["used_quota"]),
                        unit,
                    )?]
                }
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
                let mut balance = meter(
                    "Available balance",
                    Amount::Balance {
                        currency: custom.currency.clone(),
                        total: remaining.to_string(),
                    },
                    None,
                );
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
                balance.detail = match (used, total) {
                    (Some(used), Some(total)) => {
                        Some(format!("{used} of {total} {} used", custom.currency))
                    }
                    (Some(used), None) => Some(format!("{used} {} used", custom.currency)),
                    _ => None,
                };
                vec![balance]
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
    let text = total.to_string();
    let amount = if unit.is_some() {
        Amount::Balance {
            currency: "USD".into(),
            total: text,
        }
    } else {
        Amount::QuotaUnits(text)
    };
    let mut row = meter(label, amount, None);
    if let Some(used) = used.and_then(|value| scaled(value, divisor)) {
        let unit_label = if unit.is_some() { "USD" } else { "quota units" };
        row.detail = Some(format!("{used} {unit_label} used"));
    }
    Ok(row)
}

fn scaled(value: f64, divisor: f64) -> Option<f64> {
    let result = value / divisor;
    result.is_finite().then_some(result)
}
