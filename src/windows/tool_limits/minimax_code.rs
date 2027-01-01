//! The credits and the plan of the account that MiniMax Code is signed in to.

use super::readings::{
    Amount, Reading, Snapshot, identify, meter, number, plan_name, reset_at, shown,
};
use super::{Error, http, valid_id};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use chrono::Utc;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

const USER: &str = "/matrix/api/v1/user/get_user_extra_info";
const MEMBERSHIP: &str = "/matrix/api/v1/commerce/get_membership_info";
const PLAN: &str = "/backend/account/token_plan/remains_percent";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Region {
    Global,
    China,
}

impl Region {
    /// What MiniMax Code calls it.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Global => "en",
            Self::China => "cn",
        }
    }

    /// The servers of the account and of its plan.
    fn hosts(self) -> [&'static str; 2] {
        match self {
            Self::Global => ["agent.minimax.io", "platform.minimax.io"],
            Self::China => ["agent.minimax.cn", "www.minimaxi.com"],
        }
    }
}

pub(super) fn check(token: &str, region: Region, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    check_with(token, region, cancel, |host, route, method, headers| {
        http::request(host, 443, route, method, headers, http::RESPONSE_LIMIT)
    })
}

fn check_with(
    token: &str,
    region: Region,
    cancel: &AtomicBool,
    mut request: impl FnMut(&str, &str, http::Method, &[(&str, &str)]) -> Result<Vec<u8>, http::Error>,
) -> Result<Snapshot, Error> {
    let bearer = Zeroizing::new(["Bearer ", token].concat());
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Accept", "application/json"),
    ];
    let mut read = |host, route, method: http::Method, headers: &[_]| {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Unavailable);
        }
        let body = request(host, route, method, headers)?;
        serde_json::from_slice::<Value>(&body).map_err(|_| Error::Invalid)
    };
    let [account, platform] = region.hosts();
    let mut post = |route, body: Value| {
        let body = body.to_string();
        let answer = read(
            account,
            route,
            http::Method::PostJson(body.as_bytes()),
            &headers,
        )?;
        match status(&answer) {
            0 | 2062 => Ok(answer),
            1004 => Err(Error::Unauthorized),
            _ => Err(Error::Unavailable),
        }
    };
    let user = post(USER, json!({}))?;
    let spaces = user["workspaces"].as_array().into_iter().flatten();
    let mut personal = spaces.filter(|space| space["workspace_type"] == 0);
    let (Some(space), None) = (personal.next(), personal.next()) else {
        return Err(Error::Unavailable);
    };
    let id = &space["workspace_id"];
    if !id.is_u64() && id.as_str().is_none_or(|id| id.trim().is_empty()) {
        return Err(Error::Unavailable);
    }
    let member = post(MEMBERSHIP, json!({"workspace_id": id}))?;
    let credits = [
        &member["op_credit_summary"]["total_remaining_amount"],
        &space["opcredit_balance"],
        &member["opcredit_balance"],
    ];
    let credits = credits.into_iter().find_map(amount);
    let credits = Amount::QuotaUnits(shown(credits.ok_or(Error::Unavailable)?).to_string());
    let mut rows = vec![meter("Credits", credits, None)];

    let either = |name| [&space[name], &member[name]].into_iter().find_map(word);
    let tier = either("token_plan_tier");
    let planned = tier.is_some()
        || [space, &member].map(|own| own["has_token_plan"] == true) != [false, false];
    let group = either("op_group_id").filter(|group| valid_id(group));
    if let Some(group) = group.as_deref().filter(|_| planned) {
        let headers = [headers[0], headers[1], ("X-Group-Id", group)];
        match read(platform, PLAN, http::Method::Get, &headers) {
            Err(Error::Unauthorized) => return Err(Error::Unauthorized),
            Ok(plan) if status(&plan) == 1004 => return Err(Error::Unauthorized),
            // The credits stand without the windows of the plan.
            Ok(plan) if status(&plan) == 0 => rows.extend(plan_rows(&plan)),
            _ => (),
        }
    }
    let plan = if planned {
        // Some answers only have the number of the plan.
        tier.filter(|tier| tier.contains(|letter: char| !letter.is_ascii_digit()))
    } else {
        word(&member["plan_name"]).or_else(|| Some("Free".into()))
    };
    let account = group.map(|group| {
        let parts = [&*format!("code:{}:{group}", region.name())];
        AccountIdentity::from_verified_parts(AccountProvider::MiniMax, &parts)
    });
    Ok(Snapshot {
        rows: identify(rows, account),
        observed: Utc::now(),
        spending_enabled: None,
        plan: plan.as_deref().and_then(plan_name),
        notices: Vec::new(),
        accounts: Vec::new(),
        name: None,
    })
}

