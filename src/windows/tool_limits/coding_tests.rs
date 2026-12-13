use super::*;

#[test]
fn clinepass_reads_one_scoped_plan_request_in_window_order() {
    let snapshot = check_api_with(
        Source::Cline,
        "fixture-clinepass",
        &Team::default(),
        &AtomicBool::new(false),
        |host, route, headers| {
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
        (404, Error::Unavailable),
        (429, Error::Throttled),
    ] {
        let result = check_api_with(
            Source::Cline,
            "fixture-clinepass",
            &Team::default(),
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
fn glm_team_uses_one_explicit_organization_and_project() {
    let fixture = fixture();
    let cancel = AtomicBool::new(false);
    let team = Team {
        organization: "fixture-org".into(),
        project: "fixture-project".into(),
    };
    let actual = check_api_with(
        Source::ZaiTeam,
        "fixture-team",
        &team,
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
    assert!(matches!(
        check_api_with(
            Source::ZaiTeam,
            "fixture-team",
            &Team::default(),
            &cancel,
            |_, _, _| { panic!("Incomplete team selection must not make a request") }
        ),
        Err(Error::Invalid)
    ));
}
