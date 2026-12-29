use super::*;
use crate::windows::currency::written;
use crate::windows::limit_readings::Spend;
use crate::windows::tool_limits::readings::{self, Amount, Reading, parse};

fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../../benchmarks/web_quota_fixtures.json"
    ))
    .unwrap()
}

fn expected_meters(rows: &[Reading], expected: &[f64]) {
    let actual: Vec<_> = rows
        .iter()
        .filter_map(|row| match row.amount {
            Amount::Used(amount) => Some(amount),
            _ => None,
        })
        .collect();
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.into_iter().zip(expected) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }
}

#[test]
fn trae_browser_uses_a_fresh_exchange_and_the_dashboard_summary() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/trae_browser_quota_fixtures.json"
    ))
    .unwrap();
    for (scenario, cookie, expected) in [
        (
            "current",
            "sessionid=fixture-one",
            "2455.51 of 15800 credits used · 13344.49 remaining",
        ),
        (
            "overage",
            "sessionid=fixture-two",
            "25 of 20 credits used · 0 remaining",
        ),
        (
            "zero",
            "sessionid=fixture-zero",
            "7.5 of 0 credits used · 0 remaining",
        ),
    ] {
        let mut calls = 0;
        let result = Provider::TraeBrowser
            .check_with(
                cookie,
                "",
                &AtomicBool::new(false),
                |host, route, method, headers| {
                    calls += 1;
                    assert_eq!(host, "api.trae.cn");
                    assert!(headers.contains(&("Cookie", cookie)));
                    assert!(headers.contains(&("Origin", "https://www.trae.cn")));
                    assert!(headers.contains(&("Referer", "https://www.trae.cn/")));
                    if calls == 1 {
                        assert_eq!(route, TRAE_TOKEN_ROUTE);
                        assert!(matches!(method, http::Method::PostJson(b"{}")));
                        assert!(!headers.iter().any(|(key, _)| *key == "Authorization"));
                        return Ok(serde_json::to_vec(&fixture["exchange"]).unwrap());
                    }
                    assert_eq!(calls, 2);
                    assert_eq!(route, TRAE_SUMMARY_ROUTE);
                    assert!(
                        headers.contains(&("Authorization", "Cloud-IDE-JWT fixture-trae-token"))
                    );
                    assert!(matches!(
                        method,
                        http::Method::PostJson(br#"{"require_usage":true,"full_data":true}"#)
                    ));
                    Ok(serde_json::to_vec(&fixture[scenario]).unwrap())
                },
            )
            .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(result.rows.len(), 1);
        let row = &result.rows[0];
        assert_eq!(row.resets_at, None);
        assert_eq!(row.detail.as_deref(), Some(expected));
        match scenario {
            "current" => expected_meters(&result.rows, &[15.54120253164557]),
            "overage" => assert_eq!(row.amount, Amount::Used(100.0)),
            "zero" => assert_eq!(row.amount, Amount::QuotaUnits("0".into())),
            _ => unreachable!(),
        }
    }
}

#[test]
fn trae_shows_structured_credits_for_an_exhausted_balance() {
    let input = serde_json::json!({"user_entitlement_pack_list": [
        {"entitlement_base_info": {"quota": {"credits_limit": 200}}, "usage": {"credits_amount": 175}},
        {"entitlement_base_info": {"quota": {"credits_limit": 60}}, "usage": {"credits_amount": 110}},
        {"entitlement_base_info": {"quota": {"enabled": true}}, "usage": {}}
    ]});
    let rows = parsers::trae(&input).unwrap();
    let credits = rows[0].credits.unwrap();
    assert_eq!(
        (credits.used, credits.limit, credits.left),
        (285.0, 260.0, 0.0)
    );
    assert!(matches!(rows[0].amount, Amount::Used(100.0)));
    assert_eq!(rows[0].detail.as_deref(), Some("285 of 260 credits used"));
}

#[test]
fn trae_browser_honors_rejected_sessions_and_cancellation_between_calls() {
    let cookie = "sessionid=fixture-session";
    for (payload, error) in [
        (json!({"code":1001}), Error::Unauthorized),
        (
            json!({"Result":{"Token":"fixture\r\nheader"}}),
            Error::Invalid,
        ),
        (json!({"Result":{}}), Error::Invalid),
    ] {
        assert_eq!(
            Provider::TraeBrowser.check_with(
                cookie,
                "",
                &AtomicBool::new(false),
                |_, route, _, _| {
                    assert_eq!(route, TRAE_TOKEN_ROUTE);
                    Ok(serde_json::to_vec(&payload).unwrap())
                }
            ),
            Err(error)
        );
    }
    let cancelled = AtomicBool::new(false);
    assert_eq!(
        Provider::TraeBrowser.check_with(cookie, "", &cancelled, |_, route, _, _| {
            assert_eq!(route, TRAE_TOKEN_ROUTE);
            cancelled.store(true, Ordering::Relaxed);
            Ok(br#"{"Result":{"Token":"fixture-trae-token"}}"#.to_vec())
        }),
        Err(Error::Unavailable)
    );
    assert_eq!(
        Provider::TraeBrowser.check_with(cookie, "", &AtomicBool::new(false), |_, route, _, _| {
            if route == TRAE_TOKEN_ROUTE {
                return Ok(br#"{"Result":{"Token":"fixture-trae-token"}}"#.to_vec());
            }
            Err(http::Error::Status(429))
        }),
        Err(Error::Throttled)
    );
    assert_eq!(
        parsers::trae_browser(
            &json!({"is_credits_billing":true,"usage_summary":{"total_amount":10,"consumed_amount":"2"}})
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        parsers::trae_browser(
            &json!({"is_credits_billing":false,"usage_summary":{"total_amount":10,"consumed_amount":2}})
        ),
        Err(Error::Unavailable)
    );
}

#[test]
fn qoder_checks_only_the_copied_usage_url_and_uses_its_quota() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/qoder_quota_fixtures.json"
    ))
    .unwrap();
    let token = "Cookie: qoderuid=fixture-account; sample_session=fixture";
    for host in ["qoder.com", "qoder.com.cn"] {
        for (sample, route, label, used, reset) in [
            (
                "personal",
                QODER_CREDITS_ROUTE,
                "Credits",
                25.0,
                "2027-01-01T00:00:00Z",
            ),
            (
                "team",
                QODER_TEAM_ROUTE,
                "Team credits",
                20.0,
                "2027-01-04T00:00:00Z",
            ),
        ] {
            let origin = format!("https://{host}");
            let url = format!("{origin}{route}");
            let mut requests = 0;
            let report = Provider::Qoder
                .check_with(
                    token,
                    &url,
                    &AtomicBool::new(false),
                    |sent_host, sent_route, method, headers| {
                        requests += 1;
                        assert_eq!((sent_host, sent_route), (host, route));
                        assert!(matches!(method, http::Method::Get));
                        assert!(headers.contains(&("Origin", origin.as_str())));
                        assert!(headers.contains(&(
                            "Cookie",
                            "qoderuid=fixture-account; sample_session=fixture"
                        )));
                        Ok(serde_json::to_vec(&fixture[sample]).unwrap())
                    },
                )
                .unwrap();
            assert_eq!(requests, 1);
            assert_eq!(report.rows.len(), 1);
            let row = &report.rows[0];
            assert_eq!(row.label, label);
            assert_eq!(row.amount, Amount::Used(used));
            assert_eq!(row.resets_at, Some(reset.parse().unwrap()));
            let expected_remaining = if sample == "team" {
                "40 remaining"
            } else {
                "75 remaining"
            };
            assert!(row.detail.as_deref().unwrap().ends_with(expected_remaining));
        }
    }

    assert!(
        parsers::qoder_credits(&fixture["zero"], false)
            .unwrap()
            .is_empty()
    );
    let overage = parsers::qoder_credits(&fixture["overage"], false).unwrap();
    assert_eq!(overage[0].amount, Amount::Used(100.0));
    assert_eq!(
        overage[0].detail.as_deref(),
        Some("22.5 of 20 credits used · 0 remaining")
    );
    assert_eq!(
        parsers::qoder_credits(&fixture["overage"], true),
        Err(Error::Invalid)
    );
    assert_eq!(
        parsers::qoder_credits(&fixture["team"], false),
        Err(Error::Invalid)
    );
}

#[test]
fn qoder_names_only_accounts_identified_by_the_quota_response() {
    let fixtures: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/qoder_quota_fixtures.json"
    ))
    .unwrap();
    let replay = |host: &str, route: &str, cookie: &str, body: &Value| {
        Provider::Qoder.check_with(
            cookie,
            &format!("https://{host}{route}"),
            &AtomicBool::new(false),
            |_, _, _, _| Ok(serde_json::to_vec(body).unwrap()),
        )
    };
    let mut personal = fixtures["personal"].clone();
    personal["userId"] = json!(" user-1 ");
    let mut team = fixtures["team"].clone();
    team["data"]["user_id"] = json!("user-1");

    for (host, digest) in [
        (
            "qoder.com",
            "sha256:65a10997bd922c39c4d7013d896e09ab181eacb35a1f781f106e533df1ecb65f",
        ),
        (
            "qoder.com.cn",
            "sha256:8665aa2e24f94f195fca379093eabedca41daecb1df63b25cc188d73d1bc62fd",
        ),
    ] {
        for (route, body) in [(QODER_CREDITS_ROUTE, &personal), (QODER_TEAM_ROUTE, &team)] {
            for cookie in ["session=fixture-original", "session=fixture-rotated"] {
                let report = replay(host, route, cookie, body).unwrap();
                let account = report.rows[0].account.as_ref().unwrap();
                assert_eq!(account.provider, AccountProvider::Qoder);
                assert_eq!(account.key, digest);
            }
        }
    }

    for (camel, snake) in [
        (Value::Null, Value::Null),
        (json!("unknown"), Value::Null),
        (json!("user-1"), json!("other-user")),
        (json!("user-1"), json!({})),
        (json!(9_007_199_254_740_992_u64), Value::Null),
    ] {
        personal["userId"] = camel;
        personal["user_id"] = snake;
        let report = replay(
            "qoder.com",
            QODER_CREDITS_ROUTE,
            "qoderuid=fixture",
            &personal,
        )
        .unwrap();
        assert_eq!(report.rows[0].amount, Amount::Used(25.0));
        assert!(report.rows[0].account.is_none());
    }
    personal["userId"] = json!(1234);
    personal["user_id"] = json!("1234");
    let report = replay(
        "qoder.com",
        QODER_CREDITS_ROUTE,
        "session=fixture",
        &personal,
    )
    .unwrap();
    assert!(report.rows[0].account.is_some());
    assert_eq!(
        replay(
            "qoder.com",
            QODER_CREDITS_ROUTE,
            "session=fixture",
            &json!({"userId":"user-1"})
        ),
        Err(Error::Invalid)
    );
}

