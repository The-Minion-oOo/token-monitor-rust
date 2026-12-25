use serde_json::Value;

use super::{Amount, Error, Reading, meter, number};
use crate::windows::currency::written;
use crate::windows::tool_limits::readings::{money, shown};

const TOOLS: [(&str, [&str; 2]); 2] = [
    ("Search this month", ["server-tool-search", "tool-search"]),
    ("Fetch this month", ["server-tool-fetch", "tool-fetch"]),
];

/// What the web tools cost in the asked days, in the currency with the most of it.
pub(in crate::windows::tool_limits::web) fn deepseek(
    body: &Value,
    [start, end]: [i64; 2],
) -> Result<Vec<Reading>, Error> {
    let zero = |value: &Value| number(value) == Some(0.0);
    let data = &body["data"]["biz_data"];
    if !zero(&body["code"]) || !zero(&body["data"]["biz_code"]) {
        return Err(Error::Unavailable);
    }
    if data["start"] != start || data["end"] != end {
        return Err(Error::Invalid);
    }
    let mut most: Option<(f64, &str, [f64; 2])> = None;
    for row in data["data"].as_array().ok_or(Error::Invalid)? {
        let currency = row["currency"].as_str().unwrap_or_default();
        let known = currency.len() == 3 && currency.bytes().all(|byte| byte.is_ascii_alphabetic());
        let lists = ["series", "function_series"].map(|name| row[name].as_array());
        if !known || lists.iter().all(Option::is_none) {
            continue;
        }
        let mut costs = [0.0; 2];
        for series in lists.into_iter().flatten().flatten() {
            let model = series["model"].as_str().unwrap_or_default();
            let Some(tool) = TOOLS.iter().position(|(_, names)| names.contains(&model)) else {
                continue;
            };
            for bucket in series["buckets"].as_array().ok_or(Error::Invalid)? {
                costs[tool] += number(&bucket["cost"]).ok_or(Error::Invalid)?;
            }
        }
        let total = costs.iter().sum();
        if most.is_none_or(|(known, ..)| total > known) {
            most = Some((total, currency, costs));
        }
    }
    let (_, currency, costs) = most.ok_or(Error::Unavailable)?;
    let currency = currency.to_ascii_uppercase();
    let rows = TOOLS.iter().zip(costs).map(|((label, _), cost)| {
        let cost = written(&currency, &money(shown(cost)));
        meter(*label, Amount::QuotaUnits(cost), None)
    });
    Ok(rows.collect())
}
