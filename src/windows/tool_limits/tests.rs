use super::super::{
    limit_checks::{Checks, Wanted},
    limit_credentials::{Credentials, Record, tests::close},
    limit_readings,
};
use super::readings::{Amount, Reading};
use super::*;
use crate::windows::limit_readings::End;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Instant;

#[path = "cloud_tests.rs"]
mod cloud;
#[path = "coding_tests.rs"]
mod coding;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../../../benchmarks/tool_quota_fixtures.json")).unwrap()
}

fn parse(source: Source, body: &Value) -> Result<Snapshot, Error> {
    readings::parse(
        source,
        &serde_json::to_vec(body).unwrap(),
        "2027-01-01T00:02:00Z".parse().unwrap(),
    )
}

#[test]
fn typesafe_import_preserves_console_amounts_without_a_quota_or_reset() {
    let sample: Value = serde_json::from_str(include_str!(
        "../../../benchmarks/typesafe_billing_fixtures.json"
    ))
    .unwrap();
    let observed = "2027-01-03T00:02:00Z".parse().unwrap();
    for (name, balance, spent) in [
        ("account", "4.98", "0.01"),
        ("zero", "0.00", "0.00"),
        ("adjustment", "-0.12", "1.30"),
    ] {
        let result = readings::typesafe_report(&sample[name].to_string(), observed).unwrap();
        assert_eq!(result.observed, observed);
        assert_eq!(result.rows.len(), 2);
        for (row, (label, total)) in result
            .rows
            .iter()
            .zip([("Credit balance", balance), ("Reported spend", spent)])
        {
            assert_eq!(row.label, label);
            let (currency, total) = ("USD".into(), total.into());
            let amount = match label {
                "Reported spend" => Amount::Spent { currency, total },
                _ => Amount::Balance { currency, total },
            };
            assert_eq!(row.amount, amount);
            assert_eq!(row.resets_at, None);
            assert_eq!(row.minutes, None);
        }
        assert_eq!(result.spending_enabled, None);
    }
    // The console also says when parts of the credits go. The first one that is left counts.
    let report = r#"{"billing":{"balance":4,"spent":1,"credits":[
        {"remaining":3,"expiresAt":"2027-03-01T00:00:00Z"},
        {"remaining":1,"expiresAt":"2027-02-01T00:00:00Z"},
        {"remaining":0,"expiresAt":"2027-01-10T00:00:00Z"},
        {"remaining":5,"expiresAt":"2026-12-01T00:00:00Z"}, 7]}}"#;
    let row = &readings::typesafe_report(report, observed).unwrap().rows[0];
    let ends = Some("2027-02-01T00:00:00Z".parse().unwrap());
    assert_eq!((row.resets_at, row.window().end), (ends, End::Expiry));
}

#[test]
fn typesafe_import_rejects_incomplete_conflicting_and_oversized_reports() {
    let from_console = r#"{"billing":{"balance":4.98,"spent":0.01}}"#;
    let long = format!("{from_console}{}", " ".repeat(MAX_KEY_LENGTH));
    for report in [
        "",
        r#"[[4.98,0.01,"USD"]]"#,
        r#"{"billing":[4.98,0.01,"USD"]}"#,
        r#"{"billing":{"balance":5}}"#,
        r#"{"billing":{"balance":"5.00","spent":0.01}}"#,
        r#"{"billing":{"balance":5,"balance":10,"spent":0.01}}"#,
        r#"{"billing":{"balance":5,"spent":0.01,"currency":"EUR"}}"#,
        &long,
    ] {
        assert_eq!(
            readings::typesafe_report(report, Utc::now()),
            Err(Error::TypeSafeReport)
        );
    }
}

