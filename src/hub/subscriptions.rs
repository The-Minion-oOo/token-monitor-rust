//! The one list of subscriptions that every device on a Hub shares, in the shape of Javis v0.113.0.
//!
//! A Hub checks each record again instead of trusting it. The desktop app checks its own records
//! the same way before it sends them, so both see the same record.

use super::shared_settings::{Refusal, WAIT, edit, trim};
use super::{ServerState, authorized, no_store, reply, unauthorized};
use axum::extract::{FromRequest, Request, State};
use axum::response::{IntoResponse, Response};
use axum::{Json, body::Bytes};
use base64::{Engine, prelude::BASE64_STANDARD};
use chrono::{DateTime, Months, NaiveDate, SecondsFormat, TimeDelta, Utc};
use http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) const VERSION: u64 = 2;
pub(super) const FILE: &str = "hub-subscriptions.json";
/// The largest amount JavaScript also reads exactly.
pub(crate) const MAX_AMOUNT: u64 = 1 << 53;
/// The currencies with an exchange rate. A Hub refuses a record in any other one.
pub(crate) const CURRENCIES: [&str; 15] = [
    "USD", "AUD", "BRL", "CAD", "CHF", "CNY", "EUR", "GBP", "HKD", "INR", "JPY", "KRW", "SGD",
    "TRY", "TWD",
];
const CUSTOM: &str = "custom";
const MAX_ICON: usize = 24 * 1024;
const ICON: &str = "data:image/png;base64,";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Document {
    pub version: u64,
    /// Also names the list a change was made from. Empty until the first write.
    pub updated_at: String,
    pub subscriptions: Vec<Value>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            version: VERSION,
            updated_at: String::new(),
            subscriptions: Vec::new(),
        }
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => trim(text).to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn lower(value: &Value) -> String {
    text(value).to_lowercase()
}

fn number(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => trim(text).parse().ok(),
        _ => None,
    };
    number.filter(|number: &f64| number.is_finite())
}

/// Hundredths of a unit.
fn minor(value: &Value) -> Result<u64, String> {
    let amount = number(value).map_or(0.0, |amount| (amount + 0.5).floor().max(0.0));
    if amount > MAX_AMOUNT as f64 {
        return Err("an amount is too large".into());
    }
    Ok(amount as u64)
}

fn date(value: &Value) -> Option<NaiveDate> {
    let text = text(value);
    let digits = |(place, byte): (usize, u8)| match place {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    };
    (text.len() == 10 && text.bytes().enumerate().all(digits))
        .then(|| text.parse().ok())
        .flatten()
}

fn currency(value: &Value) -> &'static str {
    let code = text(value).to_uppercase();
    let known = CURRENCIES.into_iter().find(|known| *known == code);
    known.unwrap_or("USD")
}

fn unsupported(value: &Value) -> Result<(), String> {
    let code = text(value).to_uppercase();
    if code.is_empty() || CURRENCIES.contains(&code.as_str()) {
        Ok(())
    } else {
        let code: String = code.chars().take(16).collect();
        Err(format!("unsupported currency: {code}"))
    }
}

fn id(value: &Value, prefix: &str) -> String {
    match text(value) {
        id if id.is_empty() => format!("{prefix}_{}", uuid::Uuid::new_v4().simple()),
        id => id,
    }
}

fn months(period: &Value) -> Months {
    let count = period["intervalCount"].as_u64().unwrap_or(1) as u32;
    let year = period["interval"] == "year";
    Months::new(if year { count * 12 } else { count })
}

/// The day a plan stops for good.
fn stop(period: &Value) -> Option<NaiveDate> {
    date(&period["endDate"]).or_else(|| {
        (period["autoRenew"] == false)
            .then(|| date(&period["startDate"])?.checked_add_months(months(period)))
            .flatten()
    })
}

