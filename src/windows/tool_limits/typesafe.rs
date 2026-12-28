//! Optional TypeSafe hourly usage imported alongside the console's billing response.

use super::Error;
use super::readings::{Amount, Snapshot, meter, typesafe_report};
use crate::windows::limit_readings::TypeSafeUsage;
use chrono::{DateTime, Datelike, Local, TimeDelta, Utc};
use serde::Deserialize;
use std::sync::Arc;

pub(super) const MAX_USAGE_BYTES: usize = 512 * 1024;
const INPUT_USD_PER_TOKEN: f64 = 0.042 / 1_000_000.0;
const MAX_SAFE_COUNT: u64 = (1 << 53) - 1;

#[derive(Deserialize)]
struct UsageReport {
    buckets: Vec<Bucket>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    day: String,
    input_tokens: u64,
    output_tokens: u64,
    requests: u64,
}

#[derive(Deserialize)]
pub(super) struct AccountsFixture {
    typesafe: AccountFixture,
}

#[derive(Deserialize)]
struct AccountFixture {
    billing: serde_json::Value,
    usage: serde_json::Value,
}

impl AccountsFixture {
    pub(super) fn read(self) -> Result<Snapshot, Error> {
        import(
            &self.typesafe.billing.to_string(),
            &self.typesafe.usage.to_string(),
            Utc::now(),
        )
    }
}

pub(super) fn import(
    billing: &str,
    usage: &str,
    observed: DateTime<Utc>,
) -> Result<Snapshot, Error> {
    if usage.len() > MAX_USAGE_BYTES {
        return Err(Error::TypeSafeUsage);
    }
    let mut snapshot = typesafe_report(billing, observed)?;
    let usage = usage.trim();
    if !usage.is_empty() {
        let totals = parse_usage(usage, observed)?;
        snapshot.rows.push(meter(
            "Tokens",
            Amount::TypeSafeTokens(Arc::new(totals)),
            None,
        ));
    }
    Ok(snapshot)
}

