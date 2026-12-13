use std::borrow::Cow;

use serde_json::Value;

use super::{Amount, Error, Reading, field, meter, number};

pub(in crate::windows::tool_limits::web) fn workbuddy(
    body: &Value,
    page_size: usize,
) -> Result<Vec<Reading>, Error> {
    if let Some(code) = body.get("code") {
        match number(code) {
            Some(0.0 | 200.0) => (),
            Some(401.0) => return Err(Error::Unauthorized),
            Some(403.0) => return Err(Error::Forbidden),
            Some(429.0) => return Err(Error::Throttled),
            _ => return Err(Error::Unavailable),
        }
    }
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
        if !status.is_null() && number(status).ok_or(Error::Invalid)? != 0.0 {
            continue;
        }
        for (known, keys) in identities.iter_mut().zip([
            ["AccountId", "accountId"],
            ["UserId", "userId"],
            ["Uid", "uid"],
            ["TenantId", "tenantId"],
        ]) {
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
    row.detail = Some(format!(
        "{used_credits} of {total_credits} credits used · {remaining_credits} remaining"
    ));
    Ok(vec![row])
}
