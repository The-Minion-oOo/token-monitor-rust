use super::readings::{Amount, Snapshot, cline_plan, identify, meter, number, person, spent};
use super::{AccountIdentity, AccountProvider, Error, http, web};
use chrono::{DateTime, Datelike, Local, Utc};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const HOST: &str = "api.cline.bot";
pub(super) const PLAN: &str = "/api/v1/users/me/plan/usage-limits";
const PROFILE: &str = "/api/v1/users/me";
const CREDIT_SCALE: f64 = 1_000_000.0;
const SPEND_SCALE: f64 = 100_000_000.0;
const FREE_TIER: &str = "cline-free";

#[derive(serde::Deserialize)]
pub(super) struct AccountsFixture {
    cline: AccountFixture,
}

#[derive(serde::Deserialize)]
struct AccountFixture {
    quota: Value,
    profile: Value,
    balance: Value,
    usage: Value,
}

impl AccountsFixture {
    pub(super) fn read(self) -> Result<Snapshot, Error> {
        let account = self.cline;
        let mut credential = super::Credential::new("fixture-cline".into(), String::new());
        credential.extra_requests = true;
        super::check_api_with(
            super::Source::Cline,
            &credential,
            &AtomicBool::new(false),
            |_, route, _| {
                let path = route.split_once('?').map_or(route, |(path, _)| path);
                let value = match path {
                    PLAN => &account.quota,
                    PROFILE => &account.profile,
                    "/api/v1/users/fixture-user/balance" => &account.balance,
                    "/api/v1/users/fixture-user/usages/daily" => &account.usage,
                    _ => return Err(http::Error::Status(404)),
                };
                Ok(value.to_string().into_bytes())
            },
        )
    }
}

/// Uses the profile returned for this credential and keeps a working plan when the
/// optional wallet or usage read fails. A refusal of the plan's credential is terminal.
pub(super) fn check(
    now: DateTime<Utc>,
    cancel: &AtomicBool,
    extra_requests: bool,
    mut request: impl FnMut(&str) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    let running = || !cancel.load(Ordering::Relaxed);
    let mut read = |route: &str| {
        if !running() {
            return Err(Error::Unavailable);
        }
        let body = request(route);
        if !running() {
            return Err(Error::Unavailable);
        }
        serde_json::from_slice::<Value>(&body?).map_err(|_| Error::Invalid)
    };
    let (mut rows, empty) = match read(PLAN) {
        Ok(plan) => (cline_plan(&plan)?, Error::Unavailable),
        Err(Error::NotFound) => (Vec::new(), Error::NotFound),
        Err(error) => return Err(error),
    };
    let profile = extra_requests.then(|| read(PROFILE).ok()).flatten();
    let name = profile.as_ref();
    let name = name.and_then(|body| person(&body["data"]["email"]));
    let id = profile
        .filter(|body| body["success"] != false)
        .and_then(|body| web::verified_provider_id(&body["data"]["id"]));
    let mut account = None;
    if let Some(id) = id {
        let user = format!("/api/v1/users/{id}");
        let balance = read(&format!("{user}/balance")).ok();
        if let Some(credits) = balance.as_ref().and_then(credit_balance) {
            rows.push(meter("Credits", Amount::CreditBalance(credits), None));
        }
        let local = now.with_timezone(&Local).date_naive();
        let month = local.with_day(1).expect("each month has a first day");
        let route = format!("{user}/usages/daily?startDate={month}&endDate={local}");
        if let Some(dollars) = read(&route).ok().as_ref().and_then(paid_spend) {
            let mut row = spent("Usage credits", dollars);
            row.note_only = true;
            rows.push(row);
        }
        account = Some(AccountIdentity::from_verified_parts(
            AccountProvider::Cline,
            &[&id],
        ));
    }
    if !running() {
        return Err(Error::Unavailable);
    }
    if rows.is_empty() {
        return Err(empty);
    }
    Ok(Snapshot {
        rows: identify(rows, account),
        observed: now,
        spending_enabled: None,
        plan: None,
        notices: Vec::new(),
        accounts: Vec::new(),
        name,
    })
}

