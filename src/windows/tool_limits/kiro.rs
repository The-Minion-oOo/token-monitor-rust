use chrono::{DateTime, Datelike, Days, NaiveDate, Utc};

use super::{
    Error, MAX_KEY_LENGTH,
    readings::{Amount, Snapshot, meter},
};

pub(super) fn import(report: &str, observed: DateTime<Utc>) -> Result<Snapshot, Error> {
    if report.len() > MAX_KEY_LENGTH
        || report
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
    {
        return Err(Error::KiroReport);
    }
    let mut heading = false;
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
    row.detail = Some(format!("{used} of {total} credits used"));
    Ok(Snapshot {
        rows: vec![row],
        observed,
        spending_enabled: None,
        plan: None,
        notices: vec!["Imported from the pasted report."],
    })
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
