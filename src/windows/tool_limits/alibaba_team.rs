use std::{
    collections::BTreeSet,
    env,
    path::PathBuf,
    process::Command,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use serde_json::Value;
use zeroize::Zeroizing;

use super::{
    Error, cli,
    readings::{Amount, Snapshot, meter},
};

const DEADLINE: Duration = Duration::from_secs(15);
const PAGE_SIZE: u64 = 10;
const MAX_SEATS: u64 = 1_000;
const ENVIRONMENT: &[&str] = &[
    "USERPROFILE",
    "HOME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "TEMP",
    "TMP",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
];

pub(super) fn check(cancel: &AtomicBool) -> Result<Snapshot, Error> {
    let executable = executable().ok_or(Error::MissingCli)?;
    let config_dir = env::var_os("BAILIAN_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(std::path::absolute)
        .transpose()
        .map_err(|_| Error::Unavailable)?;
    let allowed_environment: Vec<_> = ENVIRONMENT
        .iter()
        .filter_map(|name| env::var_os(name).map(|value| (*name, value)))
        .collect();
    let deadline = Instant::now() + DEADLINE;
    let run = |args: &[&str]| {
        let time_left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(Error::Timeout)?;
        let mut command = Command::new(&executable);
        command
            .args(args)
            .env_clear()
            .envs(
                allowed_environment
                    .iter()
                    .map(|(name, value)| (*name, value)),
            )
            .env("NO_UPDATE_NOTIFIER", "1")
            .env("DO_NOT_TRACK", "1");
        if let Some(config_dir) = &config_dir {
            command.env("BAILIAN_CONFIG_DIR", config_dir);
        }
        cli::run_command(command, time_left, cancel)
    };

    let version = run(&["--version"])?;
    if !cli::version(&version, "bl").is_some_and(|version| version >= (2, 22, 0)) {
        return Err(Error::OldCli);
    }
    let profile = active_profile(&Zeroizing::new(run(&[
        "config", "list", "--output", "json",
    ])?))?;
    let page_size = PAGE_SIZE.to_string();
    team_snapshot(Utc::now(), |page| {
        run(&[
            "token-plan",
            "list-seats",
            "--page-no",
            &page.to_string(),
            "--page-size",
            &page_size,
            "--output",
            "json",
            "--config",
            &profile,
        ])
    })
}

fn executable() -> Option<PathBuf> {
    cli::executable("bl")
        .or_else(|| cli::executable("bailian"))
        .or_else(|| {
            [
                env::var_os("BAILIAN_SHARE_DIR").map(PathBuf::from),
                env::var_os("LOCALAPPDATA").map(|root| PathBuf::from(root).join("bailian-cli")),
            ]
            .into_iter()
            .flatten()
            .filter(|root| root.is_absolute())
            .map(|root| root.join("bin/bl.exe"))
            .find(|path| path.is_file())
        })?
        .canonicalize()
        .ok()
}

fn active_profile(bytes: &[u8]) -> Result<String, Error> {
    let metadata: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    let profile = metadata["active_config"].as_str().ok_or(Error::Invalid)?;
    let name_is_valid = profile.len() <= 64
        && profile
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && profile
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    let listed = metadata["profiles"]
        .as_array()
        .is_some_and(|profiles| profiles.iter().any(|name| name == profile));
    if !name_is_valid || !listed {
        return Err(Error::Invalid);
    }
    Ok(profile.into())
}

fn team_snapshot(
    observed: DateTime<Utc>,
    mut fetch: impl FnMut(u64) -> Result<Vec<u8>, Error>,
) -> Result<Snapshot, Error> {
    let mut seats = BTreeSet::new();
    let mut resets = BTreeSet::new();
    let mut expected_total = None;
    let mut limit = 0.0;
    let mut remaining = 0.0;
    let now = observed.timestamp_millis();
    for page in 1..=MAX_SEATS / PAGE_SIZE {
        // Seat-list output can include the organization's member details.
        let bytes = Zeroizing::new(fetch(page)?);
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        let data = &body["Data"];
        let total = data["Total"]
            .as_u64()
            .filter(|value| *value <= MAX_SEATS)
            .ok_or(Error::Invalid)?;
        let items = data["Items"].as_array().ok_or(Error::Invalid)?;
        let offset = (page - 1) * PAGE_SIZE;
        if body["Success"] != true
            || data["PageNo"].as_u64() != Some(page)
            || data["PageSize"].as_u64() != Some(PAGE_SIZE)
            || expected_total
                .replace(total)
                .is_some_and(|old| old != total)
            || items.len() as u64 != (total.saturating_sub(offset)).min(PAGE_SIZE)
        {
            return Err(Error::Invalid);
        }

        for seat in items {
            let id = seat["SeatId"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or(Error::Invalid)?;
            if !seats.insert(id.to_owned()) {
                return Err(Error::Invalid);
            }
            if let Some((capacity, left, reset)) = active_credits(seat, now)? {
                limit += capacity;
                remaining += left;
                resets.insert(reset);
            }
        }

        if seats.len() as u64 == total {
            if resets.is_empty() {
                return Ok(Snapshot {
                    rows: Vec::new(),
                    observed,
                    spending_enabled: None,
                    notices: vec!["No active Team Token Plan seats were returned."],
                });
            }
            if !limit.is_finite() || limit <= 0.0 || !remaining.is_finite() || remaining > limit {
                return Err(Error::Invalid);
            }
            let reset = if resets.len() == 1 {
                resets.first().copied()
            } else {
                None
            };
            let used = limit - remaining;
            let mut row = meter("Team credits", Amount::Used(used / limit * 100.0), reset);
            row.detail = Some(format!(
                "{used} of {limit} credits used · {remaining} remaining"
            ));
            return Ok(Snapshot {
                rows: vec![row],
                observed,
                spending_enabled: None,
                notices: Vec::new(),
            });
        }
    }
    Err(Error::Invalid)
}

fn active_credits(seat: &Value, now: i64) -> Result<Option<(f64, f64, DateTime<Utc>)>, Error> {
    if seat["Status"].as_str().ok_or(Error::Invalid)? != "NORMAL" {
        return Ok(None);
    }
    let start = seat["StartTime"]
        .as_i64()
        .filter(|start| *start > 0)
        .ok_or(Error::Invalid)?;
    let end = seat["EndTime"]
        .as_i64()
        .filter(|end| *end > start)
        .ok_or(Error::Invalid)?;
    if !(start..end).contains(&now) {
        return Ok(None);
    }
    let list = seat["EquityList"].as_array().ok_or(Error::Invalid)?;
    let mut credits = list.iter().filter(|entry| entry["EquityType"] == "CREDITS");
    let credit = credits.next().ok_or(Error::Invalid)?;
    if credits.next().is_some() {
        return Err(Error::Invalid);
    }
    let start = credit["CycleStartTime"]
        .as_i64()
        .filter(|start| *start > 0 && *start <= now)
        .ok_or(Error::Invalid)?;
    let end = credit["CycleEndTime"]
        .as_i64()
        .filter(|end| *end > start && *end > now)
        .and_then(DateTime::from_timestamp_millis)
        .ok_or(Error::Invalid)?;
    let limit = credit["CycleTotalValue"]
        .as_f64()
        .filter(|limit| limit.is_finite() && *limit >= 0.0)
        .ok_or(Error::Invalid)?;
    let left = credit["CycleSurplusValue"]
        .as_f64()
        .filter(|left| (0.0..=limit).contains(left))
        .ok_or(Error::Invalid)?;
    Ok(Some((limit, left, end)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixtures() -> (DateTime<Utc>, Value) {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../benchmarks/bailian_team_quota_fixtures.json"
        ))
        .unwrap();
        let observed = fixture["observed"].as_str().unwrap().parse().unwrap();
        (observed, fixture)
    }

    #[test]
    fn team_reads_complete_pages_and_respects_mixed_cycles_and_expiry() {
        let (observed, fixtures) = fixtures();
        let mut pages = Vec::new();
        let report = team_snapshot(observed, |page| {
            pages.push(page);
            Ok(serde_json::to_vec(&fixtures["multi_page"][(page - 1) as usize]).unwrap())
        })
        .unwrap();
        assert_eq!(pages, [1, 2]);
        assert_eq!(report.rows[0].amount, Amount::Used(70.0));
        assert_eq!(
            report.rows[0].detail.as_deref(),
            Some("700 of 1000 credits used · 300 remaining")
        );
        assert_eq!(
            report.rows[0].resets_at,
            Some("2027-01-09T00:00:00Z".parse().unwrap())
        );

        let report = team_snapshot(observed, |_| {
            Ok(serde_json::to_vec(&fixtures["mixed_cycles"][0]).unwrap())
        })
        .unwrap();
        let row = &report.rows[0];
        let Amount::Used(used) = row.amount else {
            panic!("missing Team credits meter")
        };
        assert!((used - 200.0 / 3.0).abs() < 1e-9);
        assert_eq!(row.resets_at, None);
        assert_eq!(
            row.detail.as_deref(),
            Some("100 of 150 credits used · 50 remaining")
        );

        let report = team_snapshot(observed, |_| {
            Ok(serde_json::to_vec(&fixtures["expired"][0]).unwrap())
        })
        .unwrap();
        assert!(report.rows.is_empty());
        assert_eq!(
            report.notices,
            ["No active Team Token Plan seats were returned."]
        );
    }

    #[test]
    fn team_rejects_partial_duplicate_and_contradictory_seat_data() {
        let (observed, fixtures) = fixtures();
        let mut duplicate = fixtures["multi_page"].clone();
        duplicate[1]["Data"]["Items"][0] = duplicate[0]["Data"]["Items"][0].clone();
        let mut truncated = fixtures["multi_page"].clone();
        truncated[0]["Data"]["Items"].as_array_mut().unwrap().pop();
        let mut changed_total = fixtures["multi_page"].clone();
        changed_total[1]["Data"]["Total"] = json!(12);
        let mut invalid_balance = fixtures["mixed_cycles"].clone();
        invalid_balance[0]["Data"]["Items"][0]["EquityList"][0]["CycleSurplusValue"] = json!(200);
        for pages in [duplicate, truncated, changed_total, invalid_balance] {
            assert_eq!(
                team_snapshot(observed, |page| Ok(serde_json::to_vec(
                    &pages[(page - 1) as usize]
                )
                .unwrap())),
                Err(Error::Invalid)
            );
        }
        assert_eq!(
            team_snapshot(observed, |page| {
                if page == 1 {
                    Ok(serde_json::to_vec(&fixtures["multi_page"][0]).unwrap())
                } else {
                    Err(Error::Timeout)
                }
            }),
            Err(Error::Timeout)
        );
    }

    #[test]
    fn team_profile_names_are_selected_from_the_cli_profile_list() {
        let profile = |active, names| {
            serde_json::to_vec(&json!({"active_config":active,"profiles":names})).unwrap()
        };
        assert_eq!(
            active_profile(&profile("fixture_team", ["fixture_team", "default"])),
            Ok("fixture_team".into())
        );
        assert_eq!(
            active_profile(&profile("default", ["fixture_team", "default"])),
            Ok("default".into())
        );
        assert_eq!(
            active_profile(&profile("--verbose", ["--verbose", "default"])),
            Err(Error::Invalid)
        );
        assert_eq!(
            active_profile(&profile("absent", ["fixture_team", "default"])),
            Err(Error::Invalid)
        );
    }
}
