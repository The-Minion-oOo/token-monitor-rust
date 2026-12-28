use super::*;
use crate::windows::limit_readings::Counter;

fn credential_for(key: &str, team: &Team) -> Credential {
    let mut credential = Credential::new(key.into(), String::new());
    credential.team = team.clone();
    credential
}

fn mimo_fixtures() -> Value {
    serde_json::from_str(include_str!("../../../benchmarks/mimo_quota_fixtures.json")).unwrap()
}

#[test]
fn mimo_scopes_each_key_type_to_its_documented_host() {
    let fixture = mimo_fixtures();
    for (source, key, other_key, host, route, sample) in [
        (
            Source::MimoBalance,
            "sk-fixture-mimo",
            "tp-fixture-mimo",
            "api.xiaomimimo.com",
            "/v1/platform/balance",
            "api_balance",
        ),
        (
            Source::MimoPlanCn,
            "tp-fixture-mimo",
            "sk-fixture-mimo",
            "token-plan-cn.xiaomimimo.com",
            "/v1/platform/token_plan",
            "api_plan",
        ),
    ] {
        let auth = format!("Bearer {key}");
        let snapshot = check_api_with(
            source,
            &Credential::new(key.into(), String::new()),
            &AtomicBool::new(false),
            |actual_host, actual_route, headers| {
                assert_eq!((actual_host, actual_route), (host, route));
                assert_eq!(
                    headers,
                    [
                        ("Authorization", auth.as_str()),
                        ("Accept", "application/json")
                    ]
                );
                Ok(serde_json::to_vec(&fixture[sample]).unwrap())
            },
        )
        .unwrap();
        if source == Source::MimoBalance {
            assert_eq!(snapshot.spending_enabled, Some(true));
            assert_eq!(
                snapshot.rows[0].amount,
                Amount::Balance {
                    currency: "CNY".into(),
                    total: "120.25".into()
                }
            );
            assert_eq!(
                snapshot.rows[1].amount,
                Amount::Balance {
                    currency: "CNY".into(),
                    total: "5.10".into()
                }
            );
        } else {
            assert_eq!(used(&snapshot), [25.0]);
            assert_eq!(
                snapshot.rows[0].resets_at,
                Some("2027-01-31T23:59:59Z".parse().unwrap())
            );
        }
        assert_eq!(
            check_api_with(
                source,
                &Credential::new(other_key.into(), String::new()),
                &AtomicBool::new(false),
                |_, _, _| panic!("must not forward the other key type")
            ),
            Err(Error::Unauthorized)
        );
    }
}

#[test]
fn mimo_credits_preserve_overage_and_validate_totals() {
    let fixture = mimo_fixtures();
    let mut plan = fixture["api_plan"].clone();
    plan["quota"]["used_credits"] = json!(1250);
    plan["quota"]["remaining_credits"] = json!(0);
    let overage = parse(Source::MimoPlanCn, &plan).unwrap();
    assert_eq!(used(&overage), [100.0]);
    assert_eq!(
        overage.rows[0].detail.as_deref(),
        Some("1250 of 1000 credits used · 0 remaining")
    );
    plan["quota"]["total_credits"] = json!(0);
    let zero = parse(Source::MimoPlanCn, &plan).unwrap();
    assert!(used(&zero).is_empty());
    plan["quota"]["remaining_credits"] = json!(2);
    assert_eq!(parse(Source::MimoPlanCn, &plan), Err(Error::Invalid));

    let mut balance = fixture["api_balance"].clone();
    balance["is_available"] = json!(false);
    assert_eq!(
        parse(Source::MimoBalance, &balance)
            .unwrap()
            .spending_enabled,
        Some(false)
    );
    balance["balance_infos"][0]["frozen_balance"] = json!("bad");
    assert_eq!(parse(Source::MimoBalance, &balance), Err(Error::Invalid));
}