fn parse_usage(text: &str, observed: DateTime<Utc>) -> Result<TypeSafeUsage, Error> {
    let invalid = Error::TypeSafeUsage;
    let shape: serde_json::Value = serde_json::from_str(text).map_err(|_| invalid)?;
    if !shape["buckets"]
        .as_array()
        .is_some_and(|buckets| buckets.iter().all(serde_json::Value::is_object))
    {
        return Err(invalid);
    }
    drop(shape);
    let report: UsageReport = serde_json::from_str(text).map_err(|_| invalid)?;
    let today = observed.with_timezone(&Local).date_naive();
    let week_start = today
        .checked_sub_signed(TimeDelta::days(6))
        .ok_or(invalid)?;
    let month_start = today.with_day(1).ok_or(invalid)?;
    let (mut used_today, mut used_week, mut input, mut output, mut requests) =
        (0_u64, 0_u64, 0_u64, 0_u64, 0_u64);
    let add = |sum: &mut u64, value| -> Result<(), Error> {
        *sum = sum.checked_add(value).ok_or(invalid)?;
        Ok(())
    };
    for bucket in report.buckets {
        if [bucket.input_tokens, bucket.output_tokens, bucket.requests]
            .into_iter()
            .any(|count| count > MAX_SAFE_COUNT)
        {
            return Err(invalid);
        }
        if bucket.day.as_bytes().get(10) != Some(&b'T') {
            return Err(invalid);
        }
        let date = DateTime::parse_from_rfc3339(&bucket.day)
            .map_err(|_| invalid)?
            .with_timezone(&Local)
            .date_naive();
        let tokens = bucket.input_tokens + bucket.output_tokens;
        if date == today {
            add(&mut used_today, tokens)?;
        }
        if (week_start..=today).contains(&date) {
            add(&mut used_week, tokens)?;
        }
        if (month_start..=today).contains(&date) {
            add(&mut input, bucket.input_tokens)?;
            add(&mut output, bucket.output_tokens)?;
            add(&mut requests, bucket.requests)?;
        }
    }
    Ok(TypeSafeUsage {
        today: Some(used_today),
        week: Some(used_week),
        month: input.checked_add(output).ok_or(invalid)?,
        input: Some(input),
        output: Some(output),
        requests: Some(requests),
        estimate: Some(input as f64 * INPUT_USD_PER_TOKEN),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::{Value, json};

    const BILLING: &str = r#"{"billing":{"balance":4.98,"spent":0.01,"currency":"USD"}}"#;

    fn local(month: u32, day: u32, hour: u32) -> DateTime<Local> {
        let year = if month == 12 { 2026 } else { 2027 };
        Local
            .with_ymd_and_hms(year, month, day, hour, 0, 0)
            .unwrap()
    }

    fn bucket(day: DateTime<Local>, input: u64, output: u64, requests: u64) -> Value {
        json!({"day": day.to_rfc3339(), "inputTokens": input, "outputTokens": output, "requests": requests})
    }

    #[test]
    fn today_week_and_month_use_independent_local_calendar_boundaries() {
        let december = bucket(local(12, 31, 23), 1888, 249, 6);
        let january = local(1, 1, 0);
        let usage = json!({"buckets": [
            december, bucket(january, 1000, 10, 2), bucket(january, 50, 11, 2),
            bucket(local(12, 23, 12), 5000, 50, 9), bucket(local(1, 2, 0), 1200, 30, 4)
        ]});
        let observed = local(1, 1, 12).with_timezone(&Utc);
        let totals = parse_usage(&usage.to_string(), observed).unwrap();
        assert_eq!(totals.today, Some(1071));
        assert_eq!(totals.week, Some(3208));
        assert_eq!(totals.month, 1071);
        assert_eq!(totals.requests, Some(4));
        assert_eq!((totals.input, totals.output), (Some(1050), Some(21)));
        assert!((totals.estimate.unwrap() - 0.0000441).abs() < 1e-14);
    }

    #[test]
    fn a_realistic_paste_keeps_zero_usage_distinct_from_missing_usage() {
        let now = local(1, 25, 12);
        let observed = now.with_timezone(&Utc);
        let billing = import(BILLING, "", observed).unwrap();
        assert_eq!(billing.rows.len(), 2);
        let empty = import(BILLING, r#"{"buckets":[]}"#, observed).unwrap();
        assert_eq!(empty.rows.len(), 3);
        let Amount::TypeSafeTokens(empty) = &empty.rows[2].amount else {
            panic!("Expected zero usage")
        };
        assert_eq!(empty.today, Some(0));
        assert_eq!(empty.estimate, Some(0.0));

        let buckets = vec![bucket(now, 2000, 1000, 7); 750];
        let long = json!({"buckets": buckets}).to_string();
        assert!(long.len() > super::super::MAX_KEY_LENGTH);
        let imported = import(BILLING, &long, observed).unwrap();
        assert_eq!(&imported.rows[..2], &billing.rows);
        let Amount::TypeSafeTokens(usage) = &imported.rows[2].amount else {
            panic!("Expected hourly usage")
        };
        assert_eq!(usage.month, 2_250_000);
        assert_eq!(usage.requests, Some(5250));
        assert!((usage.estimate.unwrap() - 0.063).abs() < 1e-12);
    }

    #[test]
    fn invalid_counts_and_dates_cannot_replace_a_good_import() {
        let now = local(1, 1, 12);
        let observed = now.with_timezone(&Utc);
        let mut report = bucket(now, 4, 1, 1);
        for (field, value) in [
            ("day", json!("2027-01-01")),
            ("day", json!("2027-01-01 05:00:00+00:00")),
            ("inputTokens", json!("4")),
            ("outputTokens", json!(-1)),
            ("requests", json!(1.5)),
            ("requests", json!(MAX_SAFE_COUNT + 1)),
        ] {
            let original = std::mem::replace(&mut report[field], value);
            assert_eq!(
                import(BILLING, &json!({"buckets": [report]}).to_string(), observed),
                Err(Error::TypeSafeUsage)
            );
            report[field] = original;
        }
        let buckets = vec![bucket(now, MAX_SAFE_COUNT, MAX_SAFE_COUNT, 0); 2048];
        let overflow = json!({"buckets": buckets}).to_string();
        assert!(overflow.len() < MAX_USAGE_BYTES);
        assert_eq!(
            import(BILLING, &overflow, observed),
            Err(Error::TypeSafeUsage)
        );
        assert_eq!(
            import(BILLING, &" ".repeat(MAX_USAGE_BYTES + 1), observed),
            Err(Error::TypeSafeUsage)
        );
    }
}