#[test]
fn qoder_rejects_unbound_urls_and_unsafe_cookie_input_before_sending() {
    let valid = format!("https://qoder.com{QODER_CREDITS_ROUTE}");
    let long = format!(
        "session=fixture; extra={}; Domain=other.invalid",
        "x".repeat(super::super::MAX_KEY_LENGTH)
    );
    let alternative = [
        format!("http://qoder.com{QODER_CREDITS_ROUTE}"),
        format!("https://qoder.com.invalid{QODER_CREDITS_ROUTE}"),
        format!("https://qoder.com:443{QODER_CREDITS_ROUTE}"),
        format!("https://qoder.com@qoder.com.cn{QODER_CREDITS_ROUTE}"),
        format!("{valid}?different=true"),
        format!("{valid}#"),
        "https://qoder.com/account/usage".to_owned(),
    ];
    for url in &alternative {
        assert!(!Provider::Qoder.configured("session=fixture", url));
        assert_eq!(
            Provider::Qoder.check_with(
                "session=fixture",
                url,
                &AtomicBool::new(false),
                |_, _, _, _| { panic!("an unbound Qoder host or path was used") }
            ),
            Err(Error::Invalid)
        );
    }
    for token in [
        "Set-Cookie: session=fixture; Domain=qoder.com",
        "Cookie: session=fixture; domain=qoder.com",
        "Cookie: session=fixture; Path=/",
        "Cookie: session=fixture; session=other",
        "Cookie: session=fixture\r\nCookie: other=fixture",
        "Cookie: session=",
        &long,
    ] {
        assert!(!Provider::Qoder.configured(token, &valid));
        assert_eq!(
            Provider::Qoder.check_with(token, &valid, &AtomicBool::new(false), |_, _, _, _| {
                panic!("invalid Qoder cookies were forwarded")
            }),
            Err(Error::Unauthorized)
        );
    }
    let mut requests = 0;
    assert_eq!(
        Provider::Qoder.check_with(
            "session=fixture",
            &valid,
            &AtomicBool::new(false),
            |_, _, _, _| {
                requests += 1;
                Err(http::Error::Status(302))
            }
        ),
        Err(Error::Redirected)
    );
    assert_eq!(requests, 1);
}

#[test]
fn grok_build_uses_a_scoped_bearer_and_keeps_prepaid_credits_separate() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/grok_quota_fixtures.json"
    ))
    .unwrap();
    for (name, quota, prepaid) in [
        (
            "unified",
            Some(("Weekly", 42.5, "2027-01-11T00:00:00Z")),
            Some("12.50"),
        ),
        (
            "legacy",
            Some(("Monthly", 25.0, "2027-02-01T00:00:00Z")),
            None,
        ),
        ("prepaid_only", None, Some("0.00")),
    ] {
        let mut calls = 0;
        let report = Provider::Grok
            .check_with(
                "Authorization: Bearer fixture-grok-token",
                "fixture-user",
                &AtomicBool::new(false),
                |host, route, method, headers| {
                    calls += 1;
                    assert_eq!(host, "cli-chat-proxy.grok.com");
                    assert_eq!(route, "/v1/billing?format=credits");
                    assert!(matches!(method, http::Method::Get));
                    assert_eq!(
                        headers,
                        &[
                            ("Authorization", "Bearer fixture-grok-token"),
                            ("X-XAI-Token-Auth", "xai-grok-cli"),
                            ("x-userid", "fixture-user"),
                            ("Accept", "application/json"),
                        ]
                    );
                    Ok(serde_json::to_vec(&fixture[name]).unwrap())
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            report.rows.len(),
            usize::from(quota.is_some()) + usize::from(prepaid.is_some())
        );
        if let Some((label, used, reset)) = quota {
            assert_eq!(report.rows[0].label, label);
            assert_eq!(report.rows[0].amount, Amount::Used(used));
            assert_eq!(report.rows[0].resets_at, Some(reset.parse().unwrap()));
        }
        if let Some(total) = prepaid {
            let row = report.rows.last().unwrap();
            assert_eq!(row.label, "Prepaid credits");
            assert_eq!(
                row.amount,
                Amount::Balance {
                    currency: "USD".into(),
                    total: total.into()
                }
            );
        }
    }
}

#[test]
fn grok_build_rejects_an_api_key_and_an_unusable_account_scope() {
    for (token, account) in [
        ("Bearer xai-fixture", "fixture-user"),
        ("Cookie: session=fixture", "fixture-user"),
        ("fixture-token", ""),
        ("fixture-token", "unknown"),
        ("fixture-token", "wrong\r\nheader"),
    ] {
        assert!(!Provider::Grok.configured(token, account));
        assert!(
            Provider::Grok
                .check_with(
                    token,
                    account,
                    &AtomicBool::new(false),
                    |_, _, _, _| panic!("a rejected Grok input reached the transport"),
                )
                .is_err()
        );
    }
    let wrong = json!({"config":{"userId":"fixture-other","creditUsagePercent":42.5}});
    assert_eq!(
        parsers::grok_credits(&wrong, "fixture-user"),
        Err(Error::Invalid)
    );
    let spent =
        json!({"config":{"creditUsagePercent":101.0,"monthlyLimit":{"val":100},"used":{"val":25}}});
    assert_eq!(
        parsers::grok_credits(&spent, "fixture-user").unwrap()[0].amount,
        Amount::Used(100.0)
    );
    let spending = json!({"config":{"onDemandCap":{"val":5000},"onDemandUsed":{"val":300}}});
    assert!(
        parsers::grok_credits(&spending, "fixture-user")
            .unwrap()
            .is_empty()
    );
    let unknown_amounts = json!({
        "config":{
            "monthlyLimit":{"val":2000},
            "used":{"amount":500},
            "prepaidBalance":{"amount":1250}
        }
    });
    assert!(
        parsers::grok_credits(&unknown_amounts, "fixture-user")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_header_with_a_session_is_written_once_into_a_wiped_copy() {
    let long = "s".repeat(90);
    let signed = format!("{long}.{long}==");
    let token = format!("{long}.{long}.{long}");
    for (source, raw, header) in [
        (
            Provider::Zed,
            format!("a=b; zed.session={long}; c15t={long}"),
            2,
        ),
        (
            Provider::Cursor,
            format!("WorkosCursorSessionToken={long}"),
            1,
        ),
        (Provider::Grok, format!("Authorization: Bearer {long}"), 0),
        (
            Provider::MimoConsole,
            format!("userId={long}; {MIMO_SESSION}={long}"),
            2,
        ),
        (
            Provider::OpenCodeConsole,
            format!("__Host-console_session={long}"),
            1,
        ),
        (
            Provider::Hark,
            format!("__Secure-hark.session_token={signed}"),
            3,
        ),
        (Provider::Manus, format!("session_id={token}"), 0),
        (Provider::Kimi, format!("a=b; kimi-auth={token}"), 0),
        (Provider::DeepSeek, format!("Bearer {long}"), 0),
        (Provider::Notion, format!("token_v2={long}"), 1),
        (Provider::Qoder, format!("one={long}; two={long}"), 2),
        (Provider::Ollama, format!("other={long}; session={long}"), 1),
        (
            Provider::StepFun,
            format!("Oasis-Webid={long}; Oasis-Token={long}"),
            2,
        ),
        (Provider::Trae, token.clone(), 0),
        (Provider::WorkBuddyCn, long.clone(), 0),
    ] {
        let session = session(source, &raw).unwrap();
        // The type wipes it, and the exact size shows that it never moved while it grew.
        let written: &Zeroizing<String> = &session.header;
        assert_eq!(written.capacity(), written.len(), "{source:?}");
        assert_eq!(written.matches('=').count(), header, "{source:?}");
        assert!(written.contains(&long));
    }
}

#[test]
fn grok_build_reads_fractions_text_and_the_older_names() {
    let [start, end] = ["2027-01-01T00:00:00Z", "2027-01-08T00:00:00Z"];
    for (body, label, used) in [
        (
            json!({"config":{"monthlyLimit":{"val":2000},"used":{"val":500.5}}}),
            "Monthly",
            25.025,
        ),
        (
            json!({"config":{"monthlyLimit":"2000","used":-1}}),
            "Monthly",
            0.0,
        ),
        (
            json!({"config":{"monthlyLimit":200,"usage":{"includedUsed":50.0},
                "billingCycle":{"billingPeriodStart":start,"billingPeriodEnd":end}}}),
            "Weekly",
            25.0,
        ),
        (
            json!({"credit_usage_percent":"42.5","current_period":{"start":start,"end":end}}),
            "Weekly",
            42.5,
        ),
        (
            json!({"config":{"creditUsagePercent":"?","monthlyLimit":10,"totalUsed":5}}),
            "Monthly",
            50.0,
        ),
    ] {
        let rows = parsers::grok_credits(&body, "fixture-user").unwrap();
        assert_eq!(rows[0].label, label, "{body}");
        expected_meters(&rows, &[used]);
    }
    let prepaid = json!({"config":{"prepaidBalance":{"val":1250.5}}});
    let rows = parsers::grok_credits(&prepaid, "fixture-user").unwrap();
    assert_eq!(rows, [readings::usd("Prepaid credits", 12.505)]);
    assert_eq!(
        parsers::grok_credits(&json!({}), "fixture-user"),
        Err(Error::Unavailable)
    );
}

#[test]
fn devin_checks_only_the_selected_organization_and_preserves_allowances() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/devin_quota_fixtures.json"
    ))
    .unwrap();
    for (name, usage, balance) in [
        ("current", &[12.0, 42.0][..], Some("12.34")),
        ("nested", &[75.0], Some("70.87")),
        ("unallocated", &[], Some("0.00")),
        ("boundary", &[1.0, 100.0], None),
        ("legacy_counts", &[25.0, 75.0], None),
    ] {
        let mut calls = 0;
        let result = Provider::Devin
            .check_with(
                "Authorization: Bearer fixture-devin-bearer",
                "org_fixtureA",
                &AtomicBool::new(false),
                |host, route, method, headers| {
                    calls += 1;
                    assert_eq!(host, "app.devin.ai");
                    if calls == 2 {
                        assert_eq!(route, "/api/billing/subscription");
                        return Ok(br#"{"plan":{"slug":"pro_trial"}}"#.to_vec());
                    }
                    assert_eq!(route, "/api/org_fixtureA/billing/quota/usage");
                    assert!(matches!(method, http::Method::Get));
                    assert_eq!(
                        headers,
                        &[
                            ("Authorization", "Bearer fixture-devin-bearer"),
                            ("x-cog-org-id", "org_fixtureA"),
                            ("Accept", "application/json"),
                        ]
                    );
                    Ok(serde_json::to_vec(&fixture[name]).unwrap())
                },
            )
            .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(result.plan.as_deref(), Some("Pro Trial"));
        assert_eq!(
            result.rows.len(),
            usage.len() + usize::from(balance.is_some())
        );
        expected_meters(&result.rows, usage);
        if let Some(total) = balance {
            let row = result.rows.last().unwrap();
            assert_eq!(row.label, "Extra usage balance");
            assert_eq!(
                row.amount,
                Amount::Balance {
                    currency: "USD".into(),
                    total: total.into()
                }
            );
        }
        if matches!(name, "current" | "nested") {
            let weekly = &result.rows[usage.len() - 1];
            assert_eq!(weekly.label, "Weekly");
            assert_eq!(
                weekly.resets_at,
                Some("2027-01-04T00:00:00Z".parse().unwrap())
            );
        }
        if name == "current" {
            assert_eq!(
                result.rows[0].resets_at,
                Some("2027-01-01T00:00:00Z".parse().unwrap())
            );
        }
    }
}