#[test]
fn clinepass_reads_one_scoped_plan_request_in_window_order() {
    let snapshot = check_api_with(
        Source::Cline,
        &Credential::new("fixture-clinepass".into(), String::new()),
        &AtomicBool::new(false),
        |host, route, headers| {
            if route == "/api/v1/users/me" {
                assert_eq!(host, "api.cline.bot");
                return Err(http::Error::Status(404));
            }
            assert_eq!(
                (host, route),
                ("api.cline.bot", "/api/v1/users/me/plan/usage-limits")
            );
            assert_eq!(
                headers,
                [
                    ("Authorization", "Bearer fixture-clinepass"),
                    ("Accept", "application/json")
                ]
            );
            Ok(include_bytes!("../../../benchmarks/clinepass_quota_fixture.json").to_vec())
        },
    )
    .unwrap();
    assert_eq!(used(&snapshot), [12.5, 100.0, 0.0]);
    let windows: Vec<_> = snapshot
        .rows
        .iter()
        .map(|row| (row.label.as_str(), row.minutes, row.resets_at))
        .collect();
    assert_eq!(
        windows,
        [
            (
                "5-hour",
                Some(300.0),
                Some("2027-01-01T04:00:00Z".parse().unwrap())
            ),
            (
                "Weekly",
                Some(10_080.0),
                Some("2027-01-04T00:00:00Z".parse().unwrap())
            ),
            ("Monthly", None, None),
        ]
    );
}

#[test]
fn clinepass_handles_missing_quota_and_invalid_values() {
    assert!(matches!(
        parse(Source::Cline, &json!({"success":true,"data":{"limits":[]}})),
        Err(Error::Unavailable)
    ));
    for limit in [
        json!({"type":"five_hour", "percentUsed":"invalid"}),
        json!({"type":"five_hour", "percentUsed":-1}),
        json!({"type":"monthly", "percent_used":12, "resets_at":"soon"}),
        json!({"type":12, "percentUsed":30}),
    ] {
        let body = json!({"success":true,"data":{"limits":[limit]}});
        assert!(matches!(parse(Source::Cline, &body), Err(Error::Invalid)));
    }
    for (status, expected) in [
        (401, Error::Unauthorized),
        (403, Error::Forbidden),
        (404, Error::NotFound),
        (429, Error::Throttled),
    ] {
        let result = check_api_with(
            Source::Cline,
            &Credential::new("fixture-clinepass".into(), String::new()),
            &AtomicBool::new(false),
            |_, _, _| Err(http::Error::Status(status)),
        );
        assert_eq!(result.unwrap_err(), expected);
    }
}

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../benchmarks/coding_plan_quota_fixtures.json"
    ))
    .unwrap()
}

fn verify(
    source: Source,
    fixture: &Value,
    target: (&str, &str),
    expected: &[(&str, f64, &str, Option<f64>)],
) -> Snapshot {
    let cancel = AtomicBool::new(false);
    let actual = check_with(
        source,
        "fixture-key",
        &cancel,
        |host, route, key| {
            assert_eq!((host, route, key), (target.0, target.1, "fixture-key"));
            Ok(serde_json::to_vec(fixture).unwrap())
        },
        |_, _| panic!("A coding quota request must use authenticated HTTPS"),
    )
    .unwrap();
    let rows: Vec<_> = actual
        .rows
        .iter()
        .map(|row| {
            let Amount::Used(used) = row.amount else {
                panic!("Expected a quota meter")
            };
            (
                row.label.as_str(),
                used,
                row.resets_at.unwrap().to_rfc3339(),
                row.minutes,
            )
        })
        .collect();
    assert_eq!(
        rows,
        expected
            .iter()
            .map(|&(label, used, reset, minutes)| { (label, used, reset.to_owned(), minutes) })
            .collect::<Vec<_>>()
    );
    actual
}

#[test]
fn kimi_older_and_current_quotas_keep_the_reported_windows() {
    let fixture = fixture();
    let route = ("api.kimi.com", "/coding/v1/usages");
    let hour = "2027-01-01T04:00:00+00:00";
    verify(
        Source::Kimi,
        &fixture["kimi_legacy"],
        route,
        &[
            ("5-hour", 25.0, hour, Some(300.0)),
            ("Weekly", 37.5, "2027-01-04T00:00:00+00:00", Some(10080.0)),
        ],
    );
    let current = verify(
        Source::Kimi,
        &fixture["kimi_current"],
        route,
        &[
            ("5-hour", 62.5, hour, Some(300.0)),
            ("Monthly", 100.0, "2027-02-01T00:00:00+00:00", None),
        ],
    );
    assert_eq!(
        current.rows[1].detail.as_deref(),
        Some("Kimi 87.5% · Code 37.5%")
    );
}

