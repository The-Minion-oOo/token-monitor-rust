//! The plan of the Nous Portal account that Hermes Agent signs in to.

use super::readings::{
    Amount, Reading, Snapshot, identify, label, meter, money, person, plan_name, usd,
};
use super::{Error, http, sign_in};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

pub(super) fn check(token: &str, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    check_with(token, cancel, |host, route, headers| {
        let limit = http::RESPONSE_LIMIT;
        http::request(host, 443, route, http::Method::Get, headers, limit)
    })
}

fn check_with(
    token: &str,
    cancel: &AtomicBool,
    request: impl FnOnce(&str, &str, &[(&str, &str)]) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Unavailable);
    }
    let bearer = Zeroizing::new(["Bearer ", token].concat());
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Accept", "application/json"),
    ];
    // The sign-in file can name another address, which gets nothing.
    let body = request("portal.nousresearch.com", "/api/oauth/account", &headers)?;
    let body: Value = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
    let observed = Utc::now();
    Ok(Snapshot {
        rows: identify(rows(&body, observed)?, account(token, &body)),
        observed,
        spending_enabled: None,
        plan: body["subscription"]["plan"].as_str().and_then(plan_name),
        notices: Vec::new(),
        accounts: Vec::new(),
        name: person(&body["user"]["email"]),
    })
}

/// As in Hermes's own `/usage`: the limits of the plan or its monthly credits, then what is
/// left to spend.
fn rows(body: &Value, now: DateTime<Utc>) -> Result<Vec<Reading>, Error> {
    if !body.is_object() || body["error"].is_string() {
        return Err(Error::Unavailable);
    }
    let access = &body["paid_service_access"];
    let purchased = access["purchased_credits_remaining"].as_f64();
    let purchased = purchased.or(body["purchased_credits_remaining"].as_f64());
    let mut rows = gauges(&body["usage_window"]["gauges"], now);
    if !rows.is_empty() {
        rows.extend(purchased.map(|left| usd("Top-up credits", left)));
        return Ok(rows);
    }
    let plan = &body["subscription"];
    let monthly = plan["monthly_credits"].as_f64().filter(|all| *all > 0.0);
    let left = plan["credits_remaining"].as_f64();
    if let Some((all, left)) = monthly.zip(left).filter(|(all, left)| left <= all) {
        let used = all - left;
        let end = plan["current_period_end"].as_str();
        let end = end.and_then(|end| DateTime::parse_from_rfc3339(end.trim()).ok());
        let share = Amount::Used((used / all * 100.0).min(100.0));
        let mut row = meter("Monthly credits", share, end.map(|end| end.to_utc()));
        row.spending_detail(format!("${} used of ${}", money(used), money(all)));
        rows.push(row);
    }
    let usable = access["total_usable_credits"].as_f64().or(purchased);
    rows.extend(usable.map(|left| usd("Credits", left)));
    if rows.is_empty() {
        return Err(Error::Unavailable);
    }
    Ok(rows)
}

/// Hermes shows them only when one of them stops every model.
fn gauges(gauges: &Value, now: DateTime<Utc>) -> Vec<Reading> {
    let whole = |value: &Value| value.as_f64().filter(|value| value.fract() == 0.0);
    let (mut seen, mut rows, mut any_model) = (Vec::new(), Vec::new(), false);
    for gauge in gauges.as_array().into_iter().flatten() {
        let (id, scope) = (gauge["id"].as_str().unwrap_or_default(), &gauge["scope"]);
        // Hundredths of a percent.
        let used = whole(&gauge["used_bp"]).filter(|used| (0.0..=10_000.0).contains(used));
        let (Some(used), false) = (used, id.is_empty() || seen.contains(&id)) else {
            continue;
        };
        if *scope != "all" && *scope != "top_tier" {
            continue;
        }
        seen.push(id);
        any_model |= *scope == "all";
        let name = match id {
            "day" => "Daily",
            "week" => "Weekly",
            "month" => "Monthly",
            "top_tier" => "Large models",
            _ => label(&gauge["label"]).map_or(id, str::trim),
        };
        // More than a year ahead is a wrong date.
        let reset = whole(&gauge["resets_at_ms"]).filter(|at| *at > 0.0);
        let reset = reset.and_then(|at| DateTime::from_timestamp_millis(at as i64));
        let reset = reset.filter(|at| *at - now <= TimeDelta::days(366));
        rows.push(meter(name, Amount::Used(used / 100.0), reset));
    }
    if any_model { rows } else { Vec::new() }
}