#[test]
fn devin_rejects_wrong_credentials_scopes_and_quota_shapes() {
    for (token, scope) in [
        ("Cookie: session=fixture", "org_fixtureA"),
        ("Bearer cog_fixture", "org_fixtureA"),
        ("fixture", "org_fixtureA/other"),
        ("fixture", "org_fixtureA%2fother"),
        ("fixture", "https://example.test/org/fixture"),
        ("fixture", "https://app.devin.ai/settings"),
        ("fixture", "org_"),
    ] {
        assert!(!Provider::Devin.configured(token, scope));
        assert!(
            Provider::Devin
                .check_with(token, scope, &AtomicBool::new(false), |_, _, _, _| {
                    panic!("invalid Devin input reached the transport")
                })
                .is_err()
        );
    }
    assert!(!Provider::Devin.configured("fixture", &format!("org_{}", "a".repeat(125))));
    assert!(Provider::Devin.configured("Bearer fixture", "org-fixtureA"));
    for body in [
        json!({"organization_id":"org_fixtureOther","weekly_percentage":20}),
        json!({"quota_usage":{"org_id":"org_fixtureOther","weekly_quota":{"used_percent":25}}}),
        json!({"daily_limit":{"org_id":"org_fixtureOther","used":25,"limit":100}}),
        json!({"hide_weekly_quota":"false","weekly_percentage":20}),
        json!({"daily_percentage":-1}),
    ] {
        assert_eq!(
            parsers::devin(&body, Some("org_fixtureA")),
            Err(Error::Invalid)
        );
    }
    assert!(
        parsers::devin(&json!({"daily_limit":40}), Some("org_fixtureA"))
            .unwrap()
            .is_empty()
    );
    let spent = json!({"daily_percentage":100.4,"weekly_percentage":25});
    expected_meters(
        &parsers::devin(&spent, Some("org_fixtureA")).unwrap(),
        &[100.0, 25.0],
    );
}

#[test]
fn manual_sessions_route_only_the_requested_credentials_to_their_fixed_hosts() {
    let fixture = fixtures();
    for (provider, input, host, route, sample, expected_header, expected, post) in [
        (
            Provider::Hark,
            "Cookie: noise=unused; __Secure-hark.session_token=abcdefghijklmnop.abcdefghijklmnop",
            "hark.com",
            "/api/billing/summary",
            "hark",
            (
                "Cookie",
                "__Secure-hark.session_token=abcdefghijklmnop.abcdefghijklmnop",
            ),
            &[25.0, 20.0, 20.0][..],
            false,
        ),
        (
            Provider::Manus,
            "session_id=header.payload.signature",
            "api.manus.im",
            "/user.v1.UserService/GetAvailableCredits",
            "manus",
            ("Authorization", "Bearer header.payload.signature"),
            &[70.0, 40.0],
            true,
        ),
        (
            Provider::Trae,
            "header.payload.signature",
            "api.trae.cn",
            "/trae/api/v2/pay/ide_user_ent_usage",
            "trae",
            ("Authorization", "Cloud-IDE-JWT header.payload.signature"),
            &[15.0],
            true,
        ),
        (
            Provider::StepFun,
            "Oasis-Webid=fixture-device; analytics=other; Oasis-Token=fixture_token",
            "platform.stepfun.com",
            "/api/step.openapi.devcenter.Dashboard/QueryStepPlanRateLimit",
            "stepfun",
            (
                "Cookie",
                "Oasis-Token=fixture_token; Oasis-Webid=fixture-device",
            ),
            &[25.0, 50.0],
            true,
        ),
    ] {
        let result = provider
            .check_with(
                input,
                "",
                &AtomicBool::new(false),
                |sent_host, sent_route, method, headers| {
                    assert_eq!((sent_host, sent_route), (host, route));
                    assert!(headers.contains(&expected_header));
                    if post {
                        assert!(matches!(method, http::Method::PostJson(b"{}")));
                    } else {
                        assert!(matches!(method, http::Method::Get));
                    }
                    Ok(serde_json::to_vec(&fixture[sample]).unwrap())
                },
            )
            .unwrap();
        expected_meters(&result.rows, expected);
    }
    expected_meters(
        &parsers::stepfun(&fixture["stepfun_credits"]).unwrap(),
        &[25.0],
    );
}

#[test]
fn stepfun_renews_the_first_half_of_its_session() {
    let old = "Other=1; Oasis-Webid=fixture-device; Oasis-Token=first...second";
    let renew = |answer: Value| {
        renew_stepfun(old, |host, route, method, headers| {
            assert_eq!(host, "platform.stepfun.com");
            assert!(route.ends_with("PassportService/RefreshToken"));
            assert!(matches!(method, http::Method::PostJson(b"{}")));
            let sent = "Oasis-Token=first...second; Oasis-Webid=fixture-device";
            assert!(headers.contains(&("Cookie", sent)));
            Ok(serde_json::to_vec(&answer).unwrap())
        })
    };
    let next = |token: &str| Ok(format!("Oasis-Token={token}; Oasis-Webid=fixture-device"));
    let access = json!({"raw": "third"});
    assert_eq!(
        renew(json!({"accessToken": access, "refreshToken": {"raw": "fourth"}})),
        next("third...fourth")
    );
    assert_eq!(
        renew(json!({"accessToken": access})),
        next("third...second")
    );
    for broken in [json!({}), json!({"accessToken": {"raw": "a;b"}})] {
        assert_eq!(renew(broken), Err(Error::Unavailable));
    }
    for (message, error) in [
        ("Token expired", Error::Unauthorized),
        ("busy", Error::Unavailable),
    ] {
        let answer = json!({"status": 0, "message": message});
        assert_eq!(parsers::stepfun(&answer).err(), Some(error));
    }
}

#[test]
fn command_code_labels_only_verified_user_ids() {
    let samples: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/dashboard_quota_fixtures.json"
    ))
    .unwrap();
    let credits = serde_json::to_vec(&samples["commandcode"]).unwrap();
    let check = |cookie: &str, body: Value| {
        let metadata = serde_json::to_vec(&body).unwrap();
        let reading = Provider::CommandCode
            .check_with(
                cookie,
                "",
                &AtomicBool::new(false),
                |host, route, method, headers| {
                    assert_eq!(host, "api.commandcode.ai");
                    assert!(matches!(method, http::Method::Get));
                    assert!(headers.contains(&("Cookie", cookie)));
                    Ok(match route {
                        COMMAND_CODE_CREDITS => credits.clone(),
                        COMMAND_CODE_SUBSCRIPTION => metadata.clone(),
                        _ => panic!("Unexpected Command Code route"),
                    })
                },
            )
            .unwrap();
        expected_meters(&reading.rows, &[25.0, 35.0]);
        assert_eq!(reading.rows.len(), 4);
        let account = reading.rows[0].account.clone();
        assert!(reading.rows.iter().all(|row| row.account == account));
        account
    };
    let original = "commandcode_prod_.session_token=fixture-first";
    let rotated = "commandcode_prod_.session_token=fixture-replaced";
    let reading = |data| json!({"success": true, "data": data});
    let first = check(
        original,
        reading(json!({
            "planId": "sample-plan-a", "id": "sample-subscription-first",
            "userId": "fixture-user-a", "metadata": {"commandCodeUserId": "fixture-user-a"}
        })),
    );
    assert_eq!(
        first,
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::CommandCode,
            &["fixture-user-a"]
        ))
    );
    assert_eq!(
        first,
        check(
            rotated,
            reading(json!({
                "planId": null, "plan_id": "sample-plan-b", "id": "sample-subscription-next", "user_id": "fixture-user-a"
            }))
        )
    );
    let second = check(
        rotated,
        reading(json!({
            "planId": "sample-plan-a", "metadata": {"commandCodeUserId": "fixture-user-b"}
        })),
    );
    assert!(second.is_some() && first != second);

    for data in [
        json!({"planId": "sample-plan-a", "id": "sample-subscription-first"}),
        json!({"userId": "fixture-user-a"}),
        json!({"planId": "sample-plan-a", "userId": "", "user_id": "fixture-user-a"}),
        json!({"planId": "sample-plan-a", "userId": "fixture-user-a", "user_id": "fixture-user-b"}),
        json!({"planId": "sample-plan-a", "userId": "unknown"}),
        json!({"planId": "sample-plan-a", "userId": "fixture-first"}),
        Value::Null,
    ] {
        assert!(check(original, reading(data)).is_none());
    }
    assert!(
        check(
            original,
            json!({
                "success": false, "data": {"planId": "sample-plan-a", "userId": "fixture-user-a"}
            })
        )
        .is_none()
    );

    for error in [http::Error::Status(401), http::Error::Transport] {
        let mut attempts = 0;
        let result = Provider::CommandCode.check_with(
            original,
            "",
            &AtomicBool::new(false),
            |_, route, _, _| {
                attempts += 1;
                assert_eq!(route, COMMAND_CODE_CREDITS);
                Err(error)
            },
        );
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }
}

#[test]
fn dashboard_quota_checks_filter_cookies_and_preserve_units() {
    let samples: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/dashboard_quota_fixtures.json"
    ))
    .unwrap();
    for (provider, name, input, forwarded, host, route, percentages) in [
        (
            Provider::Zed,
            "zed",
            "zed.session=fixture-zed; other=discard",
            "zed.session=fixture-zed",
            "cloud.zed.dev",
            "/frontend/billing/usage",
            &[25.0, 12.0][..],
        ),
        (
            Provider::CommandCode,
            "commandcode",
            "__Secure-commandcode_prod_.session_token=fixture-command; commandcode_prod_.session_data=fixture-data; better-auth.session_token=discard; commandcode_prod_.two_factor=discard",
            "__Secure-commandcode_prod_.session_token=fixture-command; commandcode_prod_.session_data=fixture-data",
            "api.commandcode.ai",
            "/internal/billing/credits",
            &[25.0, 35.0],
        ),
        (
            Provider::MistralVibe,
            "mistral",
            "ory_session_fixture=fixture-vibe; other=discard; csrftoken=fixture-csrf",
            "ory_session_fixture=fixture-vibe; csrftoken=fixture-csrf",
            "console.mistral.ai",
            VIBE_USAGE,
            &[42.5],
        ),
    ] {
        let mut requests = 0;
        let snapshot = provider
            .check_with(
                input,
                "",
                &AtomicBool::new(false),
                |actual_host, actual_route, method, headers| {
                    requests += 1;
                    assert_eq!(actual_host, host);
                    assert!(matches!(method, http::Method::Get));
                    assert!(headers.contains(&("Cookie", forwarded)));
                    if provider == Provider::CommandCode && requests == 2 {
                        assert_eq!(actual_route, COMMAND_CODE_SUBSCRIPTION);
                        return Err(http::Error::Transport);
                    }
                    assert_eq!(actual_route, route);
                    if provider == Provider::MistralVibe {
                        assert!(headers.contains(&("X-CSRFTOKEN", "fixture-csrf")));
                    }
                    Ok(serde_json::to_vec(&samples[name]).unwrap())
                },
            )
            .unwrap();
        assert_eq!(
            requests,
            if provider == Provider::CommandCode {
                2
            } else {
                1
            }
        );
        expected_meters(&snapshot.rows, percentages);
        match provider {
            Provider::Zed => {
                assert_eq!(
                    snapshot.rows[0].detail.as_deref(),
                    Some("$3.75 of $15.00 used")
                );
                assert!(snapshot.rows.iter().all(|row| row.resets_at.is_none()));
            }
            Provider::CommandCode => {
                assert_eq!(
                    snapshot.rows[0].resets_at,
                    Some("2027-01-01T04:00:00Z".parse().unwrap())
                );
                assert_eq!(
                    snapshot.rows[1].resets_at,
                    Some("2027-01-04T00:00:00Z".parse().unwrap())
                );
                for (row, expected) in snapshot.rows[2..].iter().zip(["4.125", "12.34"]) {
                    assert_eq!(
                        row.amount,
                        Amount::Balance {
                            currency: "USD".into(),
                            total: expected.into()
                        }
                    );
                }
                assert_eq!(snapshot.rows.len(), 4);
                assert!(snapshot.rows.iter().all(|row| row.account.is_none()));
            }
            Provider::MistralVibe => {
                assert_eq!(
                    snapshot.rows[0].resets_at,
                    Some("2027-01-01T04:00:00Z".parse().unwrap())
                );
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(
        parsers::zed(&samples["zed_unlimited"]).unwrap()[0].amount,
        Amount::Unlimited
    );
}

#[test]
fn dashboard_checks_do_not_forward_missing_or_unrelated_sessions() {
    for (provider, cookie) in [
        (Provider::Zed, "session=not-a-zed-cookie"),
        (
            Provider::CommandCode,
            "better-auth.session_token=not-a-command-code-cookie",
        ),
        (Provider::MistralVibe, "ory_session_fixture=fixture-vibe"),
        (Provider::MistralVibe, "csrftoken=fixture-csrf"),
        (Provider::Zed, "zed.session=fixture\r\nHost: wrong.example"),
    ] {
        assert_eq!(
            provider.check_with(cookie, "", &AtomicBool::new(false), |_, _, _, _| panic!(
                "must not send request"
            )),
            Err(Error::Unauthorized)
        );
    }
    assert!(
        parsers::zed(&json!({"current_usage":{"edit_predictions":{"used":12}}}))
            .unwrap()
            .is_empty()
    );
    let windows = json!({"fiveHour":{"used":-1,"cap":"3"},"weekly":{"cap":100}});
    let no_used =
        parsers::command_code(&json!({"credits":{"monthlyCredits":3,"windowLimits":windows}}))
            .unwrap();
    assert_eq!(no_used.len(), 3);
    assert_eq!(no_used[0].amount, Amount::Used(0.0));
    assert_eq!(no_used[1].amount, Amount::Used(0.0));
    assert!(matches!(no_used[2].amount, Amount::Balance { .. }));
    assert_eq!(
        parsers::mistral_vibe(&json!([{"error":{"json":{"data":{"httpStatus":401}}}}])),
        Err(Error::Unauthorized)
    );
}

fn workbuddy_fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../../benchmarks/workbuddy_quota_fixture.json"
    ))
    .unwrap()
}