fn status(body: &Value) -> i64 {
    number(&body["base_resp"]["status_code"]).map_or(0, |code| code as i64)
}

/// A name or a number that is used as one.
fn word(value: &Value) -> Option<String> {
    let word = match value {
        Value::Number(number) => number.to_string(),
        value => value.as_str()?.trim().to_owned(),
    };
    (!word.is_empty()).then_some(word)
}

/// Credits, which can be written as `1,250.5`.
fn amount(value: &Value) -> Option<f64> {
    let amount = word(value)?.replace(',', "").parse::<f64>().ok()?;
    (amount.is_finite() && amount >= 0.0).then_some(amount)
}

/// Unlike for an API key, the answer has the used share and the whole one.
fn plan_rows(body: &Value) -> Vec<Reading> {
    let models = [&body["data"]["model_remains"], &body["model_remains"]];
    let models = models.into_iter().find_map(Value::as_array);
    let models = models.map_or(&[][..], Vec::as_slice);
    let name = |row: &Value| {
        row["model_name"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase()
    };
    let is_video = |row: &Value| name(row).contains("video");
    let general = models.iter().find(|row| name(row) == "general");
    let general = general.or_else(|| models.iter().find(|row| !is_video(row)));
    let percent = |value: &Value| {
        let text = value.as_str().map(|text| text.trim().trim_end_matches('%'));
        text.map_or_else(|| number(value), |text| text.parse().ok())
    };
    let window = |label, row: &Value, [state, used, whole, reset]: [&str; 4]| {
        let whole = percent(&row[whole]).filter(|whole| *whole > 0.0);
        let share = percent(&row[used]).map(|used| used / whole.unwrap_or(100.0) * 100.0);
        let amount = if number(&row[state]) == Some(3.0) {
            Amount::Unlimited
        } else {
            Amount::Used(share?.clamp(0.0, 100.0))
        };
        Some(meter(label, amount, reset_at(&row[reset]).ok().flatten()))
    };
    let shared = general.into_iter().flat_map(|row| {
        let five_hours = [
            "current_interval_status",
            "current_interval_used_percent",
            "current_interval_total_percent",
            "end_time",
        ];
        let week = [
            "current_weekly_status",
            "current_weekly_used_percent",
            "current_weekly_total_percent",
            "weekly_end_time",
        ];
        [
            window("5-hour", row, five_hours),
            window("Weekly", row, week),
        ]
    });
    let video = models.iter().find(|row| {
        let all = number(&row["current_interval_total_count"]);
        is_video(row) && all.is_some_and(|all| all > 0.0)
    });
    let video = video.and_then(|row| {
        let counts = [
            "current_interval_status",
            "current_interval_used_count",
            "current_interval_total_count",
            "end_time",
        ];
        window("Video", row, counts)
    });
    shared.chain([video]).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(
        region: Region,
        [user, member, plan]: [Result<Value, u32>; 3],
    ) -> (Result<Snapshot, Error>, Vec<String>) {
        let mut asked = Vec::new();
        let result = check_with(
            "fixture-token",
            region,
            &AtomicBool::new(false),
            |host, route, method, headers| {
                assert_eq!(headers[0], ("Authorization", "Bearer fixture-token"));
                let body = match method {
                    http::Method::PostJson(body) | http::Method::PostText(body) => {
                        String::from_utf8(body.into()).unwrap()
                    }
                    http::Method::Get => headers[2].1.into(),
                };
                asked.push(format!("{host} {body}"));
                let answer = match route {
                    USER => &user,
                    MEMBERSHIP => &member,
                    PLAN => &plan,
                    _ => panic!("{route}"),
                };
                let answer = answer.as_ref().map_err(|code| http::Error::Status(*code))?;
                Ok(answer.to_string().into_bytes())
            },
        );
        (result, asked)
    }

    fn shown(snapshot: &Snapshot) -> Vec<String> {
        let rows = snapshot.rows.iter();
        rows.map(|row| format!("{} {:?}", row.label, row.amount))
            .collect()
    }

    #[test]
    fn credits_come_first_and_the_plan_adds_its_windows() {
        let user = || {
            Ok(json!({"base_resp": {"status_code": 0}, "workspaces": [
                {"workspace_type": 1, "workspace_id": "team"},
                {"workspace_type": 0, "workspace_id": 42, "op_group_id": "group-1",
                 "token_plan_tier": "max_plan", "opcredit_balance": "7"},
            ]}))
        };
        let member = || Ok(json!({"op_credit_summary": {"total_remaining_amount": "1,250.5"}}));
        let plan = || {
            Ok(json!({"base_resp": {"status_code": 0}, "model_remains": [
                {"model_name": "video-01", "current_interval_total_count": 4,
                 "current_interval_used_count": 1},
                {"model_name": "general", "current_interval_used_percent": "30%",
                 "current_interval_total_percent": 150, "end_time": 1_800_000_000_000_i64,
                 "current_weekly_status": 3},
            ]}))
        };
        let (read_all, asked) = read(Region::Global, [user(), member(), plan()]);
        let read_all = read_all.unwrap();
        assert_eq!(
            asked,
            [
                "agent.minimax.io {}",
                "agent.minimax.io {\"workspace_id\":42}",
                "platform.minimax.io group-1",
            ]
        );
        let credits = "Credits QuotaUnits(\"1250.5\")";
        assert_eq!(
            shown(&read_all),
            [
                credits,
                "5-hour Used(20.0)",
                "Weekly Unlimited",
                "Video Used(25.0)"
            ]
        );
        assert_eq!(read_all.plan.as_deref(), Some("Max Plan"));
        let end = read_all.rows[1].resets_at.unwrap();
        assert_eq!(end.timestamp(), 1_800_000_000);
        let account = |snapshot: &Snapshot| snapshot.rows[0].account.clone().unwrap();

        // Without the windows the credits stand, and a region is another account.
        let (china, asked) = read(Region::China, [user(), member(), Err(500)]);
        let china = china.unwrap();
        assert_eq!(shown(&china), [credits]);
        assert!(asked[2].starts_with("www.minimaxi.com "));
        assert_ne!(account(&china), account(&read_all));
        let (ended, _) = read(Region::Global, [user(), member(), Err(401)]);
        assert_eq!(ended, Err(Error::Unauthorized));
    }

    #[test]
    fn an_account_without_a_plan_asks_for_no_windows() {
        let space = json!({"workspace_type": 0, "workspace_id": "one", "opcredit_balance": 0});
        let user = json!({"workspaces": [space]});
        let (free, asked) = read(Region::Global, [Ok(user.clone()), Ok(json!({})), Err(500)]);
        let free = free.unwrap();
        assert_eq!(asked.len(), 2);
        assert_eq!(shown(&free), ["Credits QuotaUnits(\"0\")"]);
        assert_eq!(free.plan.as_deref(), Some("Free"));
        assert_eq!(free.rows[0].account, None);

        let refused = json!({"base_resp": {"status_code": 1004}});
        for (user, error) in [
            (refused, Error::Unauthorized),
            (
                json!({"base_resp": {"status_code": 1000}}),
                Error::Unavailable,
            ),
            (json!({"workspaces": []}), Error::Unavailable),
            (json!({"workspaces": [space, space]}), Error::Unavailable),
        ] {
            let (result, _) = read(Region::Global, [Ok(user), Ok(json!({})), Err(500)]);
            assert_eq!(result, Err(error));
        }
        let (unknown, _) = read(
            Region::Global,
            [
                Ok(json!({"workspaces": [{"workspace_type": 0, "workspace_id": 1}]})),
                Ok(json!({})),
                Err(500),
            ],
        );
        assert_eq!(unknown, Err(Error::Unavailable));
    }
}
