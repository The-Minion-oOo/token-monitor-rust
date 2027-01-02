use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};

use super::{
    Error, MAX_KEY_LENGTH, cli,
    readings::{Amount, Reading, Snapshot, meter, plan_name, spent},
};
use crate::windows::limit_readings::{End, Foot};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// What Kiro says when nobody is signed in.
const SIGNED_OUT: [&str; 5] = [
    "not logged in",
    "login required",
    "failed to initialize auth portal",
    "kiro-cli login",
    "oauth error",
];

/// Asks the installed Kiro, which uses its own sign-in.
pub(super) fn check(cancel: &AtomicBool) -> Result<Snapshot, Error> {
    let exe = executable().ok_or(Error::MissingCli)?;
    read(Utc::now(), |engine| {
        let mut command = cli::command(&exe, &["KIRO_"])?;
        command.args(["chat", "--no-interactive"]).args(engine);
        command.arg("/usage").env("TERM", "xterm-256color");
        // It can end with an error after a whole report.
        cli::run_with(command, Duration::from_secs(20), cancel, cli::Run::Whole)
    })
}

fn executable() -> Option<PathBuf> {
    let installed = [("LOCALAPPDATA", "Programs/Kiro"), ("ProgramFiles", "Kiro")];
    let installed = installed.into_iter().filter(|_| cfg!(windows));
    let mut installed = installed.filter_map(|(root, folder)| {
        let root = PathBuf::from(std::env::var_os(root)?);
        Some(root.join(folder).join("kiro-cli.exe"))
    });
    cli::executable("kiro-cli").or_else(|| installed.find(|exe| exe.is_file()))
}

/// The engine is always named, because the newest one takes `/usage` for a question to the
/// model, which costs credits.
fn read(
    now: DateTime<Utc>,
    run: impl Fn(&[&str]) -> Result<Vec<u8>, Error>,
) -> Result<Snapshot, Error> {
    let run = |engine: &[&str]| run(engine).map(|text| plain(&String::from_utf8_lossy(&text)));
    let mut report = run(&["--agent-engine=v2"])?;
    // Only a version from before there was a choice doesn't know it.
    let unknown = |line: &str| {
        let line = line.strip_prefix("error: ").unwrap_or_default();
        [
            "unexpected argument",
            "unrecognized option",
            "unknown option",
        ]
        .iter()
        .filter_map(|error| line.strip_prefix(error))
        .any(|name| {
            name.trim_start_matches([' ', '\'', '"'])
                .starts_with("--agent-engine")
        })
    };
    if report.lines().any(unknown) {
        report = run(&[])?;
    }
    let short = |line: &str| line.starts_with("Plan:") && line.contains("usage breakdown");
    if report.lines().any(short) && !report.contains(" covered in plan)") {
        report = run(&["--agent-engine=v1", "--legacy-ui"])?;
    }
    let text = report.to_lowercase();
    if SIGNED_OUT.iter().any(|sign| text.contains(sign)) {
        return Err(Error::CliSignedOut);
    }
    let mut snapshot = import(&report, now)?;
    snapshot.notices.clear();
    Ok(snapshot)
}

/// The text without the colors and other commands for a terminal.
fn plain(output: &str) -> String {
    let mut text = String::with_capacity(output.len());
    let mut rest = output.chars().peekable();
    while let Some(ch) = rest.next() {
        match ch {
            '\u{1b}' => match rest.next() {
                Some('[') => _ = rest.find(|ch| ('@'..='~').contains(ch)),
                // A title or a link ends with a bell or with another escape and a backslash.
                Some(']') => {
                    while let Some(ch) = rest.next() {
                        if ch == '\u{7}' || (ch == '\u{1b}' && rest.next().is_some()) {
                            break;
                        }
                    }
                }
                _ => (),
            },
            '\r' => text.push('\n'),
            ch if ch.is_control() && !matches!(ch, '\n' | '\t') => (),
            ch => text.push(ch),
        }
    }
    text
}