#[test]
fn sums_of_fractions_are_written_with_two_decimals() {
    let sum = 0.1 + 0.2;
    let detail = |rows: Result<Vec<Reading>, Error>| rows.unwrap()[0].detail.clone().unwrap();
    let weekly = json!({"weekly":{"used":sum,"cap":600}});
    let body = json!({"credits":{"monthlyCredits":3,"windowLimits":weekly}});
    assert_eq!(detail(parsers::command_code(&body)), "0.3 of 600 USD used");
    let body = json!({"totalQuota":{"quotaSummary":{"usedValue":sum,"limitValue":1}}});
    assert_eq!(
        detail(parsers::qoder_credits(&body, false)),
        "0.3 of 1 credits used · 0.7 remaining"
    );
    let usage = json!({"total_amount":1,"consumed_amount":sum});
    let body = json!({"is_credits_billing":true,"usage_summary":usage});
    assert_eq!(
        detail(parsers::trae_browser(&body)),
        "0.3 of 1 credits used · 0.7 remaining"
    );
    let packages = [0.1, 0.2]
        .map(|size| json!({"CycleCapacitySizePrecise":size,"CycleCapacityRemainPrecise":0}));
    let body = json!({"data":{"Accounts":packages}});
    assert_eq!(
        detail(parsers::workbuddy(&body, 100, false, Utc::now())),
        "0.3 of 0.3 credits used · 0 remaining"
    );
}

#[test]
fn workbuddy_personal_queries_only_the_selected_host() {
    let fixture = workbuddy_fixture();
    for (provider, host, route) in [
        (
            Provider::WorkBuddyCn,
            "copilot.tencent.com",
            "/v2/billing/meter/get-user-resource",
        ),
        (
            Provider::WorkBuddyInternational,
            "www.workbuddy.ai",
            "/billing/meter/get-user-resource",
        ),
    ] {
        let mut calls = 0;
        let snapshot = provider
            .check_with(
                "workbuddy-fixture-token",
                "",
                &AtomicBool::new(false),
                |sent_host, sent_route, method, headers| {
                    calls += 1;
                    assert_eq!((sent_host, sent_route), (host, route));
                    assert_eq!(
                        headers,
                        [
                            ("Authorization", "Bearer workbuddy-fixture-token"),
                            ("Accept", "application/json")
                        ]
                    );
                    let http::Method::PostJson(payload) = method else {
                        panic!("expected usage request")
                    };
                    let body: Value = serde_json::from_slice(payload).unwrap();
                    assert_eq!(body["PageNumber"], 1);
                    assert_eq!(body["PageSize"], 100);
                    assert_eq!(body["ProductCode"], "p_tcaca");
                    assert_eq!(body["Status"], json!([0, 3]));
                    let parse = |key: &str| {
                        chrono::NaiveDateTime::parse_from_str(
                            body[key].as_str().unwrap(),
                            "%Y-%m-%d %H:%M:%S",
                        )
                        .unwrap()
                    };
                    let delta = parse("PackageEndTimeRangeEnd") - parse("PackageEndTimeRangeBegin");
                    assert!((delta.num_hours() - 101 * 365 * 24).abs() <= 2);
                    Ok(serde_json::to_vec(&fixture).unwrap())
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        expected_meters(&snapshot.rows, &[40.0]);
        assert_eq!(snapshot.rows[0].resets_at, None);
        assert_eq!(
            snapshot.rows[0].detail.as_deref(),
            Some("60 of 150 credits used · 90 remaining")
        );
    }
}

#[test]
fn workbuddy_labels_follow_confirmed_personal_accounts() {
    let body = workbuddy_fixture();
    let check = |provider: Provider, token: &str, body: &Value| {
        provider
            .check_with(token, "", &AtomicBool::new(false), |_, _, _, _| {
                Ok(serde_json::to_vec(body).unwrap())
            })
            .unwrap()
            .rows
            .remove(0)
    };

    let cn = check(Provider::WorkBuddyCn, "fixture-token", &body).account;
    let ai = check(Provider::WorkBuddyInternational, "fixture-token", &body).account;
    assert_eq!(
        cn,
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::WorkBuddy,
            &["account:fixture-user"]
        ))
    );
    assert_eq!(
        ai,
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::WorkBuddy,
            &["ai:account:fixture-user"]
        ))
    );
    assert_ne!(cn, ai);
    assert_eq!(
        cn,
        check(Provider::WorkBuddyCn, "rotated-token", &body).account
    );

    let mut expired_first = body.clone();
    let packages = expired_first["data"]["Accounts"].as_array_mut().unwrap();
    packages.rotate_right(1);
    assert_eq!(
        cn,
        check(Provider::WorkBuddyCn, "fixture-token", &expired_first).account
    );
    expired_first["data"]["Accounts"][0]["UserId"] = json!("former-account");
    let ambiguous = check(Provider::WorkBuddyCn, "fixture-token", &expired_first);
    assert!(ambiguous.account.is_none());
    expected_meters(&[ambiguous], &[40.0]);

    let mut conflicting_alias = body.clone();
    conflicting_alias["data"]["Accounts"][0]["userId"] = json!("different-from-UserId");
    assert!(
        check(Provider::WorkBuddyCn, "fixture-token", &conflicting_alias)
            .account
            .is_none()
    );

    let mut unverified = body;
    for package in unverified["data"]["Accounts"].as_array_mut().unwrap() {
        package.as_object_mut().unwrap().remove("UserId");
        package.as_object_mut().unwrap().remove("userId");
    }
    let reading = check(Provider::WorkBuddyCn, "fixture-token", &unverified);
    assert!(reading.account.is_none());
    expected_meters(&[reading], &[40.0]);
    unverified["data"]["Accounts"][0]["UserId"] = json!(9007199254740992_u64);
    assert!(
        check(Provider::WorkBuddyCn, "fixture-token", &unverified)
            .account
            .is_none()
    );
}

#[test]
fn workbuddy_rejects_incomplete_or_unreliable_totals() {
    let now = Utc::now();
    for credential in ["zed.session=fixture", "==="] {
        let result = Provider::WorkBuddyCn.check_with(
            credential,
            "",
            &AtomicBool::new(false),
            |_, _, _, _| panic!("must not forward a cookie or padding without a token"),
        );
        assert_eq!(result, Err(Error::Unauthorized));
    }
    let mut mixed = workbuddy_fixture();
    mixed["data"]["Accounts"][1]["userId"] = json!("fixture-other-user");
    assert_eq!(
        parsers::workbuddy(&mixed, WORKBUDDY_PAGE_SIZE, false, now),
        Err(Error::Forbidden)
    );
    let mut incomplete = workbuddy_fixture();
    incomplete["data"]["TotalCount"] = json!(4);
    assert_eq!(
        parsers::workbuddy(&incomplete, WORKBUDDY_PAGE_SIZE, false, now),
        Err(Error::Unavailable)
    );
    let nested = json!({"data":{"TotalCount":4,"HasMore":true,"Response":{"Data":workbuddy_fixture()["data"].clone()}}});
    assert_eq!(
        parsers::workbuddy(&nested, WORKBUDDY_PAGE_SIZE, false, now),
        Err(Error::Unavailable)
    );
    let huge = json!({"Status":0,"CycleCapacitySizePrecise":1e308,"CycleCapacityUsedPrecise":1e308,"CycleCapacityRemainPrecise":0});
    assert_eq!(
        parsers::workbuddy(
            &json!({"Accounts":[huge.clone(),huge]}),
            WORKBUDDY_PAGE_SIZE,
            false,
            now,
        ),
        Err(Error::Invalid)
    );
    assert_eq!(
        parsers::workbuddy(&json!({"code":429}), WORKBUDDY_PAGE_SIZE, false, now),
        Err(Error::Throttled)
    );
}

#[test]
fn workbuddy_counts_used_up_packages_until_they_expire() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-08-09T10:00:00Z").unwrap();
    let now = now.with_timezone(&Utc);
    let read = |packages: Value| {
        let body = json!({"data":{"Accounts":packages}});
        parsers::workbuddy(&body, WORKBUDDY_PAGE_SIZE, false, now)
    };
    let package = |status: u8, size: f64, left: f64, end: Value| {
        let mut row = end;
        row["Status"] = status.into();
        row["CycleCapacitySizePrecise"] = size.into();
        row["CycleCapacityRemainPrecise"] = left.into();
        row
    };
    let detail = |packages| read(packages).unwrap()[0].detail.clone().unwrap();

    // The remainder a used-up package still reports can't be spent.
    let mixed = json!([
        package(0, 100.0, 60.0, json!({})),
        package(3, 50.0, 5.0, json!({}))
    ]);
    assert_eq!(detail(mixed), "90 of 150 credits used · 60 remaining");
    let spent = read(json!([package(3, 108.0, 0.0, json!({}))])).unwrap();
    expected_meters(&spent, &[100.0]);
    let other = json!([
        package(1, 100.0, 40.0, json!({})),
        package(4, 100.0, 0.0, json!({}))
    ]);
    assert_eq!(read(other), Ok(Vec::new()));

    // Ten in the morning UTC is six in the evening in China.
    let ms = now.timestamp_millis();
    for (end, counts) in [
        (json!({"DeductionEndTime":ms - 1}), false),
        (json!({"DeductionEndTime":(ms - 1).to_string()}), false),
        (json!({"DeductionEndTime":ms}), true),
        (json!({"PackageEndTime":"2026-08-09 17:59:59"}), false),
        (json!({"PackageEndTime":"2026-08-09 18:00:00"}), true),
        (json!({"ExpiredTime":" 2026-08-09T17:59:59 "}), false),
        (json!({"ExpiredTime":"2026-08-09T18:00:00"}), true),
        (json!({"ExpiredTime":"2026-08-09 17:59:59.999"}), false),
        (json!({"ExpiredTime":"2026-08-09T09:59:59Z"}), false),
        (json!({"ExpiredTime":"2026-08-09T10:00:00.000Z"}), true),
        (json!({"ExpiredTime":"2026-08-09T04:59:59-05:00"}), false),
        (json!({"ExpiredTime":"2026-08-09T05:00:00-05:00"}), true),
        (json!({"ExpiredTime":" 2026-08-09T09:59:59Z "}), false),
        (json!({"ExpiredTime":" 2026-08-09T10:00:00Z "}), true),
        (json!({"PackageEndTime":"2026-08-08"}), false),
        (json!({"PackageEndTime":" 2026-08-09 "}), true),
        (
            json!({"PackageEndTime":"2026-08-08","CycleEndTime":ms + 1}),
            false,
        ),
        (json!({"CycleEndTime":"2026-08-09 17:59:59"}), false),
        (
            json!({"DeductionEndTime":ms + 1,"CycleEndTime":"2026-08-09 17:59:59"}),
            true,
        ),
        (
            json!({"DeductionEndTime":0,"ExpiredTime":"0000-00-00 00:00:00","CycleEndTime":ms - 1}),
            false,
        ),
        (json!({"ExpiredTime":""}), true),
    ] {
        let packages = json!([
            package(0, 100.0, 60.0, json!({})),
            package(3, 50.0, 0.0, end.clone())
        ]);
        let shown = if counts {
            "90 of 150 credits used · 60 remaining"
        } else {
            "40 of 100 credits used · 60 remaining"
        };
        assert_eq!(detail(packages), shown, "{end}");
    }

    // A size that can't be read matters only while the package counts.
    let mut broken = package(3, 50.0, 0.0, json!({"DeductionEndTime":ms}));
    broken["CycleCapacitySizePrecise"] = json!("unknown");
    assert_eq!(read(json!([broken])), Err(Error::Invalid));
    broken["DeductionEndTime"] = json!(ms - 1);
    assert_eq!(read(json!([broken])), Ok(Vec::new()));
}