/// The user and the organization in the token stay the same when Hermes renews it.
fn account(token: &str, body: &Value) -> Option<AccountIdentity> {
    let claims = sign_in::claims(token);
    let claim = |name: &str| {
        let value = claims.as_ref()?.0[name].as_str()?.trim();
        (!value.is_empty()).then_some(value)
    };
    let given = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let organization = claim("org_id").map(str::to_owned);
    let organization = organization.unwrap_or_else(|| given(&body["organisation"]["id"]));
    let email = given(&body["user"]["email"]).to_lowercase();
    let account = |parts: &[&str]| {
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::Hermes,
            parts,
        ))
    };
    match claim("sub") {
        Some(user) => account(&[user, &organization]),
        None if email.is_empty() => None,
        None => account(&["email", &email, &organization]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(token: &str, body: &Value) -> Result<Snapshot, Error> {
        check_with(token, &AtomicBool::new(false), |host, route, headers| {
            assert_eq!(host, "portal.nousresearch.com");
            assert_eq!(route, "/api/oauth/account");
            assert_eq!(headers[0].1, format!("Bearer {token}"));
            Ok(body.to_string().into_bytes())
        })
    }

    fn shown(result: Result<Snapshot, Error>) -> Vec<(String, String)> {
        let rows = result.unwrap().rows.into_iter();
        rows.map(|row| {
            let amount = match row.amount {
                Amount::Used(used) => format!("{used}%"),
                Amount::Balance { currency, total } => format!("{currency} {total}"),
                _ => panic!("another amount"),
            };
            (row.label, amount)
        })
        .collect()
    }

    fn rows<const N: usize>(rows: [(&str, &str); N]) -> Vec<(String, String)> {
        rows.map(|(label, amount)| (label.into(), amount.into()))
            .into()
    }

    #[test]
    fn a_hermes_plan_shows_its_limits_or_its_monthly_credits() {
        let soon = (Utc::now() + TimeDelta::days(2)).timestamp_millis();
        let gauge = |id: &str, scope: &str, used: f64, at: i64| json!({"id": id, "scope": scope, "used_bp": used, "resets_at_ms": at, "label": "Night shift"});
        let gauges = json!([
            gauge("day", "all", 2550.0, soon),
            gauge("day", "all", 1.0, soon),
            gauge("week", "all", 10_001.0, soon),
            gauge("top_tier", "top_tier", 10_000.0, soon * 2),
            gauge("night", "all", 0.0, 0),
            gauge("month", "region", 5.0, soon),
        ]);
        let mut body = json!({
            "subscription": {"plan": "plus", "monthly_credits": 20, "credits_remaining": 15.5,
                "current_period_end": "2027-01-04T00:00:00Z"},
            "paid_service_access": {"purchased_credits_remaining": 3.5, "total_usable_credits": 19},
            "usage_window": {"gauges": gauges},
        });
        let snapshot = read("opaque", &body).unwrap();
        assert_eq!(snapshot.plan.as_deref(), Some("Plus"));
        let resets: Vec<_> = snapshot.rows.iter().map(|row| row.resets_at).collect();
        let first = DateTime::from_timestamp_millis(soon);
        assert_eq!(resets, [first, None, None, None]);
        let limits = [
            ("Daily", "25.5%"),
            ("Large models", "100%"),
            ("Night shift", "0%"),
            ("Top-up credits", "USD 3.50"),
        ];
        assert_eq!(shown(Ok(snapshot)), rows(limits));

        // A limit of the large models alone is not shown.
        body["usage_window"]["gauges"] = json!([gauge("top_tier", "top_tier", 5.0, soon)]);
        let snapshot = read("opaque", &body).unwrap();
        let detail = snapshot.rows[0].detail.as_deref();
        assert_eq!(detail, Some("$4.50 used of $20.00"));
        let credits = [("Monthly credits", "22.5%"), ("Credits", "USD 19.00")];
        assert_eq!(shown(Ok(snapshot)), rows(credits));
        for empty in [json!({}), json!([]), json!({"error": "fixture"})] {
            assert_eq!(read("opaque", &empty), Err(Error::Unavailable));
        }
    }

    #[test]
    fn a_hermes_account_is_known_by_its_user_and_organization() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let token = |claims: Value| {
            let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
            format!("{}.{}.fixture", part(json!({"alg": "RS256"})), part(claims))
        };
        let body = json!({"paid_service_access": {"total_usable_credits": 1},
            "user": {"email": " Ada@Example.com "}, "organisation": {"id": "team"}});
        let key = |token: &str| read(token, &body).unwrap().rows[0].account.clone();
        let expected = |parts: &[&str]| {
            let provider = AccountProvider::Hermes;
            Some(AccountIdentity::from_verified_parts(provider, parts))
        };
        let own = token(json!({"sub": "one", "org_id": "own", "iat": 1}));
        assert_eq!(key(&own), expected(&["one", "own"]));
        assert_eq!(
            key(&token(json!({"sub": "one"}))),
            expected(&["one", "team"])
        );
        assert_eq!(
            key("opaque"),
            expected(&["email", "ada@example.com", "team"])
        );
    }
}
