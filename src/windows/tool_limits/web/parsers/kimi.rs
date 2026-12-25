use serde_json::{Value, json};

use super::{Error, Reading, field, number};
use crate::windows::tool_limits::readings;

fn data(body: &Value) -> &Value {
    body.get("data")
        .filter(|data| data.is_object())
        .unwrap_or(body)
}

/// The windows of the Kimi Code console. `usage` counts first. `plan` adds the shared month and
/// the windows `usage` doesn't have.
pub(in crate::windows::tool_limits::web) fn kimi(
    usage: &Value,
    plan: &Value,
) -> Result<Vec<Reading>, Error> {
    let scopes = data(usage)["usages"].as_array();
    let coding = scopes.and_then(|scopes| {
        let mut scopes = scopes.iter();
        scopes.find(|scope| scope["scope"] == "FEATURE_CODING")
    });
    let coding = coding.unwrap_or(&Value::Null);
    let plan = data(plan);
    let mut limits = coding["limits"].as_array().cloned().unwrap_or_default();
    for (name, hours) in [("5h", 5), ("7d", 7 * 24)] {
        let names = [
            "ratelimitCode",
            "ratelimit_code_",
            "ratelimit",
            "ratelimit_",
        ];
        let names = names.map(|start| format!("{start}{name}"));
        let row = field(plan, &names.each_ref().map(String::as_str));
        let ratio = number(field(row, &["ratio", "usedRatio", "used_ratio"]));
        if let Some(ratio) = ratio.filter(|_| row["enabled"] != false) {
            let mut row = row.clone();
            row["percent"] = json!(ratio * 100.0);
            limits.push(json!({
                "window": {"duration": hours, "timeUnit": "hour"}, "detail": row,
            }));
        }
    }
    let month = field(plan, &["subscriptionBalance", "subscription_balance"]);
    let own = |name: &str, own: &str| {
        let text = month[name].as_str().unwrap_or_default().trim();
        text.is_empty() || text == own
    };
    let mut pools = json!({});
    if own("feature", "FEATURE_OMNI") && own("type", "SUBSCRIPTION") {
        let ratio = |names: &[&str]| number(field(month, names));
        pools = json!({
            "limit_month_total": {
                "used_ratio": ratio(&["amountUsedRatio", "amount_used_ratio"]),
                "reset_time": field(month, &["expireTime", "expire_time"]),
            },
            "limit_month_code": {
                "used_ratio": ratio(&["kimiCodeUsedRatio", "kimi_code_used_ratio"]),
            },
        });
    }
    // The shape of the answer to an API key.
    readings::kimi(&json!({"usage": coding["detail"], "limits": limits, "usages": pools}))
}
