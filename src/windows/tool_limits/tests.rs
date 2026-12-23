use super::*;
use serde_json::{Value, json};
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
            assert_eq!(
                row.amount,
                Amount::Balance {
                    currency: "USD".into(),
                    total: total.into()
                }
            );
            assert_eq!(row.resets_at, None);
            assert_eq!(row.minutes, None);
        }
        assert_eq!(result.spending_enabled, None);
    }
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
        (302, Error::Unavailable),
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
fn factory_labels_require_a_verified_profile_and_survive_key_rotation() {
    let quota = serde_json::to_vec(&fixture()["factory"]).unwrap();
    let account = |key: &str, profile: Result<Vec<u8>, u32>| {
        let bearer = format!("Bearer {key}");
        let mut routes = Vec::new();
        let result = check_api_with(
            Source::Factory,
            key,
            &Team::default(),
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
fn closing_disposes_of_late_results_without_starting_a_second_worker() {
    let (send, result) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut view = Limits {
        task: Some(Task {
            result,
            cancelled: Arc::clone(&cancel),
            local: true,
        }),
        key: "fixture".into(),
        ..Limits::default()
    };
    view.close();
    assert!(view.key.is_empty());
    assert!(cancel.load(Ordering::Relaxed));
    let context = Context::default();
    assert!(view.finishing_on_quit(&context));
    send.send(Ok(parse(Source::Muse, &fixture()["muse"]).unwrap()))
        .unwrap();
    assert!(!view.finishing_on_quit(&context));
    assert!(view.task.is_none());
    assert!(view.result.is_none());
}

#[test]
fn editing_a_credential_discards_the_previous_accounts_results() {
    let (send, result) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut view = Limits {
        task: Some(Task {
            result,
            cancelled: Arc::clone(&cancel),
            local: false,
        }),
        key: "other-account".into(),
        result: Some(parse(Source::Muse, &fixture()["muse"])),
        ..Limits::default()
    };
    view.discard_check();
    assert_eq!(view.key, "other-account");
    assert!(view.result.is_none());
    assert!(cancel.load(Ordering::Relaxed));
    send.send(parse(Source::Muse, &fixture()["muse"])).unwrap();
    view.collect();
    assert!(view.result.is_none());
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
    use crate::{usage::Tool, windows::theme};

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
    ];
    let mut used: Vec<_> = Tool::ALL.into_iter().map(Tool::id).collect();
    used.extend(models.map(|model| theme::model_vendor(model).unwrap()));
    for provider in PROVIDERS {
        let vendor = limit_readings::Provider::find(provider.id)
            .unwrap()
            .entry()
            .color;
        assert_eq!(theme::VENDORS[theme::vendor_index(vendor)].0, vendor);
        used.push(vendor);
    }
    let unused: Vec<_> = theme::VENDORS
        .iter()
        .map(|(id, ..)| *id)
        .filter(|id| *id != "default" && !used.contains(id))
        .collect();
    assert_eq!(unused, Vec::<&str>::new());
    let palette = Palette::for_dark(true);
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
fn surfaces_keep_a_reading_until_the_provider_refuses_the_sign_in() {
    let report = include_str!("../../../benchmarks/typesafe_billing_fixtures.json");
    let report: Value = serde_json::from_str(report).unwrap();
    let import = || readings::typesafe_report(&report["account"].to_string(), Utc::now());
    let index = |source| {
        PROVIDERS
            .iter()
            .position(|provider| provider.source == source)
    };
    let mut view = Limits {
        selected: index(Source::TypeSafeReport).unwrap(),
        ..Limits::default()
    };
    view.finish(import());
    assert_eq!(view.recent().len(), 1);
    view.close();
    view.finish(Err(Error::Timeout));
    assert_eq!(view.recent().len(), 1);
    view.selected = index(Source::DeepSeek).unwrap();
    view.finish(Err(Error::Unauthorized));
    assert_eq!(view.recent().len(), 1, "Another provider keeps its reading");
    view.selected = index(Source::TypeSafeReport).unwrap();
    for error in [Error::Unauthorized, Error::CliSignedOut] {
        view.finish(import());
        view.finish(Err(error));
        assert!(view.recent().is_empty());
    }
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
    plans.rows[0].detail = Some("USD 5.00 used of 20.00".into());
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
    assert_eq!(detail, Some("USD 5.00 used of 20.00"));
}

#[test]
fn only_a_signed_in_cli_is_checked_without_a_credential() {
    let cancelled = AtomicBool::new(true);
    let check = |id| check_cli(id, TimeDelta::minutes(10), &cancelled);
    // A pasted key is never needed, and a cancelled check starts nothing.
    for id in ["deepseek", "copilot", "kiro", "zed", "newapi-key", "codex"] {
        assert_eq!(check(id), Err(Status::NotSetUp), "{id}");
    }
    assert_eq!(check("muse"), Err(Status::Unavailable));
    for (error, status) in [
        (Error::CliSignedOut, Status::SignedOut),
        (Error::Unauthorized, Status::SignedOut),
        (Error::Throttled, Status::RateLimited),
        (Error::MissingCli, Status::NotSetUp),
        (Error::OldCli, Status::NotSetUp),
        (Error::Timeout, Status::Unavailable),
        (Error::CliFailed, Status::Unavailable),
        (Error::Invalid, Status::Unavailable),
    ] {
        assert_eq!(error.status(), status, "{error:?}");
    }
}