fn credit_balance(body: &Value) -> Option<f64> {
    if body["success"] != true {
        return None;
    }
    let amount = number(&body["data"]["balance"]).filter(|amount| *amount >= 0.0)?;
    Some(amount / CREDIT_SCALE + 0.0)
}

fn paid_spend(body: &Value) -> Option<f64> {
    if body["success"] != true {
        return None;
    }
    let items = body["data"]["items"].as_array()?;
    let free = |item: &Value| {
        ["aiModelName", "aiModelTypeName"].into_iter().any(|field| {
            let name = item[field].as_str().unwrap_or_default().trim();
            name.eq_ignore_ascii_case(FREE_TIER)
                || name
                    .split_once('/')
                    .is_some_and(|(tier, _)| tier.eq_ignore_ascii_case(FREE_TIER))
        })
    };
    let costs = items
        .iter()
        .filter(|item| !free(item))
        .filter_map(|item| number(&item["costUsd"]));
    let total = costs.filter(|cost| *cost > 0.0).sum::<f64>() / SPEND_SCALE;
    (total.is_finite() && total > 0.0).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn local_date(year: i32, month: u32, day: u32) -> DateTime<Utc> {
        Local
            .with_ymd_and_hms(year, month, day, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn plan() -> Value {
        json!({"success": true, "data": {"limits": [{"type": "five_hour", "percentUsed": 12.5}]}})
    }

    fn profile(id: &str) -> Value {
        json!({"data": {"id": id, "email": "fixture-private@example.test"}})
    }

    fn wallet(credits: f64) -> Value {
        json!({"success": true, "data": {"balance": credits}})
    }

    fn usage() -> Value {
        json!({"success": true, "data": {"items": [
            {"aiModelName": "example-paid", "costUsd": 125000000},
            {"aiModelTypeName": " CLINE-FREE ", "costUsd": 300000000},
            {"aiModelName": "ClInE-FrEe/example", "costUsd": 400000000},
            {"aiModelName": "second-paid", "costUsd": "1"},
            {"costUsd": -100}, {"costUsd": "unknown"}, {"costUsd": null}
        ]}})
    }

    #[test]
    fn review_a_cline_only_reads_the_plan_by_default() {
        let credential = super::super::Credential::new("fixture-cline".into(), String::new());
        let mut paths = Vec::new();
        let snapshot = super::super::check_api_with(
            super::super::Source::Cline,
            &credential,
            &AtomicBool::new(false),
            |host, route, _| {
                assert_eq!(host, HOST);
                paths.push(route.to_owned());
                let response = match route {
                    PLAN => plan(),
                    PROFILE => profile("fixture-user"),
                    "/api/v1/users/fixture-user/balance" => wallet(500_000.0),
                    _ => usage(),
                };
                Ok(response.to_string().into_bytes())
            },
        )
        .unwrap();
        assert_eq!(paths, [PLAN]);
        assert_eq!(snapshot.rows.len(), 1);
        assert_eq!(snapshot.rows[0].amount, Amount::Used(12.5));
    }

    #[test]
    fn the_same_profile_supplies_credits_and_paid_usage_across_a_local_month_boundary() {
        for (now, start, end) in [
            (local_date(2026, 12, 31), "2026-12-01", "2026-12-31"),
            (local_date(2027, 1, 1), "2027-01-01", "2027-01-01"),
        ] {
            let daily =
                format!("/api/v1/users/fixture-user/usages/daily?startDate={start}&endDate={end}");
            let mut paths = Vec::new();
            let snapshot = check(now, &AtomicBool::new(false), true, |route| {
                paths.push(route.to_owned());
                let response = match route {
                    PLAN => plan(),
                    PROFILE => profile("fixture-user"),
                    "/api/v1/users/fixture-user/balance" => wallet(500_000.0),
                    route if route == daily => usage(),
                    _ => panic!("unexpected request"),
                };
                Ok(response.to_string().into_bytes())
            })
            .unwrap();
            assert_eq!(
                paths,
                [PLAN, PROFILE, "/api/v1/users/fixture-user/balance", &daily]
            );
            let [plan, credits, spend] = snapshot.rows.as_slice() else {
                panic!("Expected plan, credits, and spend");
            };
            assert_eq!(plan.amount, Amount::Used(12.5));
            assert_eq!(credits.amount, Amount::CreditBalance(0.5));
            assert_eq!(
                spend.amount,
                Amount::Spent {
                    currency: "USD".into(),
                    total: "1.25000001".into()
                }
            );
            assert!(spend.note_only);
            let account = Some(AccountIdentity::from_verified_parts(
                AccountProvider::Cline,
                &["fixture-user"],
            ));
            assert!(snapshot.rows.iter().all(|row| row.account == account));
        }
    }

    #[test]
    fn a_planless_account_can_have_zero_credits_with_no_paid_usage() {
        let snapshot = check(local_date(2027, 1, 2), &AtomicBool::new(false), true, |route| {
            let response = match route {
                PLAN => return Err(http::Error::Status(404)),
                PROFILE => profile("fixture-user"),
                "/api/v1/users/fixture-user/balance" => wallet(0.0),
                _ => json!({"success": true, "data": {"items": [{"aiModelTypeName": "cline-free", "costUsd": 100}]}}),
            };
            Ok(response.to_string().into_bytes())
        }).unwrap();
        assert_eq!(snapshot.rows.len(), 1);
        assert_eq!(snapshot.rows[0].amount, Amount::CreditBalance(0.0));
    }

    #[test]
    fn an_unsafe_profile_does_not_form_a_route_and_a_failed_balance_keeps_spend() {
        for id in ["../other", "fixture%2Fother", "fixture-user"] {
            let mut paths = Vec::new();
            let snapshot = check(local_date(2027, 1, 2), &AtomicBool::new(false), true, |route| {
                paths.push(route.to_owned());
                let response = match route {
                    PLAN => plan(),
                    PROFILE => profile(id),
                    "/api/v1/users/fixture-user/balance" => return Err(http::Error::Status(503)),
                    "/api/v1/users/fixture-user/usages/daily?startDate=2027-01-01&endDate=2027-01-02" => usage(),
                    _ => panic!("unsafe request"),
                };
                Ok(response.to_string().into_bytes())
            }).unwrap();
            if id == "fixture-user" {
                assert_eq!(paths.len(), 4);
                assert_eq!(snapshot.rows.len(), 2);
                assert!(matches!(snapshot.rows[1].amount, Amount::Spent { .. }));
            } else {
                assert_eq!(paths, [PLAN, PROFILE]);
                assert_eq!(snapshot.rows.len(), 1);
                assert!(snapshot.rows[0].account.is_none());
            }
        }
    }

    #[test]
    fn cancellation_at_every_read_stops_the_result_and_any_later_requests() {
        for stop in 1..=4 {
            let cancel = AtomicBool::new(false);
            let mut requests = 0;
            let result = check(local_date(2027, 1, 2), &cancel, true, |route| {
                requests += 1;
                if requests == stop {
                    cancel.store(true, Ordering::Relaxed);
                }
                let response = match route {
                    PLAN => plan(),
                    PROFILE => profile("fixture-user"),
                    "/api/v1/users/fixture-user/balance" => wallet(5.0),
                    _ => usage(),
                };
                Ok(response.to_string().into_bytes())
            });
            assert_eq!(result, Err(Error::Unavailable));
            assert_eq!(requests, stop);
        }
    }

    #[test]
    fn renewed_credentials_keep_the_verified_profile_identity() {
        let read = |token: &str| {
            let bearer = format!("Bearer {token}");
            let mut credential = super::super::Credential::new(token.into(), String::new());
            credential.extra_requests = true;
            super::super::check_api_with(
                super::super::Source::Cline,
                &credential,
                &AtomicBool::new(false),
                |host, route, headers| {
                    assert_eq!(host, HOST);
                    assert_eq!(headers[0], ("Authorization", bearer.as_str()));
                    Ok(match route {
                        PLAN => plan(),
                        PROFILE => profile("fixture-user"),
                        "/api/v1/users/fixture-user/balance" => wallet(500_000.0),
                        _ => usage(),
                    }
                    .to_string()
                    .into_bytes())
                },
            )
            .unwrap()
            .rows[0]
                .account
                .clone()
                .unwrap()
        };
        let first = read("workos:fixture-before");
        let renewed = read("workos:fixture-after");
        assert_eq!(first, renewed);
        assert!(!first.key.contains("fixture"));
    }
}