fn period(input: &Value) -> Result<Option<Value>, String> {
    let Some(start) = date(&input["startDate"]).filter(|_| input.is_object()) else {
        return Ok(None);
    };
    let renews = input["autoRenew"] != false;
    let end = date(&input["endDate"]).filter(|end| *end > start);
    let moved = date(&input["nextRenewalOverride"])
        .filter(|day| *day > start && (renews || end.is_some_and(|end| *day < end)));
    let count = number(&input["intervalCount"]).unwrap_or(1.0);
    Ok(Some(json!({
        "id": id(&input["id"], "per"),
        "planName": text(&input["planName"]),
        "amountMinor": minor(&input["amountMinor"])?,
        "currency": currency(&input["currency"]),
        "interval": if lower(&input["interval"]) == "year" { "year" } else { "month" },
        "intervalCount": (count + 0.5).floor().clamp(1.0, 24.0) as u64,
        "startDate": start,
        "endDate": end,
        "autoRenew": renews,
        "nextRenewalOverride": moved,
    })))
}

/// Plans in date order. Each one stops where the next begins.
fn periods(input: &Value) -> Result<Vec<Value>, String> {
    let mut seen = BTreeSet::new();
    let mut plans = Vec::new();
    for entry in input.as_array().into_iter().flatten() {
        if let Some(plan) = period(entry)?
            && seen.insert(text(&plan["id"]))
        {
            plans.push(plan);
        }
    }
    plans.sort_by_key(|plan| date(&plan["startDate"]));
    for index in 1..plans.len() {
        let next = date(&plans[index]["startDate"]);
        let plan = &mut plans[index - 1];
        if stop(plan).is_none_or(|stop| Some(stop) > next) {
            plan["endDate"] = json!(next);
            plan["autoRenew"] = false.into();
            let moved = date(&plan["nextRenewalOverride"]).filter(|day| Some(*day) < next);
            plan["nextRenewalOverride"] = json!(moved);
        }
    }
    Ok(plans)
}

/// Payments, newest first.
fn top_ups(input: &Value) -> Result<Vec<Value>, String> {
    let mut entries = Vec::new();
    for entry in input.as_array().into_iter().flatten() {
        let Some(day) = date(&entry["date"]) else {
            continue;
        };
        let credit = number(&entry["creditAmountMinor"]).is_some_and(|credit| credit > 0.0);
        let code = &entry["creditCurrency"];
        entries.push(json!({
            "id": id(&entry["id"], "top"),
            "date": day,
            "amountMinor": minor(&entry["amountMinor"])?,
            "creditAmountMinor": credit.then(|| minor(&entry["creditAmountMinor"])).transpose()?,
            "creditCurrency": if credit && !text(code).is_empty() { currency(code) } else { "" },
        }));
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(date(&entry["date"])));
    Ok(entries)
}

/// Whether this is a whole 64 × 64 PNG with image data in it.
fn icon(value: &str) -> bool {
    let Some(encoded) = value.strip_prefix(ICON).filter(|_| value.len() <= MAX_ICON) else {
        return false;
    };
    let Ok(bytes) = BASE64_STANDARD.decode(encoded) else {
        return false;
    };
    let head = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x40\0\0\0\x40";
    let Some(mut rest) = bytes.get(33..).filter(|_| bytes.starts_with(head)) else {
        return false;
    };
    let mut image = false;
    while let Some((length, tail)) = rest.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some(next) = tail.get(length.saturating_add(8)..) else {
            return false;
        };
        match &tail[..4] {
            b"IDAT" => image |= length > 0,
            b"IEND" => return image && length == 0 && next.is_empty(),
            _ => (),
        }
        rest = next;
    }
    false
}

