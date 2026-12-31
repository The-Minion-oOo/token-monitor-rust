use super::{
    super::{Error, Source},
    balance, parse, used,
};
use crate::windows::limit_readings::Foot;
use crate::windows::tool_limits::{check_with, http};
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../benchmarks/cloud_quota_fixtures.json"
    ))
    .unwrap()
}

#[test]
fn cloud_keys_use_their_own_scope_and_ark_uses_only_the_local_runner() {
    let fixture = fixture();
    for (source, input, host, route) in [
        (
            Source::OpenRouterKey,
            "openrouter_key",
            "openrouter.ai",
            "/api/v1/key",
        ),
        (
            Source::OpenRouterCredits,
            "openrouter_credits",
            "openrouter.ai",
            "/api/v1/credits",
        ),
        (
            Source::Ollama,
            "ollama_monthly",
            "ollama.com",
            "/api/balance",
        ),
        (
            Source::Vercel,
            "vercel",
            "ai-gateway.vercel.sh",
            "/v1/credits",
        ),
    ] {
        let actual = check_with(
            source,
            "synthetic-key",
            &AtomicBool::new(false),
            |sent_host, sent_route, key| {
                assert_eq!((sent_host, sent_route, key), (host, route, "synthetic-key"));
                Ok(serde_json::to_vec(&fixture[input]).unwrap())
            },
            |_, _| panic!("unexpected CLI process"),
        )
        .unwrap();
        assert_eq!(
            actual.rows.len(),
            parse(source, &fixture[input]).unwrap().rows.len()
        );
    }
    assert_eq!(
        check_with(
            Source::OpenRouterCredits,
            "ordinary-key",
            &AtomicBool::new(false),
            |_, _, _| Err(http::Error::Status(403)),
            |_, _| unreachable!(),
        ),
        Err(Error::Forbidden)
    );
    let actual = check_with(
        Source::Ark,
        "",
        &AtomicBool::new(false),
        |_, _, _| panic!("unexpected HTTP request"),
        |source, _| {
            assert_eq!(source, Source::Ark);
            Ok(serde_json::to_vec(&fixture["volcengine"]).unwrap())
        },
    )
    .unwrap();
    assert_eq!(used(&actual), [15.0, 25.0, 25.0, 0.0]);
}

#[test]
fn openrouter_uses_the_authoritative_remaining_and_correct_utc_period() {
    let fixture = fixture();
    let mut key = fixture["openrouter_key"].clone();
    let result = parse(Source::OpenRouterKey, &key).unwrap();
    assert_eq!(used(&result), [32.5]);
    assert_eq!(
        result.rows[0].resets_at.unwrap().to_rfc3339(),
        "2027-02-01T00:00:00+00:00"
    );
    // What was spent stands in one row below the limit.
    assert_eq!(result.rows.len(), 1);
    let spend = result.rows[0].spend.as_ref().unwrap();
    let field = |name: &str| key["data"][name].as_f64();
    assert_eq!(spend.today, field("usage_daily"));
    assert_eq!(spend.month, field("usage_monthly"));
    assert_eq!(spend.total, field("usage"));
    assert!(spend.total.is_some());
    key["data"]["limit_remaining"] = Value::Null;
    let used_without_remaining = parse(Source::OpenRouterKey, &key).unwrap();
    assert_eq!(used(&used_without_remaining), [32.0]);
    key["data"]
        .as_object_mut()
        .unwrap()
        .remove("byok_usage_monthly");
    assert!(used(&parse(Source::OpenRouterKey, &key).unwrap()).is_empty());
    key["data"]["limit_reset"] = json!("weekly");
    key["data"]["include_byok_in_limit"] = json!(false);
    let monday = "2027-01-04T00:00:00Z".parse().unwrap();
    let bytes = serde_json::to_vec(&key).unwrap();
    let result =
        crate::windows::tool_limits::readings::parse(Source::OpenRouterKey, &bytes, monday)
            .unwrap();
    assert_eq!(
        result.rows[0].resets_at,
        Some("2027-01-11T00:00:00Z".parse().unwrap())
    );
    let credits = parse(Source::OpenRouterCredits, &fixture["openrouter_credits"]).unwrap();
    assert_eq!(balance(&credits.rows[0].amount), ("USD", "74.75"));
    assert!(credits.rows[0].resets_at.is_none());
}

#[test]
fn openrouter_keeps_an_effective_budget_separate_from_an_uncapped_key() {
    let body = json!({"data": {
        "limit": null,
        "effective_budget": {"limit_usd": 50, "remaining_usd": 0, "resets_at": "2027-01-04T00:00:00Z"}
    }});
    let result = parse(Source::OpenRouterKey, &body).unwrap();
    assert_eq!(
        result.rows[0].amount,
        super::super::readings::Amount::NoKeyCap
    );
    assert_eq!(used(&result), [100.0]);
    assert_eq!(
        result.rows[1].detail.as_deref(),
        Some("$0.00 remaining of $50.00")
    );
    assert_eq!(
        result.rows[1].resets_at,
        Some("2027-01-04T00:00:00Z".parse().unwrap())
    );
}