pub(super) fn import(report: &str, observed: DateTime<Utc>) -> Result<Snapshot, Error> {
    if report.len() > MAX_KEY_LENGTH
        || report
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(Error::KiroReport);
    }
    let (mut heading, mut plan) = (false, None);
    let mut credits = None;
    let mut reset_text = None;
    for raw in report.lines() {
        let line = raw.trim_matches([' ', '\t', '┃', '│', '|']);
        let plan_header = line.starts_with("KIRO ")
            || (line.starts_with("Estimated Usage")
                && line
                    .split('|')
                    .next_back()
                    .is_some_and(|part| part.trim_start().starts_with("KIRO ")));
        if plan_header && std::mem::replace(&mut heading, true) {
            return Err(Error::KiroReport);
        }
        if plan_header && let Some((_, name)) = line.rsplit_once("KIRO ") {
            let name = name.split(['┃', '│', '|']).next().unwrap_or_default();
            plan = plan_name(&name.trim().to_lowercase());
        }
        let credit_line = line.split_once('(').filter(|(prefix, body)| {
            matches!(prefix.trim(), "" | "Credits") && body.contains(" covered in plan)")
        });
        if let Some((_, body)) = credit_line {
            if !heading {
                return Err(Error::KiroReport);
            }
            let (counts, suffix) = body
                .split_once(" covered in plan)")
                .ok_or(Error::KiroReport)?;
            let (used, total) = counts.split_once(" of ").ok_or(Error::KiroReport)?;
            if suffix.contains(" covered in plan)")
                || credits
                    .replace((credit_count(used)?, credit_count(total)?))
                    .is_some()
            {
                return Err(Error::KiroReport);
            }
        }
        if heading
            && (plan_header || credit_line.is_some() || line.starts_with('█'))
            && let Some((_, token)) = line.split_once("resets on ")
        {
            let value = token
                .split(|ch: char| !ch.is_ascii_digit() && !matches!(ch, '/' | '-'))
                .next()
                .unwrap_or_default();
            if reset_text
                .replace(value)
                .is_some_and(|previous| previous != value)
            {
                return Err(Error::KiroReport);
            }
        }
    }
    let (used, total) = credits
        .filter(|(_, total)| *total > 0.0)
        .ok_or(Error::KiroReport)?;
    if !heading {
        return Err(Error::KiroReport);
    }
    let reset = reset_text
        .map(|text| reset_date(text, observed.date_naive()))
        .transpose()?;
    let mut row = meter(
        "Included plan credits",
        Amount::Used(used.min(total) / total * 100.0),
        reset,
    );
    row.foot = Some(Foot::Count { used, limit: total });
    row.detail = Some(format!("{used} of {total} credits used"));
    let rows = [Some(row), bonus(report, observed), overage(report)];
    Ok(Snapshot {
        rows: rows.into_iter().flatten().collect(),
        observed,
        spending_enabled: None,
        plan,
        notices: vec!["Imported from the pasted report."],
        accounts: Vec::new(),
        name: None,
    })
}

/// Credits that go after some days, such as `Bonus credits: 5.00/10 credits used, expires in 7
/// days`. A frame can put the numbers on the next line.
fn bonus(report: &str, observed: DateTime<Utc>) -> Option<Reading> {
    let (_, text) = report.split_once("Bonus credits")?;
    let (before, after) = text.split_once('/')?;
    let part = |ch: char| !ch.is_ascii_digit() && !matches!(ch, '.' | ',');
    if before.contains(char::is_alphabetic) {
        return None;
    }
    let used = credit_count(before.rsplit(part).next()?).ok()?;
    let total = credit_count(after.split(part).next()?.trim_end_matches([',', '.'])).ok()?;
    let share = used / Some(total).filter(|total| *total > 0.0)? * 100.0;
    let days = after.split_once("expires in ").and_then(|(_, days)| {
        let (days, unit) = days.split_once(' ')?;
        let days = days.parse().ok().filter(|_| unit.starts_with("day"))?;
        observed.checked_add_days(Days::new(days))
    });
    let mut row = meter("Bonus", Amount::Used(share.min(100.0)), days);
    row.end = End::Expiry;
    row.foot = Some(Foot::Count { used, limit: total });
    row.detail = Some(format!("{used} of {total} credits used"));
    Some(row)
}