fn record(input: &Value, now: &str) -> Result<Option<Value>, String> {
    let provider = lower(&input["provider"]);
    if provider.is_empty() {
        return Ok(None);
    }
    let paid = lower(&input["kind"]) == "topup";
    let (mut plans, mut payments) = (Vec::new(), Vec::new());
    if paid {
        payments = top_ups(&input["topUps"])?;
    } else {
        plans = periods(&input["periods"])?;
        if plans.is_empty() {
            // A record from before plan history has its only plan at the top.
            let mut only = input.clone();
            only["id"] = "per_1".into();
            plans.extend(period(&only)?);
        }
    }
    if plans.is_empty() && payments.is_empty() {
        return Ok(None);
    }
    let custom = provider == CUSTOM;
    let bound = !custom && lower(&input["bindingMode"]) != "none";
    let mut result = json!({
        "id": id(&input["id"], "sub"),
        "provider": provider,
        "customName": if custom { text(&input["customName"]) } else { String::new() },
        "customColor": "",
    });
    if custom {
        let color = lower(&input["customColor"]);
        let hex = color.strip_prefix('#').unwrap_or_default();
        if hex.len() == 6 && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            result["customColor"] = color.into();
        }
    }
    if let Some(name) = input["customAccountName"].as_str().map(trim)
        && !bound
        && !name.is_empty()
    {
        result["customAccountName"] = name.into();
    }
    if let Some(value) = input["customIcon"]
        .as_str()
        .filter(|icon_| custom && icon(icon_))
    {
        result["customIcon"] = value.into();
        if input["customIconMonochrome"] == true {
            result["customIconMonochrome"] = true.into();
        }
    }
    result["kind"] = if paid { "topup" } else { "subscription" }.into();
    result["bindingMode"] = if bound { "account" } else { "none" }.into();
    let part = |key: &str| {
        let value = &input["binding"][key];
        if bound { text(value) } else { String::new() }
    };
    result["binding"] = json!({
        "profileName": part("profileName"),
        "accountKey": part("accountKey"),
        "accountEmail": part("accountEmail").to_lowercase(),
    });
    // The top of a record repeats its latest plan.
    let latest = plans.last().cloned();
    let top = match &latest {
        Some(plan) => plan.clone(),
        None => {
            let mut only = input.clone();
            only["startDate"] = "2000-01-01".into();
            period(&only)?.expect("a dated period")
        }
    };
    result["periods"] = plans.into();
    for key in [
        "planName",
        "amountMinor",
        "currency",
        "interval",
        "intervalCount",
    ] {
        result[key] = top[key].clone();
    }
    let dated = |key: &str| {
        latest
            .as_ref()
            .map_or(Value::Null, |plan| plan[key].clone())
    };
    result["startDate"] = dated("startDate");
    result["topUps"] = payments.into();
    result["autoRenew"] = top["autoRenew"].clone();
    result["nextRenewalOverride"] = dated("nextRenewalOverride");
    result["endDate"] = dated("endDate");
    result["note"] = text(&input["note"]).into();
    result["updatedAt"] = match text(&input["updatedAt"]) {
        time if time.is_empty() => now.into(),
        time => time.into(),
    };
    Ok(Some(result))
}

/// The records as every device sees them. One that says nothing is left out. One that can't be kept
/// as it was entered refuses the list.
pub(crate) fn normalize(list: &[Value]) -> Result<Vec<Value>, String> {
    for entry in list {
        let codes = [&entry["currency"]].into_iter();
        let inside = |list: &'static str, key: &'static str| {
            let entries = entry[list].as_array().into_iter().flatten();
            entries.map(move |entry| &entry[key])
        };
        codes
            .chain(inside("periods", "currency"))
            .chain(inside("topUps", "creditCurrency"))
            .try_for_each(unsupported)?;
    }
    let now = stamp("");
    let mut seen = BTreeSet::new();
    let mut records = Vec::new();
    for entry in list {
        if let Some(record) = record(entry, &now)?
            && seen.insert(text(&record["id"]))
        {
            records.push(record);
        }
    }
    Ok(records)
}

