use super::*;
use serde_json::{json, to_vec};

fn fixtures() -> Value {
    serde_json::from_str(include_str!(
        "../../../../benchmarks/third_party_quota_fixtures.json"
    ))
    .unwrap()
}

#[test]
fn sub2api_uses_the_verified_deployment_and_account_for_shared_labels() {
    let check = |server: &str, key: &str, id: Value| {
        let request = Draft {
            server: server.into(),
            ..Draft::default()
        }
        .request(Mode::Sub2Api)
        .unwrap();
        let payload = to_vec(&json!({"code": 0, "data": {"id": id, "balance": "4.25"}})).unwrap();
        request
            .check_with(key, &AtomicBool::new(false), |_, _, route, _| {
                assert!(route.ends_with("/api/v1/auth/me"));
                Ok(payload.clone())
            })
            .unwrap()
            .rows
            .remove(0)
            .account
    };
    let account = check(
        "https://QUOTA.example.invalid:8443/work/V1/",
        "fixture-key",
        json!("0007"),
    );
    assert_eq!(
        account,
        Some(AccountIdentity::from_verified_parts(
            AccountProvider::ThirdParty,
            &["sub2api", "https://quota.example.invalid:8443/work", "7"],
        ))
    );
    assert_eq!(
        check(
            "https://quota.example.invalid:8443/work",
            "rotated-key",
            json!(7)
        ),
        account
    );
    for other in [
        "https://quota.example.invalid:8443/other",
        "https://quota.example.invalid:9443/work",
    ] {
        assert_ne!(check(other, "fixture-key", json!(7)), account);
    }
    assert_eq!(
        check(
            "https://quota.example.invalid:8443/work",
            "fixture-key",
            json!(9007199254740993u64)
        ),
        None
    );
}

#[test]
fn destination_and_custom_fields_reject_ambiguous_input() {
    for server in [
        "http://deployment.example",
        "https://deployment.example@other.example",
        "https://deployment.example#other",
        "https://deployment.example?next=other",
        "https://deployment.example:99999",
        "https://deployment.example:0",
        "https://deployment.example/../path",
        "https://deployment.example/a%2fb",
        "https://deployment.example//",
        r"https://deployment.example/a\b",
    ] {
        assert!(Destination::parse(server).is_none(), "{server}");
    }
    for route in [
        "https://other.example/x",
        "//other.example",
        "/../collect",
        "/x?next=other",
        "/x%2fy",
        "/path#part",
    ] {
        assert!(custom_route(route).is_none(), "{route}");
    }
    for field in [
        "data..balance",
        "data.__proto__.balance",
        "data/balance",
        "data.constructor",
    ] {
        assert!(field_path(field).is_none(), "{field}");
    }
    let allowed = Destination::parse("https://deployment.example:8443/proxy/").unwrap();
    assert_eq!(
        (allowed.host.as_str(), allowed.port, allowed.base.as_str()),
        ("deployment.example", 8443, "/proxy")
    );
}

#[test]
fn preset_requests_keep_credentials_on_the_configured_connection() {
    let fixture = fixtures();
    let draft = Draft {
        server: "https://deployment.example:8443/proxy/v1".into(),
        user_id: "7".into(),
        ..Draft::default()
    };
    for (mode, path, sample, value, expected_user) in [
        (
            Mode::NewApiAccount,
            "/proxy/api/user/self",
            "newapi_account",
            "2.50",
            Some("7"),
        ),
        (
            Mode::NewApiKey,
            "/proxy/api/usage/token/",
            "newapi_token",
            "1.50",
            None,
        ),
        (
            Mode::Sub2Api,
            "/proxy/api/v1/auth/me",
            "sub2api",
            "4.25",
            None,
        ),
    ] {
        let request = draft.request(mode).unwrap();
        let mut count = 0;
        let actual = request.check_with("fixture-key", &AtomicBool::new(false), |host, port, route, auth| {
            count += 1;
            assert_eq!((host, port), ("deployment.example", 8443));
            if route == "/proxy/api/status" {
                assert_ne!(mode, Mode::Sub2Api);
                assert!(auth.is_none());
                return Ok(to_vec(&fixture["status"]).unwrap());
            }
            assert_eq!(route, path);
            assert!(matches!(auth, Some(http::Auth::Bearer("fixture-key", user)) if user == expected_user));
            Ok(to_vec(&fixture[sample]).unwrap())
        }).unwrap();
        assert_eq!(count, if mode == Mode::Sub2Api { 1 } else { 2 });
        assert_eq!(
            actual.rows[0].amount,
            Amount::Balance {
                currency: "USD".into(),
                total: value.into()
            }
        );
    }
}

#[test]
fn custom_balance_preserves_mapping_and_checks_authorization_failures() {
    let fixture = fixtures();
    let draft = Draft {
        server: "https://deployment.example/base".into(),
        remaining: "data.left".into(),
        used: "data.spent".into(),
        total: "data.limit".into(),
        currency: "EUR".into(),
        divisor: "100".into(),
        api_key_header: true,
        ..Draft::default()
    };
    let request = draft.request(Mode::Custom).unwrap();
    let cancel = AtomicBool::new(false);
    let actual = request
        .check_with("fixture-key", &cancel, |host, port, route, auth| {
            assert_eq!(
                (host, port, route),
                ("deployment.example", 443, "/base/user/balance")
            );
            assert!(matches!(auth, Some(http::Auth::ApiKey("fixture-key"))));
            Ok(to_vec(&fixture["custom"]).unwrap())
        })
        .unwrap();
    assert_eq!(
        actual.rows[0].amount,
        Amount::Balance {
            currency: "EUR".into(),
            total: "2.50".into()
        }
    );
    assert_eq!(actual.rows[0].detail.as_deref(), Some("0.5 of 3 EUR used"));
    let sums = request
        .parse(&json!({"data":{"left":10,"limit":40.00000000000001}}), None)
        .unwrap();
    assert_eq!(sums[0].detail.as_deref(), Some("0.3 of 0.4 EUR used"));
    assert_eq!(
        request.parse(&json!({"success":false,"data":{"left":100}}), None),
        Err(Error::Unavailable)
    );
    assert_eq!(
        request.parse(&json!({"data":{"left":250,"limit":200,"spent":0}}), None),
        Err(Error::Invalid)
    );
    assert_eq!(
        request.check_with("fixture-key", &cancel, |_, _, _, _| Err(
            http::Error::Status(401)
        )),
        Err(Error::Unauthorized)
    );
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(
        request.check_with("fixture-key", &cancel, |_, _, _, _| panic!(
            "cancelled request"
        )),
        Err(Error::Unavailable)
    );
}

#[test]
fn missing_new_api_conversion_preserves_quota_units_and_never_relabels_a_failed_status() {
    let fixture = fixtures();
    let request = Draft {
        server: "https://deployment.example".into(),
        ..Draft::default()
    }
    .request(Mode::NewApiAccount)
    .unwrap();
    let actual = request
        .check_with("fixture-key", &AtomicBool::new(false), |_, _, route, _| {
            if route == "/api/status" {
                Ok(to_vec(&json!({"success": false, "data": {"quota_per_unit": 1000}})).unwrap())
            } else {
                Ok(to_vec(&fixture["newapi_account"]).unwrap())
            }
        })
        .unwrap();
    assert_eq!(actual.rows[0].amount, Amount::QuotaUnits("2500".into()));
    assert_eq!(actual.notices.len(), 1);
}