#[test]
fn typesafe_import_only_replaces_usage_after_the_combined_report_passes() {
    let mut reports = Reports::default();
    let billing = r#"{"billing":{"balance":4.98,"spent":0.01}}"#;
    let now = Utc::now();
    reports.text.push_str(billing);
    reports.typesafe_usage.push_str(r#"{"buckets":[]}"#);
    assert!(reports.apply_import("typesafe", now));
    assert!(reports.text.is_empty() && reports.typesafe_usage.is_empty());
    let whole = reports.readings[0].clone();
    assert_eq!(whole.windows[2].typesafe_usage.as_ref().unwrap().month, 0);
    let details = whole.windows[2].local_details.as_deref().unwrap();
    use crate::windows::limit_readings::LocalDetail;
    assert!(details.contains(&LocalDetail::Count("Month tokens", 0)));
    assert!(details.contains(&LocalDetail::Text("Estimated spend", "$0.0000".into())));

    for invalid in [
        r#"{"buckets":[{}]}"#,
        "[[]]",
        r#"{"buckets":[["2027-01-01T00:00:00Z",1,2,3]]}"#,
    ] {
        reports.text.push_str(billing);
        reports.typesafe_usage.push_str(invalid);
        assert!(!reports.apply_import("typesafe", now));
        assert!(reports.text.is_empty() && reports.typesafe_usage.is_empty());
        assert_eq!(reports.readings[0], whole);
    }

    reports.text.push_str(billing);
    assert!(reports.apply_import("typesafe", now));
    assert_eq!(reports.readings[0].windows.len(), 2);
    assert!(
        reports.readings[0]
            .windows
            .iter()
            .all(|row| row.typesafe_usage.is_none())
    );

    reports.typesafe_usage.push_str("fixture-only-text");
    reports.close();
    assert!(reports.typesafe_usage.is_empty());
}

#[test]
fn supported_routes_use_the_selected_provider_and_preserve_reported_units() {
    let fixture = fixture();
    for (source, id, host, route) in [
        (
            Source::OpenCode,
            "opencode",
            "opencode.ai",
            "/inference/go/v1/usage",
        ),
        (
            Source::Factory,
            "factory",
            "api.factory.ai",
            "/api/billing/limits",
        ),
        (
            Source::DeepSeek,
            "deepseek",
            "api.deepseek.com",
            "/user/balance",
        ),
        (
            Source::MiniMax,
            "minimax",
            "www.minimax.io",
            "/v1/token_plan/remains",
        ),
    ] {
        let (configured_host, configured_route, _) = source.endpoint().unwrap();
        assert_eq!((configured_host, configured_route), (host, route));
        let actual = check_with(
            source,
            "fixture-only",
            &AtomicBool::new(false),
            |sent_host, sent_route, sent_key| {
                assert_eq!(
                    (sent_host, sent_route, sent_key),
                    (host, route, "fixture-only")
                );
                Ok(serde_json::to_vec(&fixture[id]).unwrap())
            },
            |_, _| panic!("HTTP provider should not launch a process"),
        )
        .unwrap();
        let expected = parse(source, &fixture[id]).unwrap();
        assert_eq!(actual.rows, expected.rows);
        match source {
            Source::OpenCode => assert_eq!(used(&actual), [30.0, 100.0, 50.0]),
            Source::Factory => {
                assert_eq!(used(&actual), [20.0, 40.0, 10.0, 15.0, 25.0]);
                assert_eq!(actual.rows[2].amount, Amount::Unlimited);
                assert_eq!(balance(&actual.rows[6].amount), ("USD", "12.34"));
            }
            Source::DeepSeek => {
                assert_eq!(actual.spending_enabled, Some(true));
                assert_eq!(
                    balance(&actual.rows[0].amount),
                    ("USD", "10.123456789012345678")
                );
                assert_eq!(balance(&actual.rows[1].amount), ("CNY", "12.3400"));
            }
            Source::MiniMax => assert_eq!(used(&actual), [25.0, 40.0]),
            _ => unreachable!(),
        }
        if matches!(source, Source::OpenCode | Source::MiniMax) {
            assert_eq!(
                actual.rows[0].resets_at.unwrap().to_rfc3339(),
                "2027-01-01T04:00:00+00:00"
            );
            assert_eq!(
                actual.rows[1].resets_at.unwrap().to_rfc3339(),
                "2027-01-04T00:00:00+00:00"
            );
        }
    }
}

fn used(snapshot: &Snapshot) -> Vec<f64> {
    snapshot
        .rows
        .iter()
        .filter_map(|row| match row.amount {
            Amount::Used(used) => Some(used),
            _ => None,
        })
        .collect()
}

fn balance(amount: &Amount) -> (&str, &str) {
    match amount {
        Amount::Balance { currency, total } => (currency, total),
        _ => panic!("expected currency balance"),
    }
}

#[test]
fn cli_fixtures_keep_usage_windows_and_the_provider_timestamp() {
    let fixture = fixture();
    let now = AtomicBool::new(false);
    for (source, id, expected) in [
        (Source::Antigravity, "antigravity", [75.0, 50.0]),
        (Source::Muse, "muse", [35.0, 55.0]),
    ] {
        let actual = check_with(
            source,
            "",
            &now,
            |_, _, _| panic!("CLI should not send an API key"),
            |selected, _| {
                assert_eq!(source, selected);
                Ok(serde_json::to_vec(&fixture[id]).unwrap())
            },
        )
        .unwrap();
        assert_eq!(used(&actual), expected);
        assert_eq!(
            actual.rows[1].resets_at.unwrap().to_rfc3339(),
            "2027-01-04T00:00:00+00:00"
        );
        if source == Source::Muse {
            let observed = parse(source, &fixture[id]).unwrap().observed;
            assert_eq!(observed.to_rfc3339(), "2027-01-01T00:00:00+00:00");
            assert!(actual.observed <= Utc::now());
            assert_eq!(actual.rows[1].minutes, Some(10_080.0));
        }
    }
}

#[test]
fn a_blocked_five_hour_quota_stays_with_its_reset() {
    let mut body = fixture()["antigravity"].clone();
    let buckets = &mut body["command"]["data"]["groups"][0]["buckets"];
    buckets[0]["disabled"] = json!(true);
    let note = "You have hit your weekly limit, the 5-hour limit does not currently apply. More.";
    buckets[0]["description"] = json!(note);
    // Only a spent weekly quota blocks it.
    assert_eq!(used(&parse(Source::Antigravity, &body).unwrap()), [50.0]);
    let buckets = &mut body["command"]["data"]["groups"][0]["buckets"];
    buckets[1]["remaining_fraction"] = json!(0);
    let blocked = parse(Source::Antigravity, &body).unwrap();
    let session = blocked.rows[0].window();
    assert_eq!(session.used, Some(100.0));
    assert_eq!(
        session.antigravity_lane,
        Some(super::super::limit_readings::AntigravityLane::BlockedByWeekly)
    );
    assert_eq!(used(&blocked), [100.0]);
    let reset = blocked.rows[0].resets_at.unwrap().to_rfc3339();
    assert_eq!(reset, "2027-01-01T04:00:00+00:00");
    // A quota that is off for another reason has no reading.
    body["command"]["data"]["groups"][0]["buckets"][0]["description"] = json!("Not in this plan");
    let unavailable = parse(Source::Antigravity, &body).unwrap();
    assert_eq!(used(&unavailable), [100.0]);
    assert_eq!(unavailable.rows[0].window().used, None);
    assert_eq!(unavailable.rows.len(), 3);
}

#[test]
fn antigravity_aliases_keep_their_periods_and_invalid_resets_leave_the_readings() {
    use crate::windows::limit_readings::{AntigravityLane, Kind, antigravity_group};

    let mut body = fixture()["antigravity"].clone();
    let buckets = &mut body["command"]["data"]["groups"][0]["buckets"];
    buckets[0]["window"] = json!("5-hour limit");
    buckets[1]["window"] = json!("quota pool");
    buckets[1]["id"] = json!("gemini_weekly");
    buckets[2]["reset_time"] = json!("");
    let windows: Vec<_> = parse(Source::Antigravity, &body)
        .unwrap()
        .rows
        .iter()
        .map(Reading::window)
        .collect();
    assert_eq!(
        windows.iter().map(|window| window.kind).collect::<Vec<_>>(),
        [Kind::Session, Kind::Weekly, Kind::Weekly]
    );
    for window in &windows {
        assert_eq!(
            antigravity_group(&window.label, window.kind),
            Some("Gemini Pro")
        );
    }
    assert_eq!(windows[0].left(), Some(25.0));
    assert_eq!(windows[1].left(), Some(50.0));
    assert_eq!(
        windows[2].antigravity_lane,
        Some(AntigravityLane::Unavailable)
    );
    assert_eq!(windows[2].reset, None);
}

#[test]
fn a_value_past_its_limit_reads_as_spent_and_keeps_the_other_windows() {
    let reset = "2026-12-15T00:00:00Z";
    let opencode = json!({"usage":{
        "rolling":{"status":"rate-limited","percent":100.4,"resetsAt":reset},
        "weekly":{"status":"ok","percent":25,"resetsAt":reset},
    }});
    assert_eq!(
        used(&parse(Source::OpenCode, &opencode).unwrap()),
        [100.0, 25.0]
    );
    let minimax = json!({"model_remains":[{"model_name":"general",
        "current_interval_remaining_percent":-2,"current_weekly_remaining_percent":60}]});
    assert_eq!(
        used(&parse(Source::MiniMax, &minimax).unwrap()),
        [100.0, 40.0]
    );
    // The Muse schema is versioned, and the reference rejects a value outside it.
    let muse = json!({"schemaVersion":1,"allowance":{"window":{"usedPercent":101}}});
    assert_eq!(parse(Source::Muse, &muse), Err(Error::Invalid));
}

#[test]
fn malformed_failed_or_cancelled_checks_do_not_publish_a_reading() {
    let fixture = fixture();
    let mut minimax = fixture["minimax"].clone();
    for code in [json!(1004), json!("1004")] {
        minimax["base_resp"]["status_code"] = code;
        assert_eq!(parse(Source::MiniMax, &minimax), Err(Error::Unauthorized));
    }
    minimax["base_resp"]["status_code"] = json!(1000);
    assert_eq!(parse(Source::MiniMax, &minimax), Err(Error::Unavailable));
    let mut agy = fixture["antigravity"].clone();
    agy["conversation_id"] = json!("conversation");
    assert_eq!(parse(Source::Antigravity, &agy), Err(Error::Invalid));
    assert_eq!(
        parse(Source::Muse, &json!({"schemaVersion":1,"allowance":null})),
        Err(Error::Unavailable)
    );
    assert_eq!(
        parse(Source::OpenCode, &json!({"usage":{}})),
        Err(Error::Invalid)
    );
    assert_eq!(
        parse(
            Source::Factory,
            &json!({"hasActiveSubscription":false,"usesTokenRateLimitsBilling":false})
        ),
        Err(Error::Unavailable)
    );
    assert_eq!(
        parse(
            Source::DeepSeek,
            &json!({"is_available":false,"balance_infos":[]})
        )
        .unwrap()
        .spending_enabled,
        Some(false)
    );
    for (status, expected) in [
        (302, Error::Redirected),
        (401, Error::Unauthorized),
        (403, Error::Forbidden),
        (429, Error::Throttled),
    ] {
        let result = check_with(
            Source::OpenCode,
            "fixture",
            &AtomicBool::new(false),
            |_, _, _| Err(http::Error::Status(status)),
            |_, _| unreachable!(),
        );
        assert_eq!(result, Err(expected));
    }
    for (source, key, cancelled) in [
        (Source::OpenCode, "fixture\r\ninject", false),
        (Source::OpenCode, "fixture", true),
        (Source::TypeSafeReport, "fixture", false),
    ] {
        assert!(
            check_with(
                source,
                key,
                &AtomicBool::new(cancelled),
                |_, _, _| panic!("unexpected request"),
                |_, _| panic!("unexpected CLI")
            )
            .is_err()
        );
    }
}

#[test]
fn grok_reports_the_allowance_of_the_account_that_stays_signed_in() {
    let report = |status, period, used| json!({"status": status, "period": period, "usedPercent": used, "resetsAt": "2027-01-04T00:00:00Z", "plan": "SuperGrok"});
    let read = || parse(Source::Grok, &report("ok", "weekly", 25.5));
    let person = |id| AccountIdentity::from_verified_parts(AccountProvider::Grok, &[id]);
    let snapshot = check_grok(|| Ok(person("one")), read).unwrap();
    assert_eq!(
        (used(&snapshot), snapshot.plan.as_deref()),
        (vec![25.5], Some("SuperGrok"))
    );
    let quota = snapshot.quota("grok-cli", TimeDelta::minutes(10));
    assert_eq!(quota.accounts[0].key, Some(person("one")));
    assert_eq!(quota.windows[0].length, Some(TimeDelta::days(7)));

    let asked = std::cell::Cell::new(false);
    let switched = || Ok(person(if asked.replace(true) { "two" } else { "one" }));
    assert_eq!(check_grok(switched, read), Err(Error::Unavailable));
    let unasked = || panic!("a report without a sign-in");
    assert_eq!(
        check_grok(|| Err(Error::NoSignIn), unasked),
        Err(Error::NoSignIn)
    );
    for (report, error) in [
        (report("signed_out", "weekly", 1.0), Error::Unavailable),
        (report("ok", "hourly", 1.0), Error::Invalid),
        (report("ok", "monthly", 101.0), Error::Invalid),
    ] {
        assert_eq!(parse(Source::Grok, &report), Err(error));
    }
}

#[test]
fn a_console_sign_in_names_its_organization_to_opencode() {
    let usage = serde_json::to_vec(&fixture()["opencode"]).unwrap();
    for organization in ["", "org_1"] {
        let team = Team {
            organization: organization.into(),
            ..Team::default()
        };
        let cancel = AtomicBool::new(false);
        let named = [("x-opencode-org-id", organization)];
        let mut credential = Credential::new("fixture".into(), String::new());
        credential.team = team;
        check_api_with(
            Source::OpenCode,
            &credential,
            &cancel,
            |host, _, headers| {
                assert_eq!(host, "opencode.ai");
                assert_eq!(headers[2..], named[..usize::from(!organization.is_empty())]);
                Ok(usage.clone())
            },
        )
        .unwrap();
    }
}

#[test]
fn factory_labels_require_a_verified_profile_and_survive_key_rotation() {
    let quota = serde_json::to_vec(&fixture()["factory"]).unwrap();
    let account = |key: &str, profile: Result<Vec<u8>, u32>| {
        let bearer = format!("Bearer {key}");
        let mut routes = Vec::new();
        let result = check_api_with(
            Source::Factory,
            &Credential::new(key.into(), String::new()),
            &AtomicBool::new(false),
            |host, route, headers| {
                assert_eq!(host, "api.factory.ai");
                assert!(headers.contains(&("Authorization", bearer.as_str())));
                routes.push(route.to_owned());
                match route {
                    "/api/billing/limits" => Ok(quota.clone()),
                    "/api/app/auth/me" => profile.clone().map_err(http::Error::Status),
                    _ => panic!("Unexpected provider route"),
                }
            },
        )
        .unwrap();
        assert_eq!(routes, ["/api/billing/limits", "/api/app/auth/me"]);
        result
    };
    let east = account(
        "factory-east-fixture",
        Ok(br#"{"userProfile":{"id":"fixture-factory-east"}}"#.to_vec()),
    );
    let rotated = account(
        "factory-east-rotated",
        Ok(br#"{"userProfile":{"workosUser":{"id":"fixture-factory-east"}}}"#.to_vec()),
    );
    let west = account(
        "factory-west-fixture",
        Ok(br#"{"userProfile":{"id":"fixture-factory-west"}}"#.to_vec()),
    );
    let expected =
        AccountIdentity::from_verified_parts(AccountProvider::Factory, &["fixture-factory-east"]);
    for snapshot in [&east, &rotated] {
        assert!(
            snapshot
                .rows
                .iter()
                .all(|row| row.account.as_ref() == Some(&expected))
        );
    }
    assert_ne!(west.rows[0].account, east.rows[0].account);

    for without_identity in [
        account("factory-fixture-key", Err(503)),
        account("factory-fixture-key", Ok(b"{".to_vec())),
        account(
            "factory-fixture-key",
            Ok(br#"{"userProfile":{"id":"unknown"}}"#.to_vec()),
        ),
    ] {
        assert_eq!(without_identity.rows.len(), east.rows.len());
        assert!(
            without_identity
                .rows
                .iter()
                .zip(&east.rows)
                .all(|(actual, expected)| {
                    actual.account.is_none()
                        && actual.label == expected.label
                        && actual.amount == expected.amount
                        && actual.resets_at == expected.resets_at
                })
        );
    }
}

#[test]
fn factory_accepts_older_reports_with_relative_resets_and_epoch_dates() {
    let report = json!({
        "usesTokenRateLimitsBilling": true,
        "limits": {
            "standard": {
                "fiveHour": {"usedPercent": 35, "secondsRemaining": 60},
                "weekly": {"usedPercent": 65, "windowEnd": 1799020800},
            }
        }
    });
    let result = parse(Source::Factory, &report).unwrap();
    assert_eq!(used(&result), [35.0, 65.0]);
    assert_eq!(
        result.rows[0].resets_at.unwrap().to_rfc3339(),
        "2027-01-01T00:03:00+00:00"
    );
    assert_eq!(
        result.rows[1].resets_at.unwrap().to_rfc3339(),
        "2027-01-04T00:00:00+00:00"
    );
}

#[test]
#[ignore = "use --release and --ignored --nocapture for the parser timing"]
fn replay_quota_fixture_batch() {
    let fixture = fixture();
    let batch = [
        (Source::OpenCode, "opencode"),
        (Source::Factory, "factory"),
        (Source::DeepSeek, "deepseek"),
        (Source::MiniMax, "minimax"),
        (Source::Antigravity, "antigravity"),
        (Source::Muse, "muse"),
    ]
    .map(|(source, name)| (source, serde_json::to_vec(&fixture[name]).unwrap()));
    let now = "2027-01-01T00:02:00Z".parse().unwrap();
    let iterations = 10_000;
    let start = Instant::now();
    let mut rows = 0;
    for _ in 0..iterations {
        for (source, payload) in &batch {
            rows += readings::parse(*source, std::hint::black_box(payload), now)
                .unwrap()
                .rows
                .len();
        }
    }
    assert_eq!(rows, iterations * 18);
    println!(
        "{} batches, {} parses, {rows} rows, {:.3} ms",
        iterations,
        iterations * batch.len(),
        start.elapsed().as_secs_f64() * 1000.0
    );
}

#[test]
fn every_vendor_color_row_is_used() {
    use crate::{usage::Tool, vendors};

    let models = [
        "baidu/ernie-5",
        "grok-4",
        "llama-4",
        "command-r",
        "mimo-v2",
        "doubao-1.6",
        "hunyuan-t1",
        "nemotron-3",
        "inkling-2",
        "longcat-2.6",
    ];
    let mut used: Vec<_> = Tool::ALL.into_iter().map(Tool::id).collect();
    used.extend(models.map(|model| vendors::model_vendor(model).unwrap()));
    for provider in PROVIDERS {
        let vendor = limit_readings::Provider::find(provider.id)
            .unwrap()
            .entry()
            .color;
        assert_eq!(vendors::VENDORS[vendors::vendor_index(vendor)].0, vendor);
        used.push(vendor);
    }
    let unused: Vec<_> = vendors::VENDORS
        .iter()
        .map(|(id, ..)| *id)
        .filter(|id| *id != "default" && !used.contains(id))
        .collect();
    assert_eq!(unused, Vec::<&str>::new());
}

#[cfg(windows)]
#[test]
fn a_tool_has_the_color_of_its_vendor() {
    use crate::usage::Tool;
    let palette = super::super::appearance::Palette::for_dark(true);
    // Gemini CLI follows Gemini, also when that color is changed.
    assert_eq!(palette.tool_color(Tool::Gemini), palette.vendor("gemini"));
    assert_eq!(
        palette.named_tool_color("new-tool"),
        palette.vendor("default")
    );
}

#[test]
fn every_named_window_can_be_chosen() {
    use limit_readings::{Choice, Provider};
    let tools = fixture();
    let coding: Value = serde_json::from_str(include_str!(
        "../../../benchmarks/coding_plan_quota_fixtures.json"
    ))
    .unwrap();
    let choices = [
        Choice::Session,
        Choice::Daily,
        Choice::Weekly,
        Choice::Billing,
    ];
    for (source, body, expected) in [
        (
            Source::OpenCode,
            &tools["opencode"],
            [true, false, true, true],
        ),
        (
            Source::Factory,
            &tools["factory"],
            [true, false, true, true],
        ),
        (
            Source::MiniMax,
            &tools["minimax"],
            [true, false, true, false],
        ),
        (
            Source::Antigravity,
            &tools["antigravity"],
            [true, false, true, false],
        ),
        (
            Source::Kimi,
            &coding["kimi_legacy"],
            [true, false, true, false],
        ),
        (
            Source::Kimi,
            &coding["kimi_current"],
            [true, false, false, true],
        ),
    ] {
        let snapshot = parse(source, body).unwrap();
        let labels: Vec<_> = snapshot.rows.iter().map(|row| &row.label).collect();
        let windows = snapshot.rows.iter().map(Reading::window);
        let now = snapshot.observed;
        let quota = Quota::new(Provider::CODEX, now, TimeDelta::minutes(5), windows, now).unwrap();
        let shown = choices.map(|choice| quota.window(choice).is_some());
        assert_eq!(shown, expected, "{labels:?}");
    }
}

#[test]
fn a_pasted_report_leaves_only_its_reading() {
    let report = include_str!("../../../benchmarks/typesafe_billing_fixtures.json");
    let report: Value = serde_json::from_str(report).unwrap();
    let mut reports = Reports::default();
    let snapshot = readings::typesafe_report(&report["account"].to_string(), Utc::now()).unwrap();
    for _ in 0..2 {
        reports.keep("typesafe", &snapshot);
    }
    reports.text = Zeroizing::new("fixture".into());
    reports.close();
    assert!(reports.text.is_empty());
    let states: Vec<_> = reports.states().collect();
    assert_eq!(states.len(), 1);
    assert_eq!(states[0].provider.entry().id, "typesafe");
}

#[test]
fn a_month_has_thirty_days_only_where_javis_counts_it_so() {
    let mut read = parse(Source::Muse, &fixture()["muse"]).unwrap();
    read.rows = vec![
        readings::meter("Monthly", Amount::Used(10.0), None),
        readings::meter("5-hour", Amount::Used(10.0), None),
    ];
    let mut length = |id| {
        let quota = read.quota(id, TimeDelta::minutes(10));
        read.rows.reverse();
        let monthly = quota
            .windows
            .iter()
            .find(|window| window.label == "Monthly");
        assert!(
            quota
                .windows
                .iter()
                .any(|row| row.length == Some(TimeDelta::hours(5)))
        );
        monthly.unwrap().length
    };
    assert_eq!(length("opencode"), Some(TimeDelta::days(30)));
    assert_eq!(length("cline"), None);
}

#[test]
fn a_reading_keeps_its_accounts_details_balances_and_age() {
    let tools = fixture();
    let factory = parse(Source::Factory, &tools["factory"]).unwrap();
    let quota = factory.quota("factory", TimeDelta::minutes(10));
    assert_eq!(quota.windows.len(), factory.rows.len());
    assert_eq!(quota.accounts.len(), 1);
    let balance = quota.windows.iter().find(|window| window.used.is_none());
    assert!(balance.is_some());
    let old = quota.checked + TimeDelta::minutes(10);
    assert!(quota.current(old).is_none());

    let account = |key: &str| {
        Some(AccountIdentity {
            provider: AccountProvider::Volcengine,
            key: key.into(),
        })
    };
    let mut plans = parse(Source::Muse, &tools["muse"]).unwrap();
    plans.rows[0].account = account("first");
    plans.rows[0].detail = Some("$5.00 used of $20.00".into());
    plans.rows[1].account = account("second");
    let mut third = readings::meter("Weekly", Amount::Used(10.0), None);
    third.account = account("first");
    plans.rows.push(third);
    let quota = plans.quota("volcengine", TimeDelta::minutes(10));
    let keys: Vec<_> = quota
        .accounts
        .iter()
        .map(|known| known.key.clone())
        .collect();
    assert_eq!(keys, [account("first"), account("second")]);
    let owners: Vec<_> = quota.windows.iter().map(|window| window.owner).collect();
    assert_eq!(owners, [0, 1, 0]);
    let detail = quota.windows[0].detail.as_deref();
    assert_eq!(detail, Some("$5.00 used of $20.00"));
}

#[test]
fn an_amount_of_nothing_has_no_sign() {
    for nothing in [-0.0, -0.000_000_001, 0.0] {
        assert_eq!(readings::shown(nothing).to_string(), "0");
        assert_eq!(readings::money(nothing), "0.00");
    }
    assert_eq!(readings::shown(-0.006).to_string(), "-0.01");
    let shown = [-0.5, 0.000_1, 12.0].map(readings::money);
    assert_eq!(shown, ["-0.50", "0.0001", "12.00"]);
}

#[test]
fn only_a_signed_in_cli_is_checked_without_a_credential() {
    let check = |id| {
        check_in_background(
            &Job {
                wanted: Wanted {
                    tool: id,
                    check: id,
                    origin: Origin::Cli,
                },
                max_age: TimeDelta::minutes(10),
                // A cancelled check starts nothing.
                cancelled: Arc::new(AtomicBool::new(true)),
                refused: None,
            },
            &Renewals::new(std::path::Path::new("generated")),
        )
        .map_err(|failure| failure.status)
    };
    for id in ["deepseek", "copilot", "kiro", "zed", "newapi-key", "codex"] {
        assert_eq!(check(id), Err(Status::NotSetUp), "{id}");
    }
    assert_eq!(check("muse"), Err(Status::Unavailable));
    for (error, status) in [
        (Error::CliSignedOut, Status::SignedOut),
        (Error::Unauthorized, Status::SignedOut),
        (Error::Throttled, Status::RateLimited),
        (
            Error::ThrottledFor(Duration::from_secs(9)),
            Status::RateLimited,
        ),
        (Error::NoSignIn, Status::NotSetUp),
        (Error::NotFound, Status::Unavailable),
        (Error::Redirected, Status::Unavailable),
        (Error::MissingCli, Status::NotSetUp),
        (Error::OldCli, Status::NotSetUp),
        (Error::Timeout, Status::Unavailable),
        (Error::CliFailed, Status::Unavailable),
        (Error::Invalid, Status::Unavailable),
    ] {
        assert_eq!(error.status(), status, "{error:?}");
    }
}

#[test]
fn a_saved_credential_is_opened_for_its_check_and_a_refused_one_says_so() {
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let key = Credential::new("fixture-key".into(), String::new());
    credentials.save(None, "deepseek", &key).unwrap();
    let record = credentials.accounts("deepseek").next().unwrap();
    let check = |record: &Record| {
        let wanted = Wanted {
            tool: "deepseek",
            check: "deepseek",
            origin: Origin::Saved(record.clone()),
        };
        check_in_background(
            &Job {
                wanted,
                max_age: TimeDelta::minutes(10),
                cancelled: Arc::new(AtomicBool::new(true)),
                refused: None,
            },
            &Renewals::new(std::path::Path::new("generated")),
        )
        .map_err(|failure| failure.status)
    };
    // It opens and then stops, because the check is already cancelled.
    assert_eq!(check(record), Err(Status::Unavailable));
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut record = serde_json::to_value(record).unwrap();
        change(&mut record);
        serde_json::from_value::<Record>(record).unwrap()
    };
    let damaged = changed(&|record| record["id"] = json!(2));
    assert_eq!(check(&damaged), Err(Status::Rejected));
    // A good key that Windows can't open now is tried again, and nobody is asked for it.
    let closed = changed(&|record| close(&mut record["protected"]));
    assert!(closed.open().is_err());
    assert_eq!(check(&closed), Err(Status::Unavailable));

    let status = |source, error| saved_failure(source, error).status;
    let console = Source::Web(web::Provider::OpenCodeConsole);
    for (source, error, expected) in [
        (Source::DeepSeek, Error::Unauthorized, Status::Rejected),
        (Source::DeepSeek, Error::Forbidden, Status::Rejected),
        (Source::OpenCode, Error::Unauthorized, Status::Rejected),
        (Source::OpenCode, Error::Forbidden, Status::NotSetUp),
        (console, Error::Unauthorized, Status::Rejected),
        (console, Error::Forbidden, Status::Unavailable),
        (console, Error::Redirected, Status::Rejected),
        (Source::DeepSeek, Error::Redirected, Status::Unavailable),
        (Source::DeepSeek, Error::Unavailable, Status::Unavailable),
    ] {
        assert_eq!(status(source, error), expected);
    }
    let wait = Duration::from_secs(90);
    let failure = saved_failure(Source::DeepSeek, Error::ThrottledFor(wait));
    assert_eq!(failure.wait, Some(wait));

    for (id, status, action) in [
        ("deepseek", Status::Rejected, Some("Update API key")),
        ("copilot", Status::Rejected, Some("Update API key")),
        ("cursor", Status::Rejected, Some("Update credential")),
        ("deepseek", Status::NotSetUp, Some("Add API key")),
        ("cursor", Status::NotSetUp, Some("Add credential")),
        ("cursor", Status::Unavailable, None),
        ("muse", Status::NotSetUp, None),
        ("grok-cli", Status::NotSetUp, Some("Run grok login")),
        ("grok-cli", Status::SignedOut, Some("Re-login")),
        ("grok-cli", Status::Unavailable, None),
        ("grok", Status::Rejected, Some("Update credential")),
        ("kiro-cli", Status::NotSetUp, Some("Run kiro-cli login")),
        ("kiro-cli", Status::SignedOut, Some("Run kiro-cli login")),
        ("kiro-cli", Status::Unavailable, None),
        (
            "volcengine",
            Status::NotSetUp,
            Some("Check arkcli login and plan"),
        ),
        ("volcengine", Status::Unavailable, None),
        ("hermes", Status::NotSetUp, Some("Run hermes auth add nous")),
        ("hermes", Status::SignedOut, Some("Open Hermes")),
        ("minimax-code", Status::SignedOut, Some("Open MiniMax Code")),
        ("cline", Status::SignedOut, None),
        ("cline", Status::ClineSignedOut, Some("Open Cline")),
        ("cline", Status::Rejected, Some("Update API key")),
        ("kiro", Status::NotSetUp, None),
    ] {
        assert_eq!(credential_action(id, status), action, "{id}");
    }
}

#[test]
fn cline_distinguishes_a_refused_app_sign_in_from_an_api_key() {
    for (key, expected) in [
        ("workos:fixture", Status::ClineSignedOut),
        ("fixture-key", Status::Rejected),
    ] {
        let credential = Credential::new(key.into(), String::new());
        let refused = Failure::refused(credential.fingerprint());
        let failed = sign_in_failure(Source::Cline, &credential, refused);
        assert_eq!(failed.status, expected);
        assert_eq!(failed.refused, refused.refused);
    }
}

#[test]
fn a_refused_sign_in_is_not_sent_again_until_it_changes() {
    let first = Credential::new("fixture-one".into(), String::new());
    let second = Credential::new("fixture-two".into(), String::new());
    let refused = check_sign_in(&first, None, |_| Err(Error::Unauthorized)).unwrap_err();
    assert_eq!(refused.status, Status::SignedOut);
    assert_eq!(refused, Failure::refused(first.fingerprint()));
    let again = check_sign_in(&first, refused.refused, |_| panic!("sent again"));
    assert_eq!(again, Err(refused));
    let reading = || parse(Source::Muse, &fixture()["muse"]);
    assert!(check_sign_in(&second, refused.refused, |_| reading()).is_ok());
}

#[test]
fn every_check_goes_to_one_named_host_and_only_with_its_fields() {
    let key = |key: &str, workspace: &str| Credential::new(key.into(), workspace.into());
    for (id, credential, host) in [
        ("deepseek", key("fixture", ""), Some("api.deepseek.com")),
        ("minimax", key("fixture", ""), Some("www.minimax.io")),
        ("minimax-cn", key("fixture", ""), Some("api.minimaxi.com")),
        ("cline", key("workos:fixture", ""), Some("api.cline.bot")),
        ("devin", key("fixture", "example-org"), Some("app.devin.ai")),
        ("deepseek", key("work:fixture", ""), None),
        ("deepseek", key("", ""), None),
        ("devin", key("fixture", ""), None),
        ("mimo", key("tp-fixture", ""), None),
        // These have no request a credential could go with.
        ("muse", key("fixture", ""), None),
        ("typesafe", key("fixture", ""), None),
        ("kiro", key("fixture", ""), None),
        ("minimax-code", key("fixture", ""), None),
        ("unknown", key("fixture", ""), None),
    ] {
        assert_eq!(destination(id, &credential), host, "{id}");
    }
}

#[test]
fn minimax_regions_and_balances_stay_apart() {
    for (source, host, currency) in [
        (Source::MiniMaxBalance, "api.minimax.io", "USD"),
        (Source::MiniMaxBalanceCn, "api.minimaxi.com", "CNY"),
    ] {
        let answer = |result: Result<Value, http::Error>| {
            check_api_with(
                source,
                &Credential::new("fixture-key".into(), String::new()),
                &AtomicBool::new(false),
                |sent, route, headers| {
                    assert_eq!((sent, route), (host, "/account/query_balance"));
                    assert_eq!(headers[0], ("Authorization", "Bearer fixture-key"));
                    result
                        .as_ref()
                        .map(ToString::to_string)
                        .map(Into::into)
                        .map_err(|error| *error)
                },
            )
        };
        let body = json!({"available_amount": "12.5", "base_resp": {"status_code": 0}});
        let snapshot = answer(Ok(body)).unwrap();
        assert_eq!(balance(&snapshot.rows[0].amount), (currency, "12.50"));
        for refused in [
            Ok(json!({"base_resp": {"status_code": 1004}})),
            Err(http::Error::Status(400)),
        ] {
            assert_eq!(answer(refused), Err(Error::Unauthorized));
        }
        assert_eq!(answer(Ok(json!({}))), Err(Error::Invalid));
    }
}

/// A Cookie from the old MiMo address stays on this computer. The server here answers one
/// from the new address.
#[test]
fn only_a_cookie_from_the_new_mimo_console_is_sent() {
    use std::io::{Read, Write};
    let source = web::Provider::MimoConsole;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let check = |cookie: &str| {
        let send = |host: &str, route: &str, method: http::Method<'_>, headers: &[(&str, &str)]| {
            assert_eq!(host, "mimo.mi.com");
            http::request(
                "127.0.0.1",
                port,
                &format!("/plain{route}"),
                method,
                headers,
                4096,
            )
        };
        let read = source.check_with(cookie, "", &AtomicBool::new(false), send);
        read.map_err(|error| saved_failure(Source::Web(source), error).status)
    };
    let names = |cookie| web::missing_cookies(source, cookie);

    let old = "api-platform_serviceToken=old-session; api-platform_ph=ph; userId=fixture";
    assert!(matches!(check(old), Err(Status::Rejected)));
    assert!(server.accept().is_err(), "Nothing is sent");
    assert_eq!(names(old).as_deref(), Some("mimo-mi-st_serviceToken"));
    let credential = Credential::new(old.into(), String::new());
    assert_eq!(destination("mimo-console", &credential), None);
    let action = credential_action("mimo-console", Status::Rejected);
    assert_eq!(action, Some("Update credential"));

    server.set_nonblocking(false).unwrap();
    let answers = std::thread::spawn(move || {
        let bodies = [
            json!({"code": 0, "data": {"balance": "12.50", "currency": "USD"}}),
            json!({}),
            json!({}),
            json!({}),
        ];
        bodies.map(|body| {
            let (mut client, _) = server.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                client.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let body = body.to_string();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}", body.len());
            write!(client, "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
            String::from_utf8(request).unwrap()
        })
    });
    let new =
        format!("Cookie: other=1; mimo-mi-st_serviceToken=new-session; mimo-mi-st_slh=slh; {old}");
    assert_eq!(names(&new), None);
    assert_eq!(check(&new).unwrap().rows.len(), 1);
    let requests = answers.join().unwrap();
    let routes = ["balance", "tokenPlan/detail", "tokenPlan/usage", "usage"];
    for (request, route) in requests.iter().zip(routes) {
        let line = format!("GET /plain/platform/api/v1/{route} HTTP/1.1\r\n");
        assert!(request.starts_with(&line), "{request}");
        let cookie = "mimo-mi-st_serviceToken=new-session; mimo-mi-st_slh=slh; userId=fixture\r\n";
        assert!(request.contains(cookie), "{request}");
        assert!(!request.contains("api-platform"), "{request}");
    }
}

/// The whole way of a saved key, against a server on this computer.
#[test]
fn a_saved_key_follows_the_servers_answers() {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let port = server.local_addr().unwrap().port();
    let root = tempfile::tempdir().unwrap();
    let mut credentials = Credentials::open(root.path());
    let key = Credential::new("fixture-key".into(), String::new());
    credentials.save(None, "deepseek", &key).unwrap();
    let record = credentials.accounts("deepseek").next().unwrap();
    let id = record.id;
    let wanted = vec![Wanted {
        tool: "deepseek",
        check: "deepseek",
        origin: Origin::Saved(record.clone()),
    }];

    let ask = move |job: &Job| {
        let Origin::Saved(record) = &job.wanted.origin else {
            panic!("a saved key");
        };
        let key = record.open().unwrap();
        let send = |_: &str, _: &str, headers: &[(&str, &str)]| {
            let get = http::Method::Get;
            http::request("127.0.0.1", port, "/plain", get, headers, 4096)
        };
        let read = check_api_with(Source::DeepSeek, &key, &job.cancelled, send);
        let read = read.map_err(|error| saved_failure(Source::DeepSeek, error))?;
        Ok(read.quota("deepseek", job.max_age))
    };
    let mut checks = Checks::new(ask, || ());
    let answer = |status: &str, body: &str| {
        let start = Instant::now();
        let mut client = loop {
            assert!(start.elapsed() < Duration::from_secs(10));
            match server.accept() {
                Ok((client, _)) => break client,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        client.set_nonblocking(false).unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            client.read_exact(&mut byte).unwrap();
            request.push(byte[0]);
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.contains("Bearer fixture-key"));
        let length = body.len();
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}");
        write!(client, "{head}\r\nConnection: close\r\n\r\n{body}").unwrap();
    };
    let settle = |checks: &Checks, status, has_reading| {
        let start = Instant::now();
        let state = loop {
            let state = checks.states().pop();
            if let Some(state) = state.filter(|state| state.status == status) {
                break state;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{status:?}");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(
            (state.quota.is_some(), state.account),
            (has_reading, Some(id))
        );
        assert!(!format!("{state:?}").contains("fixture-key"));
    };
    // A request that nobody answers would keep its check running.
    let quiet = |checks: &mut Checks| {
        crate::windows::limit_checks::tests::rest(checks);
        server.accept().is_err()
    };

    checks.configure(Vec::new(), Default::default());
    checks.refresh(None);
    assert!(quiet(&mut checks), "Nothing is sent for a tool that is off");
    checks.configure(wanted.clone(), Default::default());
    answer("200 OK", &fixture()["deepseek"].to_string());
    settle(&checks, Status::Ready, true);

    checks.refresh(None);
    answer("307 Moved\r\nLocation: /plain/elsewhere", "");
    settle(&checks, Status::Unavailable, true);
    assert!(quiet(&mut checks), "The key doesn't follow a redirect");

    checks.refresh(None);
    answer("401 Unauthorized", "");
    settle(&checks, Status::Rejected, false);
    assert!(quiet(&mut checks));

    checks.refresh(None);
    answer("429 Too Many Requests\r\nRetry-After: 60", "");
    settle(&checks, Status::RateLimited, false);
    checks.refresh(None);
    assert!(quiet(&mut checks), "A refresh waits too");
    // Turning the tool off and on doesn't get around the wait.
    checks.configure(Vec::new(), Default::default());
    checks.configure(wanted, Default::default());
    assert!(quiet(&mut checks));
    settle(&checks, Status::RateLimited, false);
}