/// The time of a change, always later than the one before it.
pub(crate) fn stamp(previous: &str) -> String {
    let previous = DateTime::parse_from_rfc3339(previous)
        .ok()
        .and_then(|time| time.to_utc().checked_add_signed(TimeDelta::milliseconds(1)));
    let now = Utc::now();
    previous
        .map_or(now, |previous| previous.max(now))
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

#[derive(Clone, Default)]
pub(super) struct Store {
    path: Option<Arc<PathBuf>>,
    document: Arc<Document>,
    damaged: bool,
}

pub(super) enum Fault {
    BadRequest(String),
    Stale(Arc<Document>),
    Unavailable,
}

impl Store {
    pub(super) fn open(path: Option<PathBuf>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        // One record that can't be read refuses the file, so that a later write can't erase it.
        let loaded = crate::profile_json::read::<Document>(&path)
            .ok()
            .filter(|document| {
                document.version == VERSION
                    && normalize(&document.subscriptions)
                        .is_ok_and(|records| records == document.subscriptions)
            });
        Self {
            damaged: loaded.is_none(),
            document: Arc::new(loaded.unwrap_or_default()),
            path: Some(Arc::new(path)),
        }
    }

    pub(super) fn get(&self) -> Result<Arc<Document>, Fault> {
        if self.damaged {
            return Err(Fault::Unavailable);
        }
        Ok(Arc::clone(&self.document))
    }

    /// The version for the statistics. Nothing at all while the list can't be read.
    pub(super) fn version(&self) -> Option<&str> {
        (!self.damaged).then_some(self.document.updated_at.as_str())
    }

    /// Replaces the list, unless the one here is no longer the one the change was made from.
    pub(super) fn put(&mut self, list: &[Value], base: &str) -> Result<Arc<Document>, Fault> {
        let current = self.get()?;
        if !current.updated_at.is_empty() && current.updated_at != base {
            return Err(Fault::Stale(current));
        }
        let next = Arc::new(Document {
            version: VERSION,
            subscriptions: normalize(list).map_err(Fault::BadRequest)?,
            updated_at: stamp(&current.updated_at),
        });
        if let Some(path) = self.path.as_deref() {
            crate::profile_json::write(path, &*next).map_err(|_| Fault::Unavailable)?;
        }
        self.document = Arc::clone(&next);
        Ok(next)
    }
}

impl Document {
    fn response(&self, status: StatusCode) -> Response {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "Option::is_none")]
            ok: Option<bool>,
            #[serde(skip_serializing_if = "Option::is_none")]
            error: Option<&'static str>,
            #[serde(flatten)]
            document: &'a Document,
        }
        let stale = status == StatusCode::CONFLICT;
        let body = Body {
            ok: (!stale).then_some(true),
            error: stale.then_some("stale_write"),
            document: self,
        };
        no_store((status, Json(body)).into_response())
    }
}

impl Fault {
    fn response(self) -> Response {
        match self {
            Self::BadRequest(message) => reply(
                StatusCode::BAD_REQUEST,
                json!({"error":"bad_request","message":message}),
            ),
            Self::Stale(document) => document.response(StatusCode::CONFLICT),
            Self::Unavailable => reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error":"subscriptions_unavailable"}),
            ),
        }
    }
}

/// A read or a write, answered while its sender waits. It is unanswered if the sender goes away.
#[cfg(desktop)]
pub(crate) struct Exchange {
    /// The list to save and the version it was made from.
    pub edit: Option<(Vec<Value>, String)>,
    pub answer: std::sync::mpsc::Sender<Result<Document, Refused>>,
}

/// Why a Hub did not read or save the list.
#[cfg(desktop)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Refused {
    /// Another device changed the list first. This is what it is now, if the Hub says so.
    Stale(Option<Document>),
    /// The Hub is too old to save it.
    Outdated,
    Rejected,
    Unreachable,
    /// The answer doesn't confirm that anything was saved.
    Unconfirmed,
}

#[cfg(desktop)]
impl Store {
    /// The same for the app that runs this Hub. Returns whether the list changed.
    pub(super) fn exchange(&mut self, exchange: Exchange) -> bool {
        let saving = exchange.edit.is_some();
        let result = match &exchange.edit {
            Some((list, base)) => self.put(list, base),
            None => self.get(),
        };
        let saved = saving && result.is_ok();
        let answer = result
            .map(|list| (*list).clone())
            .map_err(|fault| match fault {
                Fault::Stale(current) => Refused::Stale(Some((*current).clone())),
                Fault::BadRequest(_) => Refused::Rejected,
                Fault::Unavailable => Refused::Unconfirmed,
            });
        let _ = exchange.answer.send(answer);
        saved
    }
}

pub(super) async fn get(State(state): State<ServerState>, headers: HeaderMap) -> Response {
    let latest = state.latest.borrow();
    if !authorized(&headers, &latest.secret) {
        return unauthorized();
    }
    let document = latest.subscriptions.get();
    drop(latest);
    document.map_or_else(Fault::response, |document| {
        document.response(StatusCode::OK)
    })
}