/// Answers `GET /route` and `POST /route` from `answers`, and anything else with a 404.
/// Returns the result with the requests in order.
fn served(
    provider: Provider,
    credential: &str,
    workspace: &str,
    answers: &[(&str, Result<Value, u32>)],
    check: impl Fn(&str, &[(&str, &str)]),
) -> (Result<Snapshot, Error>, Vec<String>) {
    let mut asked = Vec::new();
    let result = provider.check_with(
        credential,
        workspace,
        &AtomicBool::new(false),
        |host, route, method, headers| {
            check(host, headers);
            let name = match method {
                http::Method::Get => format!("GET {route}"),
                _ => format!("POST {route}"),
            };
            let answer = answers.iter().find(|(route, _)| *route == name);
            asked.push(name);
            match answer {
                Some((_, Ok(body))) => Ok(body.to_string().into_bytes()),
                Some((_, Err(status))) => Err(http::Error::Status(*status)),
                None => Err(http::Error::Status(404)),
            }
        },
    );
    (result, asked)
}

/// Each row as its label, amount and detail.
fn shown(result: &Result<Snapshot, Error>) -> Vec<String> {
    let rows = result.as_ref().unwrap().rows.iter();
    rows.map(|row| {
        let amount = match &row.amount {
            Amount::Used(used) => format!("{used}%"),
            Amount::Balance { currency, total } | Amount::Spent { currency, total } => {
                written(currency, total)
            }
            Amount::Ended => "Expired".into(),
            _ => "unlimited".into(),
        };
        let detail = row.detail.as_deref();
        let detail = detail.map(|detail| format!(" ({detail})"));
        format!("{} {amount}{}", row.label, detail.unwrap_or_default())
    })
    .collect()
}

const CURSOR_SUMMARY: &str = "GET /api/usage-summary";
const CURSOR_PLAN: &str = "POST /api/dashboard/get-plan-info";
const CURSOR_SAND: &str = "POST /api/dashboard/get-sand-usage-status";
const CURSOR_PREPAID: &str = "POST /api/dashboard/get-user-prepaid-billing";
const CURSOR_USER: &str = "GET /api/auth/me";

fn cursor(answers: &[(&str, Result<Value, u32>)]) -> (Result<Snapshot, Error>, Vec<String>) {
    served(
        Provider::Cursor,
        "Cookie: WorkosCursorSessionToken=fixture-session",
        "",
        answers,
        |host, headers| {
            assert_eq!(host, "cursor.com");
            let cookie = ("Cookie", "WorkosCursorSessionToken=fixture-session");
            assert_eq!(headers[0], cookie);
            assert!(headers.contains(&("Referer", "https://cursor.com/dashboard")));
        },
    )
}

#[test]
fn cursor_legacy_plans_show_requests_or_pools_and_one_spend() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/cursor_legacy_quota_fixture.json"
    ))
    .unwrap();
    let mut answers = vec![
        (CURSOR_SUMMARY, Ok(fixture["usage"].clone())),
        (CURSOR_PLAN, Ok(fixture["plan"].clone())),
    ];
    let (result, asked) = cursor(&answers);
    assert_eq!(
        asked,
        [CURSOR_SUMMARY, CURSOR_PLAN, CURSOR_SAND, CURSOR_USER]
    );
    assert_eq!(result.as_ref().unwrap().plan.as_deref(), Some("Pro"));
    assert_eq!(
        shown(&result),
        [
            "Cursor Models 50%",
            "Other Models 80%",
            "Team pool $88.00 (88.0% of $100.00 · $12.00 remaining)",
            "On-demand spend $12.50 (25.0% of $50.00 · $37.50 remaining)",
        ]
    );
    let reset = Some("2027-01-01T00:00:00Z".parse().unwrap());
    let rows = &result.unwrap().rows;
    assert!(rows.iter().all(|row| row.resets_at == reset));

    // An older plan counts requests, and the plan has the date the summary leaves out.
    let user = "GET /api/usage?user=auth0%7Cfixture";
    answers[0].1.as_mut().unwrap()["billingCycleEnd"] = Value::Null;
    answers.extend([
        (CURSOR_USER, Ok(json!({"sub": "auth0|fixture"}))),
        (
            user,
            Ok(json!({"gpt-4": {"numRequests": 125, "maxRequestUsage": 500}})),
        ),
        (
            CURSOR_SAND,
            Ok(json!({
                "usagePercent": 12.5,
                "hasNonZeroIncludedLimit": true,
                "currentPeriodStart": "1798416000000",
                "nextResetTimestampUtc": "1799020800000"
            })),
        ),
    ]);
    let (result, _) = cursor(&answers);
    assert_eq!(
        shown(&result)[..2],
        ["Requests 25% (125 of 500 requests used)", "Grok Bot 12.5%"]
    );
    let rows = result.unwrap().rows;
    assert_eq!(
        (rows[0].resets_at, rows[1].minutes),
        (reset, Some(10_080.0))
    );
}

#[test]
fn cursor_unified_plans_show_one_pool_and_the_prepaid_balance() {
    let summary = json!({
        "membershipType": "",
        "billingCycleEnd": "2027-01-01T00:00:00Z",
        "individualUsage": {"plan": {"totalPercentUsed": 61, "autoPercentUsed": 5}}
    });
    let plan = |period: &str| {
        json!({"isMerged": true, "planInfo": {
            "planName": "pro_plus", "includedUsagePeriod": period,
            "includedUsageResetsAt": "1798416000000"
        }})
    };
    let (weekly, monthly) = (
        plan("INCLUDED_USAGE_PERIOD_WEEKLY"),
        plan("INCLUDED_USAGE_PERIOD_MONTHLY"),
    );
    let sand = json!({"isUnified": true, "usagePercent": 30, "hasNonZeroIncludedLimit": true});
    let prepaid = (CURSOR_PREPAID, Ok(json!({"availableCents": "1250"})));
    let read = |plan: &Value, sand: Result<Value, u32>| {
        cursor(&[
            (CURSOR_SUMMARY, Ok(summary.clone())),
            (CURSOR_PLAN, Ok(plan.clone())),
            (CURSOR_SAND, sand),
            prepaid.clone(),
        ])
    };
    let (result, asked) = read(&weekly, Ok(sand));
    assert_eq!(asked.last().unwrap(), CURSOR_PREPAID);
    let rows = ["Included usage 30%", "Prepaid balance $12.50"];
    assert_eq!(shown(&result), rows);
    let result = result.unwrap();
    assert_eq!(result.plan.as_deref(), Some("Pro Plus"));
    let weekly_reset = Some("2026-12-28T00:00:00Z".parse().unwrap());
    assert_eq!(result.rows[0].resets_at, weekly_reset);
    assert_eq!(result.rows[0].minutes, Some(10_080.0));
    // The monthly figure doesn't stand for a weekly pool.
    let (result, _) = read(&weekly, Err(500));
    assert_eq!(shown(&result), ["Prepaid balance $12.50"]);
    let (result, _) = read(&monthly, Err(500));
    assert_eq!(shown(&result)[0], "Included usage 61%");
}

#[test]
fn cursor_refuses_other_cookies_and_stops_at_a_busy_or_signed_out_server() {
    for input in [
        "fixture-session",
        "OtherCookie=fixture",
        "WorkosCursorSessionToken=fixture; OtherCookie=fixture",
    ] {
        let sent = |_: &str, _: &[(&str, &str)]| panic!("must not forward other credentials");
        let (result, _) = served(Provider::Cursor, input, "", &[], sent);
        assert_eq!(result, Err(Error::Unauthorized));
    }
    let (result, asked) = cursor(&[(CURSOR_SUMMARY, Err(401))]);
    assert_eq!((result, asked.len()), (Err(Error::Unauthorized), 1));
    let usage = json!({"individualUsage": {"onDemand": {"used": 1250}}});
    let (result, asked) = cursor(&[(CURSOR_SUMMARY, Ok(usage.clone())), (CURSOR_PLAN, Err(429))]);
    assert_eq!((result, asked.len()), (Err(Error::Throttled), 2));
    // Without either plan answer only the spend is certain.
    let (result, _) = cursor(&[(CURSOR_SUMMARY, Ok(usage))]);
    assert_eq!(shown(&result), ["On-demand spend $12.50"]);
    let (result, _) = cursor(&[(CURSOR_SUMMARY, Ok(json!({})))]);
    assert_eq!(result, Err(Error::Unavailable));
}

