use std::borrow::Cow;

use chrono::Utc;
use serde_json::Value;

use super::super::verified_provider_id;
use super::{Amount, DateTime, Error, Reading, field, meter, milliseconds, number, time};
use crate::windows::hub_receiver::{AccountIdentity, AccountProvider};
use crate::windows::limit_readings::Credits;
use crate::windows::tool_limits::readings::{identify, shown};

const ID_FIELDS: [[&str; 2]; 4] = [
    ["AccountId", "accountId"],
    ["UserId", "userId"],
    ["Uid", "uid"],
    ["TenantId", "tenantId"],
];

fn account_candidate(package: &Value) -> Option<&Value> {
    ID_FIELDS.iter().flatten().find_map(|key| {
        package
            .get(key)
            .filter(|value| !value.is_null() && value.as_str() != Some(""))
    })
}

fn aliases_disagree(package: &Value, keys: [&str; 2]) -> bool {
    let [first, second] = keys.map(|key| {
        package
            .get(key)
            .filter(|value| !value.is_null() && value.as_str() != Some(""))
    });
    match (first, second) {
        (Some(first), Some(second)) => verified_provider_id(first) != verified_provider_id(second),
        _ => false,
    }
}

fn accepted(body: &Value) -> Result<(), Error> {
    match body.get("code").map(number) {
        None | Some(Some(0.0 | 200.0)) => Ok(()),
        Some(Some(401.0)) => Err(Error::Unauthorized),
        Some(Some(403.0)) => Err(Error::Forbidden),
        Some(Some(429.0)) => Err(Error::Throttled),
        Some(_) => Err(Error::Unavailable),
    }
}

/// What one member used of an enterprise plan. A limit of -1 means there is none.
pub(in crate::windows::tool_limits::web) fn workbuddy_enterprise(
    body: &Value,
) -> Result<Vec<Reading>, Error> {
    accepted(body)?;
    let usage = ["/data/data", "/data", "/Data", ""]
        .into_iter()
        .filter_map(|path| body.pointer(path))
        .find(|usage| usage.is_object())
        .ok_or(Error::Invalid)?;
    let amount = |names| number(field(usage, names)).ok_or(Error::Invalid);
    let limit = amount(&["limitNum", "limit_num"])?;
    let used = amount(&["credit", "used", "usedNum", "used_num"])?;
    if used < 0.0 || (limit < 0.0 && limit != -1.0) {
        return Err(Error::Invalid);
    }
    let reset = field(usage, &["cycleResetTime", "cycle_reset_time"]);
    let reset = match number(reset) {
        Some(at) => milliseconds(at).and_then(DateTime::from_timestamp_millis),
        None => time(reset),
    };
    let mut row = if limit == -1.0 {
        let mut row = meter("Enterprise credits", Amount::Unlimited, reset);
        row.detail = Some(format!("{} credits used", shown(used)));
        return Ok(vec![row]);
    } else if limit == 0.0 {
        let none = Amount::Balance {
            currency: "Credits".into(),
            total: "0".into(),
        };
        meter("Enterprise credits", none, reset)
    } else {
        let used = Amount::Used(used.min(limit) / limit * 100.0);
        meter("Enterprise credits", used, reset)
    };
    row.detail = Some(format!(
        "{} of {} credits used · {} remaining",
        shown(used),
        shown(limit),
        shown((limit - used).max(0.0))
    ));
    row.credits = (limit > 0.0).then_some(Credits {
        used,
        limit,
        left: (limit - used).max(0.0),
    });
    Ok(vec![row])
}

/// When a used-up package expires. A cycle can end before its package, so it comes last.
fn package_end(package: &Value) -> Option<DateTime<Utc>> {
    [
        "PackageEndTime",
        "DeductionEndTime",
        "ExpiredTime",
        "CycleEndTime",
    ]
    .iter()
    .filter_map(|key| package.get(key))
    .find_map(|value| {
        let text = value.as_str().unwrap_or_default().trim();
        match number(value) {
            Some(at) => milliseconds(at).and_then(DateTime::from_timestamp_millis),
            // Text without a zone is in China Standard Time, and a date alone is all of that day.
            None => ["", "+08:00", "T23:59:59.999+08:00"]
                .into_iter()
                .find_map(|rest| time(&format!("{text}{rest}").into())),
        }
        .filter(|end| end.timestamp_millis() > 0)
    })
}