/// A device from before version 2 would write every record back without its newer fields.
pub(super) async fn outdated(State(state): State<ServerState>, request: Request) -> Response {
    if !authorized(request.headers(), &state.latest.borrow().secret) {
        return unauthorized();
    }
    // Closing with the list unread can cut the connection before the answer arrives.
    let _ = tokio::time::timeout(WAIT, Bytes::from_request(request, &state)).await;
    reply(
        StatusCode::UPGRADE_REQUIRED,
        json!({"error":"client_outdated",
            "message":"update Token Monitor on this device to edit subscriptions"}),
    )
}

pub(super) async fn put(State(state): State<ServerState>, request: Request) -> Response {
    edit(state, request, |latest, body: &Bytes| {
        let refused = |message: &str| Refusal(Fault::BadRequest(message.into()).response());
        let body: Map<String, Value> =
            serde_json::from_slice(body).map_err(|_| refused("the body must be a JSON object"))?;
        let list = body.get("subscriptions").and_then(Value::as_array);
        // Anything else would be stored as an empty list, which erases every record.
        let list = list.ok_or_else(|| refused("subscriptions must be an array"))?;
        let base = body.get("baseUpdatedAt").map(text).unwrap_or_default();
        let stored = latest.subscriptions.put(list, &base);
        let stored = stored.map_err(|fault| Refusal(fault.response()))?;
        Ok(stored.response(StatusCode::OK))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(record: Value) -> Value {
        normalize(&[record]).unwrap().remove(0)
    }

    #[test]
    fn a_record_from_before_plan_history_gets_its_plan() {
        let record = one(json!({
            "id":" sub_1 ","provider":" Codex ","planName":" Plus ","amountMinor":"1999.5",
            "currency":"eur","interval":"YEAR","intervalCount":99,"startDate":"2026-01-31",
            "endDate":"2025-01-01","binding":{"accountEmail":"You@Example.com"},"junk":1,
            "updatedAt":"2026-02-01T00:00:00.000Z",
        }));
        let plan = json!({"id":"per_1","planName":"Plus","amountMinor":2000,"currency":"EUR",
            "interval":"year","intervalCount":24,"startDate":"2026-01-31","endDate":null,
            "autoRenew":true,"nextRenewalOverride":null});
        let expected = json!({
            "id":"sub_1","provider":"codex","customName":"","customColor":"",
            "kind":"subscription","bindingMode":"account",
            "binding":{"profileName":"","accountKey":"","accountEmail":"you@example.com"},
            "periods":[plan],"planName":"Plus","amountMinor":2000,"currency":"EUR",
            "interval":"year","intervalCount":24,"startDate":"2026-01-31","topUps":[],
            "autoRenew":true,"nextRenewalOverride":null,"endDate":null,"note":"",
            "updatedAt":"2026-02-01T00:00:00.000Z",
        });
        // Javis compares the text of two records, so the order of the fields counts.
        assert_eq!(record.to_string(), expected.to_string());
        assert_eq!(one(record.clone()), record);
    }

    #[test]
    fn plans_follow_each_other_and_payments_start_with_the_newest() {
        let plan = |id: &str, start: &str| json!({"id":id,"startDate":start,"amountMinor":100});
        let mut moved = plan("a", "2026-01-15");
        moved["nextRenewalOverride"] = "2026-04-01".into();
        let record = one(json!({"provider":"claude","startDate":"2020-01-01",
            "periods":[plan("b", "2026-03-01"), moved, plan("b", "2026-05-01"), {"id":"none"}]}));
        assert!(record["id"].as_str().unwrap().starts_with("sub_"));
        let plans = record["periods"].as_array().unwrap();
        assert_eq!(plans.len(), 2);
        assert_eq!(plans[0]["endDate"], "2026-03-01");
        assert_eq!(plans[0]["autoRenew"], false);
        assert_eq!(plans[0]["nextRenewalOverride"], Value::Null);
        assert_eq!(record["startDate"], "2026-03-01");

        let ledger = one(json!({"provider":"kimi","kind":"topup","currency":"cny",
            "startDate":"2026-01-01","endDate":"2026-02-01","topUps":[
                {"id":"1","date":"2026-01-02","amountMinor":100,"creditCurrency":"USD"},
                {"id":"2","date":"2026-02-02","amountMinor":200,
                    "creditAmountMinor":2500,"creditCurrency":"usd"},
                {"id":"3","date":"2026-02-30"}]}));
        assert_eq!(ledger["currency"], "CNY");
        assert_eq!(ledger["periods"], json!([]));
        assert_eq!(
            (&ledger["startDate"], &ledger["endDate"]),
            (&Value::Null, &Value::Null)
        );
        assert_eq!(
            ledger["topUps"],
            json!([
                {"id":"2","date":"2026-02-02","amountMinor":200,
                    "creditAmountMinor":2500,"creditCurrency":"USD"},
                {"id":"1","date":"2026-01-02","amountMinor":100,
                    "creditAmountMinor":null,"creditCurrency":""},
            ])
        );
    }

    #[test]
    fn records_that_say_nothing_are_left_out_and_wrong_ones_refuse_the_list() {
        let plan = json!({"id":"a","provider":"codex","startDate":"2026-01-01"});
        let list = [
            plan.clone(),
            json!(null),
            json!([]),
            json!({"provider":""}),
            plan.clone(),
            json!({"id":"b","provider":"codex","kind":"topup","topUps":[]}),
            json!({"id":"c","provider":"codex","startDate":"soon"}),
        ];
        assert_eq!(normalize(&list).unwrap().len(), 1);
        for (key, value) in [
            ("currency", json!("XYZ")),
            ("periods", json!([{"currency":"XYZ"}])),
            ("topUps", json!([{"creditCurrency":"XYZ"}])),
            ("amountMinor", json!(1e300)),
        ] {
            let mut wrong = plan.clone();
            wrong[key] = value;
            assert!(normalize(&[plan.clone(), wrong]).is_err(), "{key}");
        }
    }

    #[test]
    fn a_custom_service_keeps_its_look_and_an_unbound_record_its_account() {
        let chunk = |kind: &[u8; 4], data: &[u8]| {
            let length = (data.len() as u32).to_be_bytes();
            [&length[..], kind, data, &[0; 4]].concat()
        };
        let head = [
            &64_u32.to_be_bytes()[..],
            &64_u32.to_be_bytes(),
            &[8, 6, 0, 0, 0],
        ]
        .concat();
        let image = |data: &[u8]| {
            let parts = [
                b"\x89PNG\r\n\x1a\n".to_vec(),
                chunk(b"IHDR", &head),
                chunk(b"IDAT", data),
                chunk(b"IEND", &[]),
            ];
            format!("{ICON}{}", BASE64_STANDARD.encode(parts.concat()))
        };
        let custom = |icon: String| {
            one(json!({"provider":"custom","customName":" Midjourney ",
            "customColor":"#AABBCC","customIcon":icon,"customIconMonochrome":true,
            "customAccountName":" Work ","binding":{"accountKey":"key"},"startDate":"2026-01-01"}))
        };
        let record = custom(image(&[1]));
        assert_eq!(record["customName"], "Midjourney");
        assert_eq!(record["customColor"], "#aabbcc");
        assert_eq!(record["customIcon"], image(&[1]));
        assert_eq!(record["customIconMonochrome"], true);
        assert_eq!(record["customAccountName"], "Work");
        assert_eq!(record["bindingMode"], "none");
        assert_eq!(record["binding"]["accountKey"], "");
        for damaged in [image(&[]), format!("{ICON}AAAA"), image(&[1; MAX_ICON])] {
            let record = custom(damaged);
            assert!(record.get("customIcon").is_none());
            assert!(record.get("customIconMonochrome").is_none());
        }
        let mut bound = record.clone();
        bound["provider"] = "codex".into();
        bound["bindingMode"] = "account".into();
        let bound = one(bound);
        assert_eq!(
            (&bound["customName"], &bound["customColor"]),
            (&json!(""), &json!(""))
        );
        assert!(bound.get("customAccountName").is_none() && bound.get("customIcon").is_none());
    }
}