#[test]
fn mimo_console_shows_the_plan_and_balance_of_one_session() {
    let balance = "GET /platform/api/v1/balance";
    let detail = "GET /platform/api/v1/tokenPlan/detail";
    let usage = "GET /platform/api/v1/tokenPlan/usage";
    let spend = "GET /platform/api/v1/usage";
    let read = |answers: &[(&str, Result<Value, u32>)]| {
        served(
            Provider::MimoConsole,
            "other=1; userId=fixture-user; mimo-mi-st_serviceToken=fixture-token",
            "",
            answers,
            |host, headers| {
                assert_eq!(host, "mimo.mi.com");
                let cookie = "mimo-mi-st_serviceToken=fixture-token; userId=fixture-user";
                assert_eq!(headers[0], ("Cookie", cookie));
            },
        )
    };
    let wallet = || Ok(json!({"code": 0, "data": {"balance": "1,012.50", "currency": "cny"}}));
    let plan = |status: &str, end: &str| {
        Ok(json!({"code": 0, "data": {
            "planCode": "max_monthly", "planStatus": status, "currentPeriodEnd": end
        }}))
    };
    let month = || {
        Ok(json!({"code": 0, "data": {"monthUsage": {"items": [
            {"name": "month_total_token", "used": 250, "limit": 1000, "percent": 9.9}
        ]}}}))
    };
    let (result, asked) = read(&[
        (balance, wallet()),
        (detail, plan("active", "2099-01-01 08:00:00")),
        (usage, month()),
        (
            spend,
            Ok(json!({"data": {"costUsage": {"currentMonthCost": "3.5"}}})),
        ),
    ]);
    assert_eq!(asked, [balance, detail, usage, spend]);
    assert_eq!(
        shown(&result),
        [
            "Token Plan 25% (250 of 1000 credits used · 750 remaining)",
            "Balance ¥1012.50",
        ]
    );
    let result = result.unwrap();
    let spent = result.rows[1].spend.as_ref().and_then(Spend::text);
    assert_eq!(spent.as_deref(), Some("¥3.50 spent this month"));
    assert_eq!(result.plan.as_deref(), Some("Max Monthly"));
    let end = Some("2099-01-01T08:00:00Z".parse().unwrap());
    assert_eq!(result.rows[0].resets_at, end);

    // An ended plan says so and has no pool, and only the balance is required.
    let ended = plan("active", "2020-01-01 08:00:00");
    let (result, _) = read(&[(balance, wallet()), (detail, ended), (usage, month())]);
    assert_eq!(shown(&result), ["Token Plan Expired", "Balance ¥1012.50"]);
    let (result, _) = read(&[(balance, wallet())]);
    let result = result.unwrap();
    assert_eq!(result.plan.as_deref(), Some("Pay-as-you-go"));
    assert!(result.rows[0].local_details.is_empty());

    for (gift, cash, expected) in [
        (
            json!("0.00"),
            json!("1,012.50"),
            vec![("Gift", "¥0.00"), ("Cash", "¥1012.50")],
        ),
        (json!({"amount": 12}), json!(0), vec![("Cash", "¥0.00")]),
    ] {
        let mut fields = wallet().unwrap();
        fields["data"]["gift_balance"] = gift;
        fields["data"]["cashBalance"] = cash;
        let (result, _) = read(&[(balance, Ok(fields))]);
        let row = result.unwrap().rows.remove(0);
        assert_eq!(
            row.amount,
            Amount::Balance {
                currency: "CNY".into(),
                total: "1012.50".into()
            }
        );
        let expected = expected
            .into_iter()
            .map(|(label, value)| {
                crate::windows::limit_readings::LocalDetail::Text(label, value.into())
            })
            .collect::<Vec<_>>();
        assert_eq!(row.local_details, expected);
    }
    for refused in [Err(302), Err(401), Err(403), Ok(json!({"code": 401}))] {
        let (result, asked) = read(&[(balance, refused)]);
        assert_eq!((result, asked.len()), (Err(Error::Unauthorized), 1));
    }
    assert!(!Provider::MimoConsole.configured("userId=fixture-user", ""));
}

#[test]
fn kimi_shows_the_console_windows_and_the_shared_month() {
    // {"device_id":"device-1","ssid":"session-1","sub":"user 1"}, the last of which isn't an ID.
    let token =
        "e30.eyJkZXZpY2VfaWQiOiJkZXZpY2UtMSIsInNzaWQiOiJzZXNzaW9uLTEiLCJzdWIiOiJ1c2VyIDEifQ.c2ln";
    let (usage, plan) = (
        format!("POST {KIMI_USAGE_ROUTE}"),
        format!("POST {KIMI_PLAN_ROUTE}"),
    );
    let read = |raw: &str, answers: &[(&str, Result<Value, u32>)]| {
        served(Provider::Kimi, raw, "", answers, |host, headers| {
            assert_eq!(host, "www.kimi.com");
            let sent = |name| headers.iter().find(|own| own.0 == name).map(|own| own.1);
            assert_eq!(sent("Authorization"), Some(&*format!("Bearer {token}")));
            assert_eq!(sent("Cookie"), Some(&*format!("kimi-auth={token}")));
            assert_eq!(sent("x-msh-device-id"), Some("device-1"));
            assert_eq!(sent("x-msh-session-id"), Some("session-1"));
            assert_eq!(sent("x-traffic-id"), None);
        })
    };
    let coding = || {
        Ok(json!({"usages": [
            {"scope": "FEATURE_OTHER", "detail": {"limit": "10", "used": "9"}},
            {"scope": "FEATURE_CODING",
             "detail": {"limit": "2048", "used": "512", "resetTime": "2026-07-24T00:00:00Z"},
             "limits": [{"window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"},
                         "detail": {"limit": "200", "remaining": "150"}}]},
        ]}))
    };
    let stats = || {
        Ok(json!({
            "ratelimitCode5h": {"ratio": 0.9, "enabled": true},
            "ratelimitCode7d": {"ratio": 0.4, "enabled": true},
            "subscriptionBalance": {"feature": "FEATURE_OMNI", "type": "SUBSCRIPTION",
                "amountUsedRatio": 1.5, "kimiCodeUsedRatio": 1.2,
                "expireTime": "2026-08-01T00:00:00Z"},
        }))
    };
    let cookie = format!("Cookie: other=1; kimi-auth={token}");
    let (result, asked) = read(&cookie, &[(&usage, coding()), (&plan, stats())]);
    assert_eq!(asked, [&*usage, &*plan]);
    let month = "Monthly 100% (Kimi 30% · Code 120%)";
    assert_eq!(shown(&result), ["5-hour 25%", "Weekly 25%", month]);
    let rows = result.unwrap().rows;
    assert_eq!(
        rows[1].resets_at,
        Some("2026-07-24T00:00:00Z".parse().unwrap())
    );
    assert_eq!(
        rows[2].resets_at,
        Some("2026-08-01T00:00:00Z".parse().unwrap())
    );

    // The plan fills in what the console left out, unless it is switched off there.
    let none = || Ok(json!({"usages": []}));
    let (result, _) = read(token, &[(&usage, none()), (&plan, stats())]);
    assert_eq!(shown(&result), ["5-hour 90%", "Weekly 40%", month]);
    let other = Ok(json!({
        "ratelimitCode5h": {"ratio": 0.9, "enabled": false},
        "subscriptionBalance": {"feature": "FEATURE_OTHER", "amountUsedRatio": 0.5},
    }));
    let (result, _) = read(token, &[(&usage, none()), (&plan, other)]);
    assert_eq!(result, Err(Error::Unavailable));
    // Without the plan the windows stand.
    let bearer = format!("Authorization: Bearer {token}");
    let (result, _) = read(&bearer, &[(&usage, coding()), (&plan, Err(500))]);
    assert_eq!(shown(&result), ["5-hour 25%", "Weekly 25%"]);
    let stored = format!("access_token={token}");
    let (result, asked) = read(&stored, &[(&usage, Err(401))]);
    assert_eq!((result, asked.len()), (Err(Error::Unauthorized), 1));
    for raw in [
        "Cookie: other=x",
        "a=b; c=d",
        "curl https://www.kimi.com",
        "",
    ] {
        assert!(!Provider::Kimi.configured(raw, ""), "{raw}");
    }
}

#[test]
fn deepseek_adds_up_what_the_web_tools_cost_this_month() {
    let now = DateTime::parse_from_rfc3339("2026-03-29T12:00:00+02:00").unwrap();
    let ([start, end], tz) = month_so_far(now);
    let at = |text: &str| DateTime::parse_from_rfc3339(text).unwrap().timestamp();
    assert_eq!(start, at("2026-03-01T00:00:00+02:00"));
    assert_eq!((end, tz), (at("2026-03-30T00:00:00+02:00"), 7200));

    let read = |code: i64, data: Value| {
        let mut sent = String::new();
        let result = Provider::DeepSeek.check_with(
            "Authorization: Bearer fixture/token==",
            "",
            &AtomicBool::new(false),
            |host, route, _, headers| {
                assert_eq!(host, "platform.deepseek.com");
                assert_eq!(headers[0], ("Authorization", "Bearer fixture/token=="));
                sent = route.into();
                // The answer names the days that were asked for.
                let (_, query) = route.split_once("?start=").unwrap();
                let (start, query) = query.split_once("&end=").unwrap();
                let (end, _) = query.split_once("&tz=").unwrap();
                let days = [start, end].map(|day| day.parse::<i64>().unwrap());
                let body = json!({"code": code, "data": {"biz_code": 0, "biz_data": {
                    "start": days[0], "end": days[1], "data": data.clone(),
                }}});
                Ok(body.to_string().into_bytes())
            },
        );
        assert!(sent.starts_with(DEEPSEEK_COST_ROUTE));
        let amounts = |snapshot: Snapshot| -> Vec<_> {
            let rows = snapshot.rows.into_iter();
            rows.map(|row| match row.amount {
                Amount::QuotaUnits(cost) => format!("{} {cost}", row.label),
                other => panic!("{other:?}"),
            })
            .collect()
        };
        result.map(amounts)
    };
    let series = |model: &str, costs: Value| {
        let buckets = costs.as_array().unwrap().iter();
        let buckets: Vec<_> = buckets.map(|cost| json!({"cost": cost})).collect();
        json!({"model": model, "buckets": buckets})
    };
    let usd = json!({"currency": "USD", "series": []});
    let cny = json!({"currency": "CNY",
        "series": [series("deepseek-chat", json!([90])),
                   series("server-tool-search", json!(["0.25", 1]))],
        "function_series": [series("tool-search", json!([0.5])),
                            series("tool-fetch", json!(["0.1"]))]});
    assert_eq!(
        read(0, json!([usd, cny])).unwrap(),
        ["Search this month ¥1.75", "Fetch this month ¥0.10"]
    );
    assert_eq!(
        read(0, json!([usd])).unwrap(),
        ["Search this month $0.00", "Fetch this month $0.00"]
    );
    assert_eq!(read(1, json!([usd])), Err(Error::Unavailable));
    assert_eq!(read(0, json!([])), Err(Error::Unavailable));
    let unknown = json!([{"currency": "USD", "series": [series("tool-fetch", json!([null]))]}]);
    assert_eq!(read(0, unknown), Err(Error::Invalid));
    // An API key isn't a session of the platform.
    assert!(!Provider::DeepSeek.configured("sk-fixture", ""));
}

#[test]
fn the_opencode_console_reads_one_workspace() {
    let (orgs, go, billing) = (
        "GET /console/api/orgs",
        "GET /console/api/go/status",
        "GET /console/api/billing/status",
    );
    let read = |workspace: &str, answers: &[(&str, Result<Value, u32>)]| {
        served(
            Provider::OpenCodeConsole,
            "auth=other; __Host-console_session=fixture-session",
            workspace,
            answers,
            |host, headers| {
                assert_eq!(host, "opencode.ai");
                let cookie = "__Host-console_session=fixture-session";
                assert_eq!(headers[0], ("Cookie", cookie));
                if let Some(id) = headers.get(2) {
                    assert_eq!(*id, ("x-org-id", "wrk_fixture"));
                }
            },
        )
    };
    let window =
        |used: &str| json!({"usedMicroCents": used, "limitMicroCents": "400", "resetsAt": null});
    let status = || {
        Ok(json!({"access": {
            "endsAt": "2027-01-01T00:00:00Z",
            "meters": {"fiveHour": window("100"), "week": window("200"), "month": window("500")}
        }}))
    };
    let paid = |mode: &str| {
        Ok(json!({
            "billingMode": mode, "mode": "pay-as-you-go", "balanceMicroCents": "1250000000"
        }))
    };
    let (result, asked) = read(
        "",
        &[
            (
                orgs,
                Ok(json!([{"id": "bad"}, {"id": "wrk_fixture"}, {"id": "wrk_second"}])),
            ),
            (go, status()),
            (billing, paid("prepaid")),
        ],
    );
    assert_eq!(asked, [orgs, go, billing]);
    let rows = ["5-hour 25%", "Weekly 50%", "Monthly 100%", "Balance $12.50"];
    assert_eq!(shown(&result), rows);
    let rows = result.unwrap().rows;
    let ends = Some("2027-01-01T00:00:00Z".parse().unwrap());
    assert_eq!((rows[1].resets_at, rows[2].resets_at), (None, ends));

    // A chosen workspace needs no list. Without a plan only the balance is left.
    let address = "https://opencode.ai/workspace/wrk_fixture/billing?tab=1";
    let none = (go, Ok(json!({"access": null})));
    let (result, asked) = read(address, &[none.clone(), (billing, paid("prepaid"))]);
    assert_eq!(
        (shown(&result), asked.len()),
        (vec!["Balance $12.50".into()], 2)
    );
    let (result, _) = read("wrk_fixture", &[none, (billing, paid("seat"))]);
    assert_eq!(result, Err(Error::Unavailable));
    let (result, _) = read("wrk_fixture", &[(go, status()), (billing, Err(500))]);
    assert_eq!(shown(&result).len(), 3);
    let (result, _) = read("wrk_fixture", &[(go, Err(403))]);
    assert_eq!(result, Err(Error::Forbidden));
    for workspace in ["fixture", "https://example.test/workspace/wrk_fixture"] {
        let session = "__Host-console_session=fixture-session";
        assert!(!Provider::OpenCodeConsole.configured(session, workspace));
    }
}