/// What was used beyond the plan, if that is paid for. The report gives the credits as
/// `Credits used: 12.5` and their price as `Est. cost: $0.50 USD`.
fn overage(report: &str) -> Option<Reading> {
    let after = |name: &str| Some(report.split_once(name)?.1.trim_start());
    let on = after("Overages:")?.get(..7)?;
    if !on.eq_ignore_ascii_case("enabled") {
        return None;
    }
    let amount = |text: &str| {
        let text = text.trim_start_matches(['$', ' ']);
        let end = text.find(|ch: char| !ch.is_ascii_digit() && !matches!(ch, '.' | ','));
        credit_count(&text[..end.unwrap_or(text.len())]).ok()
    };
    let cost = after("Est. cost:").or_else(|| after("Est cost:"));
    let used = after("Credits used:").and_then(amount);
    let used = used.map(|used| format!("{used} credits used"));
    let mut row = match cost.and_then(amount) {
        Some(cost) => spent("Overage", cost),
        None => {
            let mut row = meter("Overage", Amount::QuotaUnits("—".into()), None);
            used.as_ref()?;
            row.note_only = true;
            row
        }
    };
    row.detail = used;
    Some(row)
}

fn credit_count(value: &str) -> Result<f64, Error> {
    let value = value.trim();
    if value.contains(',') {
        let (whole, _) = value.split_once('.').unwrap_or((value, ""));
        let mut chunks = whole.split(',');
        if !chunks
            .next()
            .is_some_and(|part| (1..=3).contains(&part.len()))
            || chunks.any(|part| part.len() != 3)
            || value[whole.len()..].contains(',')
        {
            return Err(Error::KiroReport);
        }
    }
    if !value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b','))
    {
        return Err(Error::KiroReport);
    }
    value
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|count| count.is_finite())
        .ok_or(Error::KiroReport)
}

