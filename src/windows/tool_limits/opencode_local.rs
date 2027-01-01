//! What the answers of OpenCode Go saved on this computer cost, measured against the limits of
//! its plan. It is an estimate for when opencode.ai gives no reading, because it knows nothing
//! about other devices. It is off until somebody turns it on, and it sends nothing.

use super::readings::{Amount, Reading, Snapshot, meter};
use super::{Error, sign_in};
use crate::transcripts::{opencode_costs, opencode_credentials};
use chrono::{DateTime, Datelike, Days, Months, TimeDelta, Utc};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The dollars OpenCode Go covers in five hours, a week and a month, from
/// <https://opencode.ai/docs/go/>.
const LIMITS: [f64; 3] = [12.0, 30.0, 60.0];
const SESSION: TimeDelta = TimeDelta::hours(5);

pub(super) fn check(cancel: &AtomicBool) -> Result<Snapshot, Error> {
    estimate(&sign_in::opencode_files(), Utc::now(), cancel)
}

fn estimate(files: &[PathBuf], now: DateTime<Utc>, cancel: &AtomicBool) -> Result<Snapshot, Error> {
    // The plan of a Console sign-in belongs to one member of an organization, and these files
    // don't say who made a message.
    if files.iter().any(|path| uses_the_console(path)) {
        return Err(Error::NoSignIn);
    }
    let cancelled = || cancel.load(Ordering::Relaxed);
    let read = files
        .iter()
        .filter_map(|path| opencode_costs(path, "opencode-go", cancelled));
    let read: Vec<_> = read.collect();
    if cancelled() || (read.is_empty() && !files.is_empty()) {
        return Err(Error::Unavailable);
    }
    let costs = read.into_iter().flatten().filter_map(|(at, cost)| {
        let at = DateTime::from_timestamp_millis(at)?;
        (at <= now).then_some((at, cost))
    });
    Ok(Snapshot {
        rows: windows(&costs.collect::<Vec<_>>(), now).ok_or(Error::NoSignIn)?,
        observed: now,
        spending_enabled: None,
        plan: Some("Go".into()),
        notices: Vec::new(),
        accounts: Vec::new(),
        name: None,
    })
}

fn uses_the_console(path: &Path) -> bool {
    let saved = opencode_credentials(path, ["opencode"]);
    let saved = saved.and_then(|[saved]| super::sign_in::document(saved?.as_bytes()).ok());
    saved.is_some_and(|saved| saved.0["type"] == "oauth")
}

/// The billing month begins at the day and time of the first message.
fn month(first: DateTime<Utc>, now: DateTime<Utc>) -> Option<[DateTime<Utc>; 2]> {
    let years = u32::try_from(now.year() - first.year()).ok()?;
    let months = (years * 12 + now.month()).checked_sub(first.month())?;
    let after = |months| first.checked_add_months(Months::new(months));
    if after(months)? > now {
        return Some([after(months.checked_sub(1)?)?, after(months)?]);
    }
    Some([after(months)?, after(months + 1)?])
}