#[test]
fn gemini_reads_the_first_google_account_that_can_see_its_limits() {
    let denied = |path: Value| {
        let status = json!({"status": {"code": 7}});
        json!([{"data": {"viewer": {"if_can_see_usage_limits": null}},
            "errors": [{"path": path, "extensions": status}]}])
    };
    let pools = json!([
        {"poolType": "GXU_WEEKLY", "percentageUsed": 1.5, "gxu": {}},
        {"poolType": "GXU_FIVE_HOURLY", "percentageUsed": 0.25,
            "gxu": {"windowRefreshesAt": "2027-01-01T05:00:00Z"}},
        {"poolType": "GXU_OTHER", "percentageUsed": 0.5},
    ]);
    let info = json!({"getUsageInfo": {"subscriptionTier": "TIER1", "pools": pools}});
    let usage = json!([{"hasNext": true}, {"data": {"viewer": {"if_can_see_usage_limits": {"rpcs": info}}}}]);
    let older = json!([{"data": {"viewer": {"rpcs": info}}}]);
    let hidden = denied(json!(["viewer", "if_can_see_usage_limits"]));
    let signed_out = json!([{"data": {"viewer": null}}]);
    let cookie = "Cookie: SID=one; NID=two";
    let check = |workspace: &str, answers: &[Value]| {
        let (mut asked, mut answers) = (Vec::new(), answers.iter());
        let result = Provider::Gemini.check_with(
            cookie,
            workspace,
            &AtomicBool::new(false),
            |host, route, _, headers| {
                assert_eq!(host, "gemini.google.com");
                assert!(headers.contains(&("Cookie", "SID=one; NID=two")));
                let (account, query) = route.split_once("/_/").unwrap();
                assert!(query.contains("query_signature=2%2F5lDN"));
                asked.push(account.to_owned());
                Ok(format!(")]}}'\n{}", answers.next().unwrap()).into_bytes())
            },
        );
        (result, asked)
    };
    let (result, asked) = check("", &[hidden.clone(), usage]);
    assert_eq!(shown(&result), ["5-hour 25%", "Weekly 100%"]);
    assert_eq!(asked, ["", "/u/1"]);
    let snapshot = result.unwrap();
    assert_eq!(snapshot.plan.as_deref(), Some("Pro"));
    let reset = snapshot.rows[0].resets_at.unwrap().to_rfc3339();
    assert_eq!(reset, "2027-01-01T05:00:00+00:00");

    let (result, asked) = check(" /u/2 ", &[older]);
    assert_eq!((shown(&result).len(), asked), (2, vec!["/u/2".to_owned()]));
    let nobody = check(
        "",
        &[hidden.clone(), hidden.clone(), hidden.clone(), hidden],
    );
    assert_eq!((nobody.0, nobody.1.len()), (Err(Error::Unauthorized), 4));
    assert_eq!(check("", &[signed_out]).0, Err(Error::Unauthorized));
    // A refusal of something else, or no answer at all, isn't one about the limits.
    let other = denied(json!(["viewer", "if_can_see_usage_limits", "credits"]));
    for changed in [
        other,
        json!([]),
        json!({}),
        json!([{"data": {"viewer": {}}}]),
    ] {
        assert_eq!(check("", &[changed]).0, Err(Error::Invalid));
    }
    assert_eq!(
        parsers::gemini(b"<!doctype html>"),
        Err(Error::Unauthorized)
    );

    for (cookie, workspace, fits) in [
        (cookie, "", true),
        ("__Secure-1PSID=one", "3", true),
        ("SID=one", "12", false),
        ("SID=one", "u/x", false),
        ("NID=two", "", false),
        ("SID=", "", false),
    ] {
        assert_eq!(
            Provider::Gemini.configured(cookie, workspace),
            fits,
            "{cookie} {workspace}"
        );
    }
}

#[test]
fn a_devin_organization_can_be_named_by_its_address() {
    let usage = || Ok(json!({"daily_percentage": 10, "weekly_percentage": 20}));
    let read = |organization: &str, answers: &[(&str, Result<Value, u32>)]| {
        served(
            Provider::Devin,
            "fixture-bearer",
            organization,
            answers,
            |host, headers| {
                assert_eq!(host, "app.devin.ai");
                let named = headers.iter().any(|(name, _)| *name == "x-cog-org-id");
                assert!(!named);
            },
        )
    };
    let second = "GET /api/example-org/billing/quota/usage";
    let plan = "GET /api/org/example-org/billing/subscription";
    for organization in [
        "example-org",
        "org/example-org",
        "https://app.devin.ai/org/example-org/settings/usage?tab=1",
    ] {
        let answers = [(second, usage()), (plan, Ok(json!({"slug": "teams-v2"})))];
        let (result, asked) = read(organization, &answers);
        let first = "GET /api/org/example-org/billing/quota/usage";
        assert_eq!(asked, [first, second, plan]);
        assert_eq!(shown(&result), ["Daily 10%", "Weekly 20%"]);
        assert_eq!(result.unwrap().plan.as_deref(), Some("Teams"));
    }
    // A refused token isn't tried on another address.
    let refused = ("GET /api/org/example-org/billing/quota/usage", Err(401));
    let (result, asked) = read("example-org", &[refused]);
    assert_eq!((result, asked.len()), (Err(Error::Unauthorized), 1));
}

#[test]
fn a_workbuddy_enterprise_member_has_its_own_request() {
    let (old, short) = (
        "POST /v2/billing/meter/get-enterprise-user-usage",
        "POST /billing/meter/get-enterprise-user-usage",
    );
    let read = |provider, body: &Value| {
        served(
            provider,
            "fixture-token",
            "team-1/user-1",
            &[(old, Ok(body.clone()))],
            |_, headers| {
                assert_eq!(
                    headers[2..],
                    [
                        ("X-User-Id", "user-1"),
                        ("X-Enterprise-Id", "team-1"),
                        ("X-Tenant-Id", "team-1"),
                    ]
                );
            },
        )
    };
    let usage = json!({"code": 0, "data": {
        "limitNum": 200, "credit": 50.125, "cycleResetTime": 1_798_761_600_000_i64
    }});
    let (cn, asked) = read(Provider::WorkBuddyCn, &usage);
    assert_eq!(asked, [old]);
    let row = "Enterprise credits 25.0625% (50.13 of 200 credits used · 149.88 remaining)";
    assert_eq!(shown(&cn), [row]);
    // The international site tries its shorter address first.
    let (ai, asked) = read(Provider::WorkBuddyInternational, &usage);
    assert_eq!(asked, [short, old]);
    let (cn, ai) = (&cn.unwrap().rows[0], &ai.unwrap().rows[0]);
    assert_eq!(cn.resets_at, Some("2027-01-01T00:00:00Z".parse().unwrap()));
    assert!(cn.account.is_some() && cn.account != ai.account);

    let unlimited = json!({"data": {"data": {"limitNum": -1, "used": 7}}});
    let (result, _) = read(Provider::WorkBuddyCn, &unlimited);
    assert_eq!(
        shown(&result),
        ["Enterprise credits unlimited (7 credits used)"]
    );
    for (body, error) in [
        (json!({"data": {"limitNum": -2, "used": 7}}), Error::Invalid),
        (json!({"data": {"limitNum": 10}}), Error::Invalid),
        (json!({"code": 401}), Error::Unauthorized),
    ] {
        assert_eq!(read(Provider::WorkBuddyCn, &body).0, Err(error));
    }
    for workspace in ["team-1", "team-1/", "team 1/user-1"] {
        assert!(!Provider::WorkBuddyCn.configured("fixture-token", workspace));
    }
}

#[test]
fn notion_does_not_request_allowances_for_an_unverified_workspace() {
    let fixture = fixtures();
    let id = fixture["notion_workspace"].as_str().unwrap();
    let mut calls = 0;
    let valid = Provider::Notion
        .check_with(
            "token_v2=fixture; ignored=other",
            id,
            &AtomicBool::new(false),
            |host, route, method, headers| {
                calls += 1;
                assert_eq!(host, "app.notion.com");
                assert!(headers.contains(&("Cookie", "token_v2=fixture")));
                let http::Method::PostJson(body) = method else {
                    panic!("expected JSON");
                };
                let body: Value = serde_json::from_slice(body).unwrap();
                if calls == 1 {
                    assert_eq!(route, "/api/v3/getSpaces");
                    assert_eq!(body, json!({}));
                    Ok(serde_json::to_vec(&fixture["notion_spaces"]).unwrap())
                } else {
                    assert_eq!(route, "/api/v3/getCreditRateLimitStatus");
                    assert_eq!(body["spaceId"], id);
                    Ok(serde_json::to_vec(&fixture["notion"]).unwrap())
                }
            },
        )
        .unwrap();
    assert_eq!(calls, 2);
    expected_meters(&valid.rows, &[25.0, 50.0]);
    assert!(
        valid
            .rows
            .iter()
            .all(|row| row.account.as_ref().is_some_and(|account| {
                account.provider == AccountProvider::Notion
                    && account.key
                        == "sha256:b80e76cf8aff9663b984d981ad1bdc0fcb8bf468fe6e0e43ef3a26c462a67155"
            }))
    );

    let other = "d64f17e6-ffe1-4c19-878b-982ed97355b8";
    let invalid = Provider::Notion.check_with(
        "token_v2=fixture",
        other,
        &AtomicBool::new(false),
        |_, route, _, _| {
            assert_eq!(route, "/api/v3/getSpaces");
            Ok(serde_json::to_vec(&fixture["notion_spaces"]).unwrap())
        },
    );
    assert_eq!(invalid, Err(Error::Forbidden));
}