#[test]
fn glm_checks_the_selected_region_and_keeps_mcp_monthly() {
    let fixture = fixture();
    let route = "/api/monitor/usage/quota/limit";
    let hour = "2027-01-01T04:00:00+00:00";
    let global = verify(
        Source::ZaiGlobal,
        &fixture["glm_global"],
        ("api.z.ai", route),
        &[
            ("5-hour", 37.5, hour, Some(300.0)),
            ("Weekly", 60.0, "2027-01-04T00:00:00+00:00", Some(10080.0)),
            ("MCP", 20.0, "2027-02-01T00:00:00+00:00", None),
        ],
    );
    assert_eq!(
        global.rows[2].detail.as_deref(),
        Some("Monthly tool allowance")
    );
    verify(
        Source::ZaiChina,
        &fixture["glm_china"],
        ("open.bigmodel.cn", route),
        &[("5-hour", 25.0, hour, Some(300.0))],
    );
    assert!(matches!(
        parse(Source::ZaiGlobal, &fixture["glm_denied"]),
        Err(Error::Unauthorized)
    ));
    assert!(matches!(
        parse(Source::ZaiChina, &json!({"code":403})),
        Err(Error::Unauthorized)
    ));
}

#[test]
fn empty_and_malformed_coding_quotas_do_not_create_a_zero_usage_row() {
    assert!(matches!(
        parse(
            Source::Kimi,
            &json!({"usages":{"limit_month_total":{"used_ratio":-0.1}}})
        ),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        parse(
            Source::ZaiGlobal,
            &json!({"data":{"limits":[{"type":"UNKNOWN","percentage":0}]}})
        ),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        parse(Source::Kimi, &json!({"usage":{"used":-1,"limit":100}})),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        parse(
            Source::ZaiGlobal,
            &json!({"data":{"limits":[
                {"type":"TOKENS_LIMIT","percentage":-1},
                {"type":"CREDIT_LIMIT","usage":100,"remaining":101}
            ]}})
        ),
        Err(Error::Unavailable)
    ));
}

#[test]
fn explicit_cadence_wins_and_duplicate_short_glm_windows_do_not_become_weekly() {
    let kimi = parse(
        Source::Kimi,
        &json!({
            "limits":[{"percent":90,"duration":1,"timeUnit":"week"},{"percent":20}],
            "usages":{"limit_5h":{"used_ratio":0.5}},
        }),
    )
    .unwrap();
    assert_eq!(
        kimi.rows
            .iter()
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>(),
        ["5-hour", "Weekly", "Quota window"]
    );
    assert_eq!(used(&kimi), [50.0, 90.0, 20.0]);
    let glm = parse(
        Source::ZaiGlobal,
        &json!({"data":{"limits":[
            {"type":"TOKENS_LIMIT","unit":3,"number":5,"percentage":20},
            {"type":"CREDIT_LIMIT","unit":3,"number":5,"percentage":90}
        ]}}),
    )
    .unwrap();
    assert_eq!(glm.rows[0].label, "5-hour");
    assert_eq!(used(&glm), [90.0]);
}

#[test]
fn kimi_legacy_label_does_not_replace_a_distinct_window() {
    for (name, label) in [("15-hour", "Quota window"), ("Monthly", "Monthly")] {
        let actual = parse(
            Source::Kimi,
            &json!({
                "usage":{"name":name,"percent":90},
                "usages":{"limit_5h":{"used_ratio":0.2}}
            }),
        )
        .unwrap();
        assert_eq!(actual.rows[0].label, "5-hour");
        assert_eq!(actual.rows[1].label, label);
        assert_eq!(used(&actual), [20.0, 90.0]);
    }
}

#[test]
fn a_glm_key_has_a_balance_with_or_without_a_plan() {
    let plan = &fixture()["glm_global"];
    let cash = json!({"data": {"availableBalance": "7.5", "totalSpendAmount": 2.5}});
    let check = |source, quota: &Value, cash: Option<&Value>, enabled| {
        let mut credential = Credential::new("fixture-key".into(), String::new());
        credential.extra_requests = enabled;
        let mut asked = 0;
        let result = check_api_with(
            source,
            &credential,
            &AtomicBool::new(false),
            |_, route, _| {
                asked += 1;
                let answer = if route.contains("/monitor/") {
                    Some(quota)
                } else {
                    cash
                };
                let answer = answer.ok_or(http::Error::Status(500))?;
                Ok(serde_json::to_vec(answer).unwrap())
            },
        );
        (result, asked)
    };
    let balance = |snapshot: &Snapshot| {
        let row = snapshot.rows.last().unwrap();
        let counter = row.spend.as_ref().and_then(|spend| spend.counter);
        (row.window().amount, counter)
    };
    let spent = Some(Counter::Spent(2.5));
    let with_plan = check(Source::ZaiGlobal, plan, Some(&cash), true).0.unwrap();
    let (only_plan, asked) = check(Source::ZaiGlobal, plan, Some(&cash), false);
    assert_eq!(asked, 1);
    assert_eq!(with_plan.rows.len(), only_plan.unwrap().rows.len() + 1);
    assert_eq!(balance(&with_plan), (Some("$7.50".into()), spent));
    let none = json!({"code": 500, "success": false});
    let without = check(Source::ZaiChina, &none, Some(&cash), true).0.unwrap();
    assert_eq!(
        (without.rows.len(), balance(&without)),
        (1, (Some("¥7.50".into()), spent))
    );
    assert!(check(Source::ZaiChina, &none, None, true).0.is_err());
    let (refused, asked) = check(Source::ZaiChina, &json!({"code": 401}), Some(&cash), true);
    assert_eq!((refused.err(), asked), (Some(Error::Unauthorized), 1));
}