fn windows(costs: &[(DateTime<Utc>, f64)], now: DateTime<Utc>) -> Option<Vec<Reading>> {
    let first = costs.iter().map(|(at, _)| *at).min()?;
    let session = now - SESSION;
    let recent = costs.iter().filter(|(at, _)| (session..now).contains(at));
    let oldest = recent.map(|(at, _)| *at).min().unwrap_or(now);
    let monday = Days::new(now.weekday().num_days_from_monday().into());
    let monday = (now.date_naive() - monday).and_hms_opt(0, 0, 0)?.and_utc();
    let week_end = monday + TimeDelta::days(7);
    let [begin, end] = month(first, now)?;
    let spans = [
        ("5-hour", [session, now], oldest + SESSION, 300.0),
        ("Weekly", [monday, week_end], week_end, 10_080.0),
        (
            "Monthly",
            [begin, end],
            end,
            (end - begin).num_minutes() as f64,
        ),
    ];
    let rows = spans.into_iter().zip(LIMITS);
    let rows = rows.map(|((label, [begin, end], reset, minutes), limit)| {
        let spent = costs.iter().filter(|(at, _)| (begin..end).contains(at));
        let spent: f64 = spent.map(|(_, cost)| cost).sum();
        let share = (spent / limit * 1000.0).round() / 10.0;
        let mut row = meter(label, Amount::Used(share.clamp(0.0, 100.0)), Some(reset));
        row.minutes = Some(minutes);
        row.spending_detail(format!("${spent:.2} used of ${limit:.2}"));
        row
    });
    Some(rows.collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcripts::write_fixture;
    use serde_json::{Value, json};

    #[test]
    fn the_windows_match_the_original_app() {
        let fixture = include_str!("../../../benchmarks/opencode_go_local_fixtures.json");
        let cases: Vec<Value> = serde_json::from_str(fixture).unwrap();
        for case in cases {
            let time = |value: &Value| value.as_str().unwrap().parse::<DateTime<Utc>>().unwrap();
            let costs = case["costs"].as_array().unwrap().iter();
            let costs = costs.map(|row| (time(&row[0]), row[1].as_f64().unwrap()));
            let rows = windows(&costs.collect::<Vec<_>>(), time(&case["now"])).unwrap();
            let expected = case["expected"].as_array().unwrap();
            assert_eq!(rows.len(), expected.len());
            for (row, expected) in rows.iter().zip(expected) {
                let name = &case["name"];
                let used = Amount::Used(expected["usedPercent"].as_f64().unwrap());
                assert_eq!(row.amount, used, "{name}");
                assert_eq!(row.resets_at, Some(time(&expected["resetsAt"])), "{name}");
                assert_eq!(row.minutes, expected["windowMinutes"].as_f64(), "{name}");
            }
        }
    }

    #[test]
    fn only_priced_answers_of_the_go_plan_count_and_nothing_with_a_console_sign_in() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("opencode.db");
        let now = Utc::now();
        let at = (now - TimeDelta::minutes(5)).timestamp_millis();
        let row = |id: u8, provider: &str, role: &str, cost: Value| {
            let data = json!({"providerID": provider, "role": role, "cost": cost, "time": {"created": at}});
            format!("INSERT INTO message VALUES ('{id}', 1, '{data}')")
        };
        let statements = [
            "CREATE TABLE message (id TEXT, time_created INTEGER, data TEXT)".to_owned(),
            row(1, "opencode-go", "assistant", json!(1.5)),
            row(2, "opencode-go", "assistant", json!("9")),
            row(3, "opencode-go", "user", json!(9)),
            row(4, "opencode", "assistant", json!(9)),
            row(5, "opencode-go", "assistant", json!(-9)),
            format!(
                "INSERT INTO message VALUES ('6', {at}, '{{\"providerID\":\"opencode-go\",\"role\":\"assistant\",\"cost\":1.5}}')"
            ),
            "INSERT INTO message VALUES ('7', 1, 'opencode-go')".to_owned(),
        ];
        let statements: Vec<_> = statements.iter().map(String::as_str).collect();
        write_fixture(&path, &statements);
        let files = [path.clone()];
        let idle = AtomicBool::new(false);
        let snapshot = estimate(&files, now, &idle).unwrap();
        assert_eq!(snapshot.rows[0].amount, Amount::Used(25.0));
        let detail = snapshot.rows[0].detail.as_deref();
        assert_eq!(detail, Some("$3.00 used of $12.00"));
        let stopped = estimate(&files, now, &AtomicBool::new(true));
        assert_eq!(stopped, Err(Error::Unavailable));
        assert_eq!(estimate(&[], now, &idle), Err(Error::NoSignIn));
        let other = root.path().join("opencode-other.db");
        std::fs::write(&other, "not a database").unwrap();
        assert_eq!(estimate(&[other], now, &idle), Err(Error::Unavailable));

        write_fixture(
            &path,
            &[
                "CREATE TABLE credential (id TEXT, integration_id TEXT, value TEXT, active INTEGER, time_created INTEGER)",
                "INSERT INTO credential VALUES ('1', 'opencode', '{\"type\":\"oauth\"}', 1, 1)",
            ],
        );
        assert_eq!(estimate(&files, now, &idle), Err(Error::NoSignIn));
    }
}