pub(in crate::windows::tool_limits::web) fn workbuddy(
    body: &Value,
    page_size: usize,
    international: bool,
    now: DateTime<Utc>,
) -> Result<Vec<Reading>, Error> {
    accepted(body)?;
    let mut candidates = [
        "",
        "/data",
        "/data/data",
        "/data/Response/Data",
        "/data/data/Response/Data",
        "/Response/Data",
        "/data/response/data",
        "/response/data",
    ]
    .into_iter()
    .filter_map(|path| {
        let container = body.pointer(path)?;
        Some((
            path,
            field(container, &["Accounts", "accounts"]).as_array()?,
        ))
    });
    let (path, packages) = candidates.next().ok_or(Error::Invalid)?;
    if candidates.next().is_some() || packages.len() > page_size {
        return Err(Error::Invalid);
    }
    let mut confirmed_complete = false;
    let ancestors = std::iter::successors(Some(path), |path| {
        path.rsplit_once('/').map(|(parent, _)| parent)
    });
    for envelope in ancestors.filter_map(|path| body.pointer(path)) {
        let total_count = field(envelope, &["TotalCount", "totalCount", "Total", "total"]);
        let more = field(envelope, &["HasMore", "hasMore"]);
        let page = field(envelope, &["PageNumber", "pageNumber"]);
        if (!more.is_null() && more != false)
            || (!total_count.is_null() && number(total_count) != Some(packages.len() as f64))
            || (!page.is_null() && number(page) != Some(1.0))
        {
            return Err(Error::Unavailable);
        }
        confirmed_complete |= more == false || !total_count.is_null();
    }
    if packages.len() == page_size && !confirmed_complete {
        return Err(Error::Unavailable);
    }

    let first_response_id = packages
        .iter()
        .find_map(|package| {
            account_candidate(package)
                .filter(|id| !id.as_str().is_some_and(|id| id.trim().is_empty()))
        })
        .and_then(verified_provider_id);
    let mut corroborated = false;
    let mut ambiguous = false;
    let mut identities = [None, None, None, None];
    let mut total_credits = 0.0;
    let mut used_credits = 0.0;
    let mut remaining_credits = 0.0;
    let mut active = false;
    for package in packages {
        if !package.is_object() {
            return Err(Error::Invalid);
        }
        let status = field(package, &["Status", "status"]);
        // A used-up package keeps counting until it expires. Otherwise the meter would drop.
        let used_up = !status.is_null()
            && match number(status).ok_or(Error::Invalid)? {
                0.0 => false,
                3.0 if package_end(package).is_none_or(|end| end >= now) => true,
                _ => continue,
            };
        if let Some(value) = account_candidate(package) {
            let id = verified_provider_id(value);
            if id.is_some() && id == first_response_id {
                corroborated = true;
            } else {
                ambiguous = true;
            }
        }
        for (known, keys) in identities.iter_mut().zip(ID_FIELDS) {
            ambiguous |= aliases_disagree(package, keys);
            let value = field(package, &keys);
            let id = match value {
                Value::Null => continue,
                Value::String(id) if id.trim().is_empty() => continue,
                Value::String(id) => Cow::Borrowed(id.trim()),
                Value::Number(id) => Cow::Owned(id.to_string()),
                _ => return Err(Error::Invalid),
            };
            if known.as_ref().is_some_and(|prior| prior != &id) {
                return Err(Error::Forbidden);
            }
            *known = Some(id);
        }
        let total = number(field(
            package,
            &["CycleCapacitySizePrecise", "cycleCapacitySizePrecise"],
        ))
        .filter(|value| *value >= 0.0)
        .ok_or(Error::Invalid)?;
        if used_up {
            active = true;
            total_credits += total;
            used_credits += total;
            continue;
        }
        let remaining = number(field(
            package,
            &["CycleCapacityRemainPrecise", "cycleCapacityRemainPrecise"],
        ))
        .filter(|value| *value >= 0.0)
        .ok_or(Error::Invalid)?
        .min(total);
        let explicit_used = field(
            package,
            &["CycleCapacityUsedPrecise", "cycleCapacityUsedPrecise"],
        );
        let used = if explicit_used.is_null() {
            total - remaining
        } else {
            number(explicit_used)
                .filter(|value| *value >= 0.0)
                .ok_or(Error::Invalid)?
                .min(total)
        };
        active = true;
        total_credits += total;
        used_credits += used;
        remaining_credits += remaining;
    }
    if !active {
        return Ok(Vec::new());
    }
    if ![total_credits, used_credits, remaining_credits]
        .into_iter()
        .all(f64::is_finite)
    {
        return Err(Error::Invalid);
    }
    let amount = if total_credits == 0.0 {
        Amount::Balance {
            currency: "Credits".into(),
            total: "0".into(),
        }
    } else {
        Amount::Used(used_credits.min(total_credits) / total_credits * 100.0)
    };
    let mut row = meter("Personal credits", amount, None);
    let [used, total, left] = [used_credits, total_credits, remaining_credits].map(shown);
    row.detail = Some(format!("{used} of {total} credits used · {left} remaining"));
    row.credits = (total_credits > 0.0).then_some(Credits {
        used: used_credits,
        limit: total_credits,
        left: remaining_credits,
    });
    // Javis picks the first response ID. An expired package cannot establish
    // that identity unless a current package confirms it.
    let account = first_response_id
        .filter(|_| corroborated && !ambiguous)
        .map(|id| {
            let realm = if international { "ai:" } else { "" };
            AccountIdentity::from_verified_parts(
                AccountProvider::WorkBuddy,
                &[&format!("{realm}account:{id}")],
            )
        });
    Ok(identify(vec![row], account))
}