#[test]
fn openai_credits_have_a_share_only_when_the_grants_explain_the_balance() {
    let now = Utc::now();
    let day = |days| (now + chrono::TimeDelta::days(days)).timestamp();
    let date = |days| (now + chrono::TimeDelta::days(days)).date_naive();
    let grant = |amount: f64, used: f64, end: Option<i64>| {
        json!({
            "grant_amount": amount, "used_amount": used, "effective_at": day(-9),
            "expires_at": end, "is_scheduled": false,
        })
    };
    let grants = vec![
        grant(10.0, 4.0, Some(day(3))),
        grant(10.0, 8.0, None),
        // Used up, over, and not begun yet.
        grant(50.0, 50.0, None),
        grant(5.0, 0.0, Some(day(-1))),
        json!({"grant_amount": 7.0, "used_amount": 0.0, "effective_at": day(2), "expires_at": null}),
    ];
    let mut body = json!({
        "object": "credit_summary", "total_granted": 82.0, "total_used": 62.0,
        "total_available": 8.0, "total_paid_available": 0.0, "grants": {"data": grants},
    });
    let source = Provider::OpenAi;
    let read = |body: &Value| {
        source.check_with(
            "Authorization: Bearer sess-fixture",
            " org-fixture ",
            &AtomicBool::new(false),
            |host, route, _, headers| {
                assert_eq!(host, "api.openai.com");
                assert_eq!(route, "/v1/dashboard/billing/credit_grants");
                assert_eq!(headers[0], ("Authorization", "Bearer sess-fixture"));
                assert_eq!(headers[1], ("OpenAI-Organization", "org-fixture"));
                Ok(serde_json::to_vec(body).unwrap())
            },
        )
    };
    let window = |body: &Value| read(body).unwrap().rows[0].window();
    let known = window(&body);
    assert_eq!(known.used.map(f64::round), Some(60.0));
    assert_eq!(known.amount.as_deref(), Some("$8.00"));
    let detail = read(&body).unwrap().rows[0].detail.clone().unwrap();
    let expected = format!("$8.00 remaining of $20.00 · $6.00 expires {}", date(3));
    assert_eq!(detail, expected);

    // Bought credits are not among the grants.
    body["total_paid_available"] = json!(5.0);
    body["total_available"] = json!(13.0);
    let bought = window(&body);
    assert_eq!(
        (bought.used, bought.amount.as_deref()),
        (None, Some("$13.00"))
    );
    body["total_paid_available"] = Value::Null;
    assert_eq!(window(&body).used, None);
    body["total_available"] = json!(-1.0);
    assert_eq!(read(&body), Err(Error::Invalid));
    body["object"] = json!("error");
    assert_eq!(read(&body), Err(Error::Invalid));

    assert!(source.configured("sess-fixture", "org-fixture"));
    assert!(!source.configured("sk-fixture", "org-fixture"));
    assert!(!source.configured("sess-fixture", "") && !source.configured("sess-fixture", "a b"));
}

#[test]
fn opendesign_checks_the_returned_workspace_and_ollama_keeps_the_wallet_separate() {
    let fixture = fixtures();
    let source = Provider::OpenDesign;
    let result = source
        .check_with(
            "OpenDesignSession=fixture",
            "",
            &AtomicBool::new(false),
            |host, route, method, headers| {
                assert_eq!(host, "amr-api.open-design.ai");
                assert!(matches!(method, http::Method::Get));
                assert!(headers.contains(&("Cookie", "OpenDesignSession=fixture")));
                if route == "/api/v1/workspaces/current" {
                    return Ok(serde_json::to_vec(&fixture["opendesign_current"]).unwrap());
                }
                assert_eq!(
                    route,
                    "/api/v1/workspaces/workspace-fixture/billing/coding-plan-usage"
                );
                assert!(headers.contains(&("X-Vela-Workspace-Id", "workspace-fixture")));
                Ok(serde_json::to_vec(&fixture["opendesign"]).unwrap())
            },
        )
        .unwrap();
    expected_meters(&result.rows, &[30.0, 60.0]);
    assert!(
        result
            .rows
            .iter()
            .all(|row| row.account.as_ref().is_some_and(|account| {
                account.provider == AccountProvider::OpenDesign
                    && account.key
                        == "sha256:ed142cfa564087d1979df1d206f57ea0f9b509b95a4b061954b3c9747ed7b707"
            }))
    );
    assert_eq!(
        parsers::opendesign(&fixture["opendesign"], "other-workspace"),
        Err(Error::Unavailable)
    );
    let source = Provider::Ollama;
    let result = source
        .check_with(
            "ollama_session=fixture; unrelated=discard",
            "",
            &AtomicBool::new(false),
            |host, route, method, headers| {
                assert_eq!((host, route), ("ollama.com", "/settings"));
                assert!(matches!(method, http::Method::Get));
                assert!(headers.contains(&("Cookie", "ollama_session=fixture")));
                Ok(fixture["ollama_monthly"]
                    .as_str()
                    .unwrap()
                    .as_bytes()
                    .to_vec())
            },
        )
        .unwrap();
    expected_meters(&result.rows, &[12.5]);
    assert_eq!(
        result.rows[1].amount,
        Amount::Balance {
            currency: "USD".into(),
            total: "12.34".into()
        }
    );
    assert_eq!(result.rows[2].label, "Monthly credits used");
    assert_eq!(result.rows.len(), 3);
    let legacy = parsers::ollama(fixture["ollama_legacy"].as_str().unwrap()).unwrap();
    expected_meters(&legacy, &[25.0, 60.0]);
}

#[test]
fn quota_checks_fail_closed_on_bad_sessions_and_cancelled_requests() {
    for (provider, input, workspace) in [
        (Provider::Hark, "Cookie: note=wrong-header", ""),
        (Provider::Manus, "session_id=not-a-jwt", ""),
        (Provider::StepFun, "Oasis-Token=fixture", ""),
        (Provider::Ollama, "unknown=fixture", ""),
        (Provider::Notion, "token_v2=fixture", "wrong"),
        (
            Provider::Notion,
            "token_v2=",
            "3b4dbb93-c754-4ba1-b0ad-ad622ae0224e",
        ),
        (
            Provider::Notion,
            "token_v2=abc\n",
            "3b4dbb93-c754-4ba1-b0ad-ad622ae0224e",
        ),
        (Provider::OpenDesign, "fixture=one\nsecond=two", ""),
    ] {
        assert!(!provider.configured(input, workspace));
        assert!(
            provider
                .check_with(
                    input,
                    workspace,
                    &AtomicBool::new(false),
                    |_, _, _, _| panic!("unexpected network request")
                )
                .is_err()
        );
    }
    let cancel = AtomicBool::new(true);
    assert_eq!(
        Provider::Manus.check_with(
            "header.payload.signature",
            "",
            &cancel,
            |_, _, _, _| panic!("cancelled request")
        ),
        Err(Error::Unavailable)
    );
}

#[test]
fn ollama_wallet_amounts_do_not_cross_unrelated_labels() {
    for body in [
        "<section><h3>Usage credits</h3><span>Previous Monthly credits used</span><span>$99.00</span></section>",
        "<section><h3>Usage credits</h3><span>Monthly credits used</span><span>Unrelated label</span><span>$99.00</span></section>",
        "<section><h3>Usage credits</h3><p>$99.00</p></section>",
        "<section><h3>Usage credits</h3><div><span>Monthly credits used</span></div><span>$99.00</span></section>",
        "<section><h3>Usage credits</h3><span>Monthly credits used</span><span></span><span>$99.00</span></section>",
    ] {
        assert!(parsers::ollama(body).unwrap().is_empty());
    }
}

#[test]
fn notion_drops_invalid_personal_resets_and_rejects_conflicting_legacy_windows() {
    let now = "2027-01-01T00:02:00Z".parse().unwrap();
    let mut response = fixtures()["notion"].clone();
    response["allowances"][0]["periodEndMs"] = Value::Null;
    let result = parsers::notion(&response, now).unwrap();
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].label, "Select");

    let mut legacy = json!({
        "status":"within_limit","resetsInSeconds":-1,
        "window":{"creditType":"basic_ai_credits","scope":"per_user","window":"6h","used":20,"limit":100}
    });
    assert_eq!(parsers::notion(&legacy, now), Err(Error::Invalid));
    legacy["resetsInSeconds"] = json!(600);
    let result = parsers::notion(&legacy, now).unwrap();
    assert_eq!(
        result[0].resets_at,
        Some("2027-01-01T00:12:00Z".parse().unwrap())
    );
    legacy["window"]["cadence"] = json!("billing_period");
    assert_eq!(parsers::notion(&legacy, now), Err(Error::Invalid));
}

#[test]
fn bailian_personal_reads_every_window_it_can() {
    use super::super::{BailianSite, Source};
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../benchmarks/bailian_personal_site_fixtures.json"
    ))
    .unwrap();
    let observed = "2027-01-01T00:02:00Z".parse().unwrap();
    for (site, name, usage) in [
        (BailianSite::China, "china", &[50.0][..]),
        (BailianSite::International, "international", &[25.0, 0.0]),
    ] {
        let value = serde_json::to_vec(&fixture[name]).unwrap();
        let result = parse(Source::AlibabaToken(site), &value, observed).unwrap();
        expected_meters(&result.rows, usage);
        if name == "international" {
            assert_eq!(result.rows[1].resets_at, None);
        }
    }
    for (value, used) in [
        (json!({"per1MonthPercentage":1.01}), Some(100.0)),
        (json!({"per1MonthPercentage":-0.1}), Some(0.0)),
        (
            json!({"per1MonthPercentage":"0.5","per1WeekPercentage":"?"}),
            Some(50.0),
        ),
        (
            json!({"per1MonthPercentage":0.5,"per1MonthResetTime":-1}),
            Some(50.0),
        ),
        (json!({"per1MonthPercentage":"?"}), None),
    ] {
        let value = serde_json::to_vec(&value).unwrap();
        let result = parse(Source::AlibabaToken(BailianSite::China), &value, observed);
        match used {
            Some(used) => {
                let rows = result.unwrap().rows;
                expected_meters(&rows, &[used]);
                assert_eq!(rows[0].resets_at, None);
            }
            None => assert_eq!(result, Err(Error::Unavailable)),
        }
    }
    let reset_only = json!({"hasQuotaData":false,"per1MonthResetTime":1799020800000_i64});
    assert_eq!(
        parse(
            Source::AlibabaToken(BailianSite::China),
            &serde_json::to_vec(&reset_only).unwrap(),
            observed
        ),
        Err(Error::Unavailable)
    );
    let overage =
        json!({"perBillMonth":{"percentage":1.2,"usedQuota":0.1 + 0.2,"totalQuota":0.25}});
    let overage = serde_json::to_vec(&overage).unwrap();
    let rows = parse(Source::AlibabaCoding, &overage, observed)
        .unwrap()
        .rows;
    assert_eq!(rows[0].amount, Amount::Used(100.0));
    assert_eq!(
        rows[0].detail.as_deref(),
        Some("0.3 of 0.25 quota units used")
    );
}

#[test]
fn bailian_console_outputs_keep_reset_and_usage_windows() {
    let fixture = fixtures();
    for (source, key, expected) in [
        (
            super::super::Source::AlibabaToken(super::super::BailianSite::Profile),
            "alibaba_token",
            &[25.0, 50.0][..],
        ),
        (
            super::super::Source::AlibabaCoding,
            "alibaba_coding",
            &[25.0, 50.0, 25.0],
        ),
    ] {
        let snapshot = parse(
            source,
            &serde_json::to_vec(&fixture[key]).unwrap(),
            "2027-01-01T00:02:00Z".parse().unwrap(),
        )
        .unwrap();
        expected_meters(&snapshot.rows, expected);
        assert_eq!(
            snapshot.rows[0].resets_at,
            Some("2027-01-01T04:00:00Z".parse().unwrap())
        );
    }
}

#[test]
fn a_devin_plan_is_never_a_persons_name() {
    let plan = |body| parsers::devin_plan(&body);
    assert_eq!(plan(json!({"name": "Alex Example"})), None);
    let named = json!({"name": "Alex Example", "plan": {"name": "pro_trial"}});
    assert_eq!(plan(named).as_deref(), Some("Pro Trial"));
    for (name, expected) in [
        ("Pro", "Pro"),
        ("teams-v2", "Teams"),
        ("pro-trial", "Pro Trial"),
    ] {
        assert_eq!(plan(json!({"name": name})).as_deref(), Some(expected));
    }
}
