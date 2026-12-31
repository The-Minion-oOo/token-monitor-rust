use crate::windows::limit_readings::Foot;
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{Amount, Error, Reading, meter, money, plan_name, quota, time, usd};

/// The answers one Cursor check collects. Only the summary is always there.
pub(in crate::windows::tool_limits::web) struct Cursor {
    pub summary: Value,
    pub info: Option<Value>,
    /// The Grok Bot allowance.
    pub sand: Option<Value>,
    pub requests: Option<Value>,
    pub prepaid: Option<Value>,
}

/// Dashboard answers write whole numbers as text and leave out zeros.
fn whole(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn instant(value: &Value) -> Option<DateTime<Utc>> {
    let millis = whole(value).filter(|millis| *millis > 0);
    millis
        .and_then(DateTime::from_timestamp_millis)
        .or_else(|| time(value))
}

fn percent(value: &Value) -> Option<f64> {
    value.as_f64().map(|used| used.clamp(0.0, 100.0))
}

/// Amounts of money in the summary are cents.
fn spent(label: &'static str, pool: &Value, reset: Option<DateTime<Utc>>) -> Option<Reading> {
    let used = pool["used"].as_f64().unwrap_or(0.0).max(0.0);
    let limit = pool["limit"].as_f64().filter(|limit| *limit > 0.0);
    if limit.is_none() && used <= 0.0 {
        return None;
    }
    let mut row = super::spent(label, used / 100.0);
    row.resets_at = reset;
    row.foot = limit.map(|limit| {
        let [used, limit] = [used, limit].map(|cents| format!("${:.2}", cents / 100.0));
        Foot::Lead(format!("{used} / {limit}"))
    });
    row.detail = limit.map(|limit| {
        let left = pool["remaining"].as_f64().unwrap_or(limit - used).max(0.0);
        format!(
            "{:.1}% of ${} · ${} remaining",
            used.min(limit) / limit * 100.0,
            money(limit / 100.0),
            money(left / 100.0)
        )
    });
    Some(row)
}

fn metered(label: &str, used: f64, reset: Option<DateTime<Utc>>) -> Reading {
    meter(label, Amount::Used(used), reset)
}

impl Cursor {
    /// Whether one pool covers every model. `None` when neither answer came.
    pub fn unified(&self) -> Option<bool> {
        let info = self.info.as_ref().map(|info| info["isMerged"] == true);
        info.or_else(|| Some(self.sand.as_ref()?["isUnified"] == true))
    }

    pub fn plan(&self) -> Option<String> {
        let member = self.summary["membershipType"].as_str().unwrap_or_default();
        match member.trim().to_ascii_lowercase().as_str() {
            "" => {
                let info = self.info.as_ref().filter(|_| self.unified() == Some(true));
                plan_name(info?["planInfo"]["planName"].as_str()?)
            }
            "pro+" | "pro_plus" => Some("Pro+".into()),
            "unified_ultra" => Some("Ultra".into()),
            member => plan_name(member),
        }
    }

    pub fn rows(&self) -> Result<Vec<Reading>, Error> {
        if !self.summary.is_object() {
            return Err(Error::Invalid);
        }
        let own = &self.summary["individualUsage"];
        let team = &self.summary["teamUsage"];
        let null = Value::Null;
        let info = self.info.as_ref().map_or(&null, |info| &info["planInfo"]);
        let reset =
            time(&self.summary["billingCycleEnd"]).or_else(|| instant(&info["billingCycleEnd"]));
        let unified = self.unified();
        let mut rows = Vec::new();
        match unified {
            Some(true) => rows.extend(self.included(&own["plan"], info, reset)),
            Some(false) => rows.extend(self.legacy(own, team, reset)),
            None => (),
        }
        if let Some(sand) = &self.sand
            && unified != Some(true)
            && sand["hasNonZeroIncludedLimit"] == true
            && let Some(used) = percent(&sand["usagePercent"])
        {
            let start = instant(&sand["currentPeriodStart"]);
            let end = instant(&sand["nextResetTimestampUtc"]);
            let mut row = metered("Grok Bot", used, end);
            let minutes = start
                .zip(end)
                .map(|(start, end)| (end - start).num_minutes());
            row.minutes = minutes
                .filter(|minutes| *minutes > 0)
                .map(|minutes| minutes as f64);
            rows.push(row);
        }
        rows.extend(spent("Team pool", &team["pooled"], reset));
        if unified == Some(true) {
            // A zero is left out of the answer.
            let cents = self.prepaid.as_ref().map(|paid| &paid["availableCents"]);
            let cents = cents.and_then(whole).filter(|cents| *cents > 0);
            rows.extend(cents.map(|cents| usd("Prepaid balance", cents as f64 / 100.0)));
        } else {
            let capped = |pool: &&Value| pool["limit"].as_f64().is_some_and(|limit| limit > 0.0);
            let used = |pool: &&Value| pool["used"].as_f64().is_some_and(|used| used > 0.0);
            let pools = [&own["onDemand"], &team["onDemand"]];
            let pool = pools.iter().find(|pool| capped(pool));
            let pool = pool.or_else(|| pools.iter().find(|pool| used(pool)));
            rows.extend(pool.and_then(|pool| spent("On-demand spend", pool, reset)));
        }
        if rows.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(rows)
    }

    /// The one pool of a unified plan. The monthly figure in the summary says nothing
    /// about a weekly pool.
    fn included(
        &self,
        plan: &Value,
        info: &Value,
        reset: Option<DateTime<Utc>>,
    ) -> Option<Reading> {
        let monthly = info["includedUsagePeriod"] == "INCLUDED_USAGE_PERIOD_MONTHLY";
        let sand = self.sand.as_ref().filter(|sand| sand["isUnified"] == true);
        let used = sand
            .and_then(|sand| percent(&sand["usagePercent"]))
            .or_else(|| total(plan).filter(|_| monthly))?;
        if monthly {
            return Some(metered("Included usage", used, reset));
        }
        let mut row = metered(
            "Included usage",
            used,
            instant(&info["includedUsageResetsAt"]),
        );
        row.minutes = Some(10_080.0);
        Some(row)
    }

    fn legacy(&self, own: &Value, team: &Value, reset: Option<DateTime<Utc>>) -> Vec<Reading> {
        let requests = self.requests.as_ref().and_then(|usage| {
            let model = ["gpt-4", "gpt4"]
                .into_iter()
                .find_map(|name| usage.get(name))?;
            let used = ["numRequestsTotal", "numRequests"]
                .into_iter()
                .find_map(|name| model[name].as_f64())?;
            let limit = model["maxRequestUsage"].as_f64()?;
            quota("Requests", used, limit, reset, "requests").ok()
        });
        if let Some(requests) = requests {
            return vec![requests];
        }
        let plan = &own["plan"];
        let pools: Vec<_> = [
            ("Cursor Models", "autoPercentUsed"),
            ("Other Models", "apiPercentUsed"),
        ]
        .into_iter()
        .filter_map(|(label, name)| Some(metered(label, percent(&plan[name])?, reset)))
        .collect();
        if !pools.is_empty() {
            return pools;
        }
        let share = |pool: &Value| {
            let limit = pool["limit"].as_f64().filter(|limit| *limit > 0.0)?;
            Some((pool["used"].as_f64()? / limit * 100.0).clamp(0.0, 100.0))
        };
        let overall = &own["overall"];
        let known = ["used", "limit", "remaining"]
            .iter()
            .any(|name| overall[*name].is_number());
        let used = total(plan)
            .or_else(|| share(overall))
            .or_else(|| share(&team["pooled"]));
        let row = used.filter(|_| known);
        row.map(|used| metered("Overall", used, reset))
            .into_iter()
            .collect()
    }
}

fn total(plan: &Value) -> Option<f64> {
    percent(&plan["totalPercentUsed"]).or_else(|| {
        let limit = plan["limit"].as_f64().filter(|limit| *limit > 0.0)?;
        Some((plan["used"].as_f64()? / limit * 100.0).clamp(0.0, 100.0))
    })
}