#[test]
fn glm_team_uses_one_explicit_organization_and_project() {
    let fixture = fixture();
    let cancel = AtomicBool::new(false);
    let team = Team {
        organization: "fixture-org".into(),
        project: "fixture-project".into(),
    };
    let actual = check_api_with(
        Source::ZaiTeam,
        &credential_for("fixture-team", &team),
        &cancel,
        |host, route, headers| {
            assert_eq!(host, "open.bigmodel.cn");
            assert_eq!(route, "/api/monitor/usage/quota/limit?type=2");
            assert_eq!(
                headers,
                &[
                    ("Authorization", "Bearer fixture-team"),
                    ("Accept", "application/json"),
                    ("bigmodel-organization", "fixture-org"),
                    ("bigmodel-project", "fixture-project")
                ]
            );
            Ok(serde_json::to_vec(&fixture["glm_team"]).unwrap())
        },
    )
    .unwrap();
    assert_eq!(used(&actual), [20.0]);
    let account = actual.rows[0].account.as_ref().unwrap();
    assert_eq!(account.provider, AccountProvider::ZaiTeam);
    assert_eq!(actual.plan.as_deref(), Some("Team"));
    let mut named = fixture["glm_team"].clone();
    named["data"]["planName"] = serde_json::json!("glm_team_plus");
    assert_eq!(
        parse(Source::ZaiTeam, &named).unwrap().plan.as_deref(),
        Some("GLM Team Plus")
    );
    assert_eq!(
        account,
        &AccountIdentity::from_verified_parts(
            AccountProvider::ZaiTeam,
            &["fixture-org", "fixture-project"]
        )
    );
    let payload = serde_json::to_vec(&fixture["glm_team"]).unwrap();
    let rotated = check_api_with(
        Source::ZaiTeam,
        &credential_for("rotated-fixture-key", &team),
        &cancel,
        |_, _, _| Ok(payload.clone()),
    )
    .unwrap();
    assert_eq!(rotated.rows[0].account.as_ref(), Some(account));
    for changed in [
        Team {
            project: "fixture-other-project".into(),
            ..team.clone()
        },
        Team {
            organization: "fixture-other-org".into(),
            ..team.clone()
        },
    ] {
        let scoped = check_api_with(
            Source::ZaiTeam,
            &credential_for("fixture-team", &changed),
            &cancel,
            |_, _, _| Ok(payload.clone()),
        )
        .unwrap();
        assert_ne!(scoped.rows[0].account.as_ref(), Some(account));
    }
    assert!(
        parse(Source::ZaiTeam, &fixture["glm_team"]).unwrap().rows[0]
            .account
            .is_none()
    );
    let mut denied = fixture["glm_team"].clone();
    denied["code"] = json!(401);
    assert!(matches!(
        check_api_with(
            Source::ZaiTeam,
            &credential_for("fixture-team", &team),
            &cancel,
            |_, _, _| { Ok(serde_json::to_vec(&denied).unwrap()) }
        ),
        Err(Error::Unauthorized)
    ));
    assert!(
        check_api_with(
            Source::ZaiTeam,
            &credential_for("fixture-team", &team),
            &cancel,
            |_, _, _| {
                cancel.store(true, Ordering::Relaxed);
                Ok(payload.clone())
            }
        )
        .is_err()
    );
    cancel.store(false, Ordering::Relaxed);
    assert!(matches!(
        check_api_with(
            Source::ZaiTeam,
            &Credential::new("fixture-team".into(), String::new()),
            &cancel,
            |_, _, _| { panic!("Incomplete team selection must not make a request") }
        ),
        Err(Error::Invalid)
    ));
}