fn reset_date(text: &str, today: NaiveDate) -> Result<DateTime<Utc>, Error> {
    let date = if let Some((month, day)) = text.split_once('/') {
        let month = month.parse::<u32>().map_err(|_| Error::KiroReport)?;
        let day = day.parse::<u32>().map_err(|_| Error::KiroReport)?;
        let this_year = NaiveDate::from_ymd_opt(today.year(), month, day);
        let early_next_year =
            NaiveDate::from_ymd_opt(today.year() + 1, month, day).filter(|date| {
                today
                    .checked_add_days(Days::new(45))
                    .is_some_and(|horizon| *date <= horizon)
            });
        early_next_year.or(this_year).ok_or(Error::KiroReport)?
    } else {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| Error::KiroReport)?
    };
    date.and_hms_opt(0, 0, 0)
        .map(|time| time.and_utc())
        .ok_or(Error::KiroReport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const REPORTS: &str = include_str!("../../../benchmarks/kiro_usage_report_fixtures.json");

    #[test]
    fn kiro_import_uses_credit_counts_and_utc_calendar_dates() {
        let fixture: Value = serde_json::from_str(REPORTS).unwrap();
        let observed = "2026-12-15T12:00:00Z".parse().unwrap();
        for (name, percent, detail) in [
            ("estimated", 4.375, "43.75 of 1000 credits used"),
            ("legacy", 0.0, "0 of 50 credits used"),
        ] {
            let snapshot = import(fixture[name].as_str().unwrap(), observed).unwrap();
            assert_eq!(snapshot.rows.len(), 1);
            assert_eq!(snapshot.rows[0].amount, Amount::Used(percent));
            assert_eq!(snapshot.rows[0].detail.as_deref(), Some(detail));
            assert_eq!(
                snapshot.rows[0].resets_at,
                Some("2027-01-01T00:00:00Z".parse().unwrap())
            );
        }
        let decimal = fixture["estimated"]
            .as_str()
            .unwrap()
            .replace("1000", "1,000");
        assert_eq!(
            import(&decimal, observed).unwrap().rows[0].amount,
            Amount::Used(4.375)
        );
    }

    #[test]
    fn bonus_credits_expire_instead_of_starting_again() {
        let fixture: Value = serde_json::from_str(REPORTS).unwrap();
        let estimated = fixture["estimated"].as_str().unwrap();
        let observed = "2026-12-15T12:00:00Z".parse().unwrap();
        let bonus = |text: &str| {
            let snapshot = import(&format!("{estimated}\n{text}"), observed).unwrap();
            let mut rows = snapshot.rows.into_iter().skip(1);
            rows.next().map(|own| (own.amount, own.resets_at, own.end))
        };
        let seven = Some("2026-12-22T12:00:00Z".parse().unwrap());
        let expected = Some((Amount::Used(50.0), seven, End::Expiry));
        for text in [
            "Bonus credits: 5.00/10 credits used, expires in 7 days",
            "┃ Bonus credits:     ┃\n┃ 5/10 credits used, expires in 7 days  ┃",
        ] {
            assert_eq!(bonus(text), expected);
        }
        let open = Some((Amount::Used(50.0), None, End::Expiry));
        assert_eq!(bonus("Bonus credits: 5/10"), open);
        for text in [
            "Bonus credits: none, see a/b",
            "Bonus credits: 5/0",
            "5/10 credits used",
        ] {
            assert_eq!(bonus(text), None);
        }
    }

    #[test]
    fn paid_credits_beyond_the_plan_have_a_row_while_they_are_allowed() {
        let text = "Overages: Enabled billed at $0.04 per request\n\
            Credits used: 12.50\nEst. cost: $0.50 USD";
        let row = overage(text).unwrap();
        let cost = Amount::Spent {
            currency: "USD".into(),
            total: "0.50".into(),
        };
        assert_eq!(
            (row.amount, row.detail.unwrap()),
            (cost, "12.5 credits used".into())
        );
        assert!(
            overage("Overages: Enabled\nCredits used: 3")
                .unwrap()
                .note_only
        );
        for text in [
            "Overages: Enabled",
            "Overages: Disabled\nCredits used: 1\nEst. cost: $1 USD",
            "Credits used: 1\nEst. cost: $1 USD",
        ] {
            assert_eq!(overage(text), None);
        }
    }

    #[test]
    fn kiro_is_asked_with_an_engine_that_knows_the_command() {
        let now = DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap();
        let reports: Value = serde_json::from_str(REPORTS).unwrap();
        let estimated = reports["estimated"].as_str().unwrap();
        let colored = estimated.replace("Credits", "\u{1b}[1;32mCredits\u{1b}[0m");
        let colored = format!("\u{1b}]0;kiro\u{7}⠋ Loading\r\n{colored}");
        let read = |answers: &[(&str, &str)]| {
            let asked = std::cell::RefCell::new(Vec::new());
            let result = read(now.to_utc(), |engine| {
                let engine = engine.join(" ");
                let answer = answers.iter().find(|(own, _)| *own == engine);
                asked.borrow_mut().push(engine);
                Ok(answer.expect("a known engine").1.into())
            });
            (
                result.map(|own| own.rows[0].detail.clone()),
                asked.into_inner(),
            )
        };
        let credits = Ok(Some("43.75 of 1000 credits used".into()));
        let (v2, v1) = ("--agent-engine=v2", "--agent-engine=v1 --legacy-ui");
        assert_eq!(read(&[(v2, &colored)]), (credits.clone(), vec![v2.into()]));
        let short = "Plan: KIRO PRO | 2 usage breakdowns";
        assert_eq!(
            read(&[(v2, short), (v1, estimated)]),
            (credits.clone(), vec![v2.into(), v1.into()])
        );
        let older = "error: unexpected argument '--agent-engine' found\n\nUsage: kiro-cli";
        assert_eq!(
            read(&[(v2, older), ("", estimated)]),
            (credits, vec![v2.into(), String::new()])
        );
        // Nothing else is a reason to leave the engine out.
        for (answer, error) in [
            ("error: network", Error::KiroReport),
            ("", Error::KiroReport),
            (
                "You are not logged in, run kiro-cli login",
                Error::CliSignedOut,
            ),
        ] {
            assert_eq!(read(&[(v2, answer)]), (Err(error), vec![v2.into()]));
        }
    }

    #[test]
    fn kiro_import_refuses_ambiguous_or_missing_credits() {
        let fixture: Value = serde_json::from_str(REPORTS).unwrap();
        let observed = "2026-12-15T12:00:00Z".parse().unwrap();
        let original = fixture["estimated"].as_str().unwrap();
        for report in [
            fixture["model_reply"].as_str().unwrap().to_owned(),
            "Plan: KIRO POWER | 1 usage breakdowns\nCurrent session used 0.04 credits.".into(),
            "Credits (90 of 100 covered in plan)\nEstimated Usage | resets on 2027-01-01 | KIRO PRO".into(),
            original.replace("1000", "10,00"),
            original.replace("1000", "0"),
            original.replace("2027-01-01", "2027-02-30"),
            format!("{original}\nCredits (2.25 of 1000 covered in plan), 0.2%"),
            format!("{original}\n{}\n{original}", " ".repeat(MAX_KEY_LENGTH)),
        ] {
            assert_eq!(import(&report, observed), Err(Error::KiroReport));
        }
    }
}