#[test]
fn ollama_purchased_credits_survive_invalid_and_absent_included_usage() {
    let fixture = fixture();
    let current = parse(Source::Ollama, &fixture["ollama_monthly"]).unwrap();
    let current_meter = used(&current);
    assert_eq!(current_meter.len(), 1);
    assert!((current_meter[0] - 27.5).abs() < 1e-10);
    assert_eq!(current.rows[0].foot, Some(Foot::Lead("$72.50".into())));
    assert_eq!(balance(&current.rows[1].amount), ("USD", "25.00"));
    assert_eq!(
        current.rows[0].resets_at.unwrap().to_rfc3339(),
        "2027-02-01T00:00:00+00:00"
    );
    assert!(current.rows[1].resets_at.is_none());
    let mut legacy = fixture["ollama_legacy"].clone();
    let legacy_result = parse(Source::Ollama, &legacy).unwrap();
    assert_eq!(used(&legacy_result), [25.0, 60.0]);
    assert_eq!(balance(&legacy_result.rows[2].amount), ("USD", "0.00"));
    legacy["included"]["session"]["remaining_percent"] = json!(false);
    legacy["included"]["weekly"]["resets_at"] = json!("bad date");
    let partial = parse(Source::Ollama, &legacy).unwrap();
    assert_eq!(partial.rows.len(), 1);
    assert_eq!(balance(&partial.rows[0].amount), ("USD", "0.00"));
    assert!(!partial.notices.is_empty());
    let wallet_only = json!({"purchased": {"balance_usd": "23.4501"}});
    assert_eq!(
        balance(&parse(Source::Ollama, &wallet_only).unwrap().rows[0].amount),
        ("USD", "23.4501")
    );
}

#[test]
fn ark_keeps_healthy_plans_and_never_treats_explicit_null_as_zero() {
    let mut body = fixture()["volcengine"].clone();
    let all = parse(Source::Ark, &body).unwrap();
    let quota = all.quota("volcengine", chrono::TimeDelta::minutes(10));
    let plans: Vec<_> = quota
        .accounts
        .iter()
        .map(|account| account.plan.as_deref())
        .collect();
    assert_eq!(plans, [Some("Coding Plan"), Some("Agent Plan")]);
    let coding = "sha256:4ed2098e930efa13c3b64edcea44e514e0675b530e1cc72ff437cc6773f76eed";
    let agent = "sha256:fa8e358aee3c844b2fedcc9bc73b3a7b80201ff0f2dd9218167506b915f7ac42";
    let account_keys = all
        .rows
        .iter()
        .map(|row| row.account.as_ref().unwrap().key.as_str())
        .collect::<Vec<_>>();
    assert_eq!(account_keys, [coding, coding, agent, agent]);
    assert_eq!(
        all.rows[0].resets_at.unwrap().to_rfc3339(),
        "2027-01-01T04:00:00+00:00"
    );
    assert!(all.rows[0].detail.is_none());
    assert_eq!(
        all.rows[3].detail.as_deref(),
        Some("0 of 200 quota units used")
    );
    body["items"][1]["periods"][1]["used"] = Value::Null;
    let partial = parse(Source::Ark, &body).unwrap();
    assert_eq!(used(&partial), [15.0, 25.0]);
    assert_eq!(
        partial.notices,
        ["Agent Plan was unavailable for this check."]
    );
    body["items"][0]["error"] = json!("stale login");
    assert_eq!(parse(Source::Ark, &body), Err(Error::Unavailable));
    body["viewer"]["auth_method"] = json!("none");
    assert_eq!(parse(Source::Ark, &body), Err(Error::CliSignedOut));
}

#[test]
fn ark_accepts_alternate_viewers_and_does_not_treat_missing_sso_identity_as_signed_in() {
    let mut body = fixture()["volcengine"].clone();
    body["items"][0]["periods"][0]["percent"] = json!(101);
    for method in ["sts", "broker", "future-method"] {
        body["viewer"]["auth_method"] = json!(method);
        let read = parse(Source::Ark, &body).unwrap();
        assert_eq!(used(&read), [100.0, 25.0, 25.0, 0.0]);
    }
    body["viewer"]["auth_method"] = json!("sso");
    body["viewer"]["account_id"] = json!(" ");
    assert_eq!(parse(Source::Ark, &body), Err(Error::Invalid));
    body["viewer"]["auth_method"] = json!("aksk");
    assert!(
        parse(Source::Ark, &body)
            .unwrap()
            .rows
            .iter()
            .all(|row| row.account.is_none())
    );
}

#[test]
fn a_vercel_key_has_a_pass_with_a_cap_and_a_balance_of_its_own() {
    let read = |body: Value| parse(Source::Vercel, &body);
    let labels =
        |rows: &[super::Reading]| rows.iter().map(|row| row.label.clone()).collect::<Vec<_>>();
    let body = fixture()["vercel"].clone();
    let snapshot = read(body.clone()).unwrap();
    // Without what the month has, it is five times the cap.
    assert_eq!(used(&snapshot), [37.5, 25.0]);
    let rows = snapshot.rows;
    assert_eq!(labels(&rows), ["Token Pass", "5-hour", "Gateway Credits"]);
    let foot = rows[0].foot.as_ref().unwrap();
    assert_eq!(foot.text(false, |_| String::new()), "$12.50 / $20.00");
    assert!(rows[0].resets_at.is_some() && rows[2].note_only);
    assert_eq!(balance(&rows[2].amount), ("USD", "-1.25"));

    let with = |change: &dyn Fn(&mut Value)| {
        let mut body = body.clone();
        change(&mut body);
        read(body)
    };
    // More than there was can't be a share of it.
    let odd = with(&|body| body["token_pass"]["granted"] = 10.into()).unwrap();
    assert_eq!(balance(&odd.rows[0].amount), ("USD", "12.50"));
    let ended = with(&|body| body["token_pass"] = Value::Null).unwrap();
    assert_eq!(labels(&ended.rows), ["Gateway Credits"]);
    for broken in [
        with(&|body| _ = body.as_object_mut().unwrap().remove("token_pass")),
        with(&|body| body["token_pass"]["remaining"] = "none".into()),
        with(&|body| *body = json!({"error": "Payment required"})),
    ] {
        assert_eq!(broken, Err(Error::Invalid));
    }
}
