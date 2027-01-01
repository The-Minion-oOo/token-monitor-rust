//! Asks Claude Code for its limits with its own `/usage` command, as an answer in print mode.
//! Claude Code uses its own sign-in for that. Nothing of the sign-in is read here.

use super::super::rpc::{Error, Window};
use crate::platform::HOME_VARIABLE;
use crate::windows::limit_readings::plausible;
use crate::windows::tool_limits::{self, cli};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime, TimeDelta, Utc};
use serde_json::Value;
use std::env;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The first version the desktop app reads this way.
const OLDEST: (u32, u32, u32) = (2, 1, 178);
/// No tools, hooks, servers or project settings, so only the command itself runs.
const RESTRICTED: [&str; 7] = [
    "--allowed-tools",
    "",
    "--setting-sources",
    "user",
    "--settings",
    r#"{"disableAllHooks":true,"disableDeepLinkRegistration":"disable"}"#,
    "--strict-mcp-config",
];
const USAGE: [&str; 6] = [
    "--tools",
    "",
    "--no-session-persistence",
    "-p",
    "--",
    "/usage",
];
/// Its folder, and where it finds Git Bash on Windows.
const OWN: [&str; 2] = ["CLAUDE_CONFIG_DIR", "CLAUDE_CODE_GIT_BASH_PATH"];

#[derive(Clone)]
pub(in crate::windows) struct Command {
    /// Claude Code runs in this empty folder. The activity view leaves out what runs there.
    folder: PathBuf,
    /// Only a test names the program.
    exe: Option<PathBuf>,
}

pub(super) struct Usage {
    pub(super) windows: Vec<Window>,
    pub(super) plan: Option<String>,
}

impl Command {
    pub(in crate::windows) fn new(folder: PathBuf) -> Self {
        Self { folder, exe: None }
    }

    #[cfg(test)]
    pub(in crate::windows::codex_limits) fn stand_in(folder: PathBuf, exe: PathBuf) -> Self {
        let exe = Some(exe);
        Self { folder, exe }
    }

    fn program(&self) -> Option<PathBuf> {
        self.exe.clone().or_else(executable)
    }

    /// The installed Claude Code in its own empty folder, ready for its arguments.
    pub(super) fn process(&self, home: &Path) -> Result<std::process::Command, Error> {
        let exe = self.program().ok_or(Error::Missing)?;
        own_folder(&self.folder).map_err(|_| Error::Start)?;
        self.with(&exe, home).map_err(|_| Error::Start)
    }

    fn with(&self, exe: &Path, home: &Path) -> Result<std::process::Command, tool_limits::Error> {
        let mut command = cli::command(exe, &OWN)?;
        command
            .current_dir(&self.folder)
            .env("DISABLE_AUTOUPDATER", "1")
            .env("CLAUDE_CODE_SKIP_PROMPT_HISTORY", "1")
            .env("NO_COLOR", "1");
        // With the variable, macOS keeps the sign-in under another name. So the usual folder
        // goes without it.
        let usual = env::var_os(HOME_VARIABLE).map(|home| Path::new(&home).join(".claude"));
        if usual.is_none_or(|usual| usual != home) {
            command.env("CLAUDE_CONFIG_DIR", home);
        }
        Ok(command)
    }

    pub(super) fn read(&self, home: &Path, cancel: &AtomicBool) -> Result<Usage, Error> {
        let exe = self.program().ok_or(Error::Missing)?;
        own_folder(&self.folder).map_err(|_| Error::Start)?;
        let (text, signed_in_plan) = ask(|args, seconds| {
            let mut command = self.with(&exe, home)?;
            command.args(args);
            cli::run_with(
                command,
                Duration::from_secs(seconds),
                cancel,
                cli::Run::EndAll,
            )
        })?;
        let windows = windows(&text, Local::now());
        if windows.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(Usage {
            windows,
            plan: plan(&text).or(signed_in_plan).map(str::to_owned),
        })
    }
}

/// The text of `/usage` and the plan of the sign-in. `run` starts Claude Code with these arguments and a time limit in seconds.
fn ask(
    mut run: impl FnMut(&[&str], u64) -> Result<Vec<u8>, tool_limits::Error>,
) -> Result<(String, Option<&'static str>), Error> {
    use tool_limits::Error as Failed;
    let failed = |error| match error {
        Failed::Timeout => Error::TimedOut,
        _ => Error::Unavailable,
    };
    let version = run(&[&RESTRICTED[..], &["--version"]].concat(), 5).map_err(failed)?;
    let version = version.trim_ascii_end();
    let version = version.strip_suffix(b" (Claude Code)").unwrap_or(version);
    if cli::version(version, "claude").is_none_or(|version| version < OLDEST) {
        return Err(Error::Missing);
    }
    let status = run(&["auth", "status", "--json"], 8);
    let signed_in = |status: &[u8]| {
        let status = serde_json::from_slice::<Value>(status).ok();
        status.filter(|status| status["loggedIn"] == true)
    };
    let plan = match status.map(|status| signed_in(&status)) {
        Ok(Some(status)) => status["subscriptionType"].as_str().and_then(plan_name),
        // It ends with an error when nobody is signed in.
        Ok(None) | Err(Failed::CliFailed) => return Err(Error::SignedOut),
        Err(error) => return Err(failed(error)),
    };
    let text = run(&[&RESTRICTED[..], &USAGE].concat(), 30).map_err(failed)?;
    let text = String::from_utf8(text).map_err(|_| Error::Unavailable)?;
    Ok((text, plan))
}

/// Makes the folder for this user only. A link could lead to a project of the user.
pub(in crate::windows) fn own_folder(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)?;
    if fs::symlink_metadata(folder)?.is_dir() {
        Ok(())
    } else {
        Err(io::ErrorKind::NotADirectory.into())
    }
}

fn executable() -> Option<PathBuf> {
    let name = format!("claude{}", env::consts::EXE_SUFFIX);
    let folder = |variable, rest| Some(PathBuf::from(env::var_os(variable)?).join(rest));
    let others = [
        folder("APPDATA", "npm"),
        folder("LOCALAPPDATA", "Programs/claude"),
    ];
    let others = others.into_iter().flatten().filter(|_| cfg!(windows));
    cli::folders()
        .chain(others)
        // There, the name belongs to the Claude desktop app.
        .filter(|folder| folder.file_name() != Some(OsStr::new("WindowsApps")))
        .flat_map(|folder| {
            // On Windows npm makes a script that can't pass on every argument, beside this.
            let package = "node_modules/@anthropic-ai/claude-code/bin";
            [folder.join(&name), folder.join(package).join(&name)]
        })
        .find(|path| path.is_file())
}

/// The model in a heading such as `Current week (Fable): 12% used` or `Current week (Sonnet only)`.
fn model(heading: &str) -> Option<String> {
    let (_, rest) = heading.split_once('(')?;
    let (name, _) = rest.split_once(')')?;
    let name = name.trim();
    let name = name.strip_suffix(" only").unwrap_or(name);
    let plain = |c: char| c.is_ascii_alphanumeric() || " .-".contains(c);
    (!name.is_empty() && name.len() <= 40 && name.chars().all(plain)).then(|| name.to_owned())
}

/// The session, the week and the weeks of single models in the text of `/usage`.
fn windows(text: &str, now: DateTime<Local>) -> Vec<Window> {
    let mut found = vec![(None, 300, None, None), (None, 10080, None, None)];
    let mut current = None;
    let mut weekly_resets = (None, None);
    let mut redraw = None;
    for line in text.lines() {
        let plain: String = line.chars().filter(char::is_ascii_alphanumeric).collect();
        let plain = plain.to_ascii_lowercase();
        if plain.starts_with("currentsession") {
            current = Some(0);
        } else if let Some(rest) = plain.strip_prefix("currentweek") {
            let whole = rest.is_empty()
                || rest.starts_with("allmodels")
                || rest.starts_with(|first: char| first.is_ascii_digit());
            current = if whole {
                Some(1)
            } else {
                model(line).map(|name| {
                    let name = Some(name);
                    let known = found.iter().position(|(model, ..)| *model == name);
                    known.unwrap_or_else(|| {
                        found.push((name, 10080, None, None));
                        found.len() - 1
                    })
                })
            };
            weekly_resets = (None, None);
        } else if plain.starts_with("extrausage") {
            current = None;
        }
        let Some(index) = current else { continue };
        let (_, _, percent, reset) = &mut found[index];
        *percent = percent.or_else(|| used(line));
        let Some((when, dated)) = reset_with_shape(line, now) else {
            continue;
        };
        *reset = reset.or(Some(when));
        if index == 1 {
            if dated {
                weekly_resets.1.get_or_insert(when);
            } else {
                weekly_resets.0.get_or_insert(when);
            }
            redraw = redraw.or(weekly_resets.0.zip(weekly_resets.1));
        }
    }
    // A redraw can put both resets in a single all-models section, in either order.
    if found[0].2.is_some()
        && found[1].2.is_some()
        && found[0].3.is_none()
        && let Some((time, date)) = redraw
    {
        found[0].3 = Some(time);
        found[1].3 = Some(date);
    }
    let windows = found
        .into_iter()
        .filter_map(|(bucket, minutes, used, reset)| {
            Some(Window {
                bucket,
                minutes,
                used: used?,
                reset,
            })
        });
    windows.collect()
}

fn plan(text: &str) -> Option<&'static str> {
    text.lines().find_map(|line| {
        let (heading, value) = line.split_once(':')?;
        let heading = heading.trim();
        if !heading.eq_ignore_ascii_case("plan") && !heading.eq_ignore_ascii_case("subscription") {
            return None;
        }
        plan_name(value)
    })
}

fn plan_name(value: &str) -> Option<&'static str> {
    let name = value.to_ascii_lowercase().replace([' ', '_', '-'], "");
    let name = name.strip_prefix("claude").unwrap_or(&name);
    Some(match name {
        "free" => "Free",
        "pro" => "Pro",
        "max" | "max5x" => "Max",
        "ultra" | "max20x" => "Ultra",
        "team" => "Team",
        "enterprise" => "Enterprise",
        _ => return None,
    })
}

/// The used share in a line such as `12% used` or `88% left`.
fn used(line: &str) -> Option<f64> {
    let (before, after) = line.split_once('%')?;
    let number = before
        .rsplit(|c: char| !c.is_ascii_digit() && c != '.')
        .next()?;
    let percent = number.parse::<f64>().ok()?.clamp(0.0, 100.0);
    let after = after.to_lowercase();
    let says = |words: [&str; 3]| words.iter().any(|word| after.contains(word));
    if says(["used", "spent", "consumed"]) {
        Some(percent)
    } else {
        says(["left", "remaining", "available"]).then_some(100.0 - percent)
    }
}

/// The time in a line such as `Resets 7:30pm`, `resets Dec 28 at 7pm (Europe/Paris)`,
/// `Resets Jun 19` or `resets Jan 7, 2027, 4am`. Claude Code writes it in the time zone of this
/// computer, and the year only when it is another one.
fn reset_with_shape(line: &str, now: DateTime<Local>) -> Option<(DateTime<Utc>, bool)> {
    let line = line.to_ascii_lowercase();
    let (_, text) = line.split_once("resets")?;
    let text = text.split('(').next()?;
    let mut words = Vec::<&str>::new();
    let mut start = 0;
    let kind = |c: char| (c.is_ascii_digit(), c.is_ascii_alphabetic());
    for (at, next) in text.char_indices().skip(1).chain([(text.len(), ' ')]) {
        let last = text[start..at].chars().next_back()?;
        if kind(last) != kind(next) || at == text.len() {
            words.push(&text[start..at]);
            start = at;
        }
    }
    words.retain(|word| *word != "at" && word.starts_with(|c: char| c.is_ascii_alphanumeric()));

    let clock = |words: &[&str]| {
        let (hour, minute, half) = match words {
            [hour, half] => (hour, "0", half),
            [hour, minute, half] => (hour, *minute, half),
            _ => return None,
        };
        let hour: u32 = hour.parse().ok().filter(|hour| (1..=12).contains(hour))?;
        let half = ["am", "pm"].iter().position(|known| known == half)?;
        NaiveTime::from_hms_opt(hour % 12 + 12 * half as u32, minute.parse().ok()?, 0)
    };
    let local = |date: NaiveDate, time| date.and_time(time).and_local_timezone(Local).earliest();
    // One that has just passed isn't the next day's or year's.
    let later = |at: &DateTime<Local>| *at > now - TimeDelta::minutes(10);
    let time = clock(&words);
    let at = if let Some(time) = time {
        let today = now.date_naive();
        local(today, time)
            .filter(later)
            .or_else(|| local(today + Days::new(1), time))?
    } else {
        const MONTHS: &str = "janfebmaraprmayjunjulaugsepoctnovdec";
        let (month, rest) = words.split_first()?;
        let (day, rest) = rest.split_first()?;
        let year = rest.first().filter(|word| word.len() == 4);
        let year = year.and_then(|word| word.parse().ok());
        let rest = &rest[usize::from(year.is_some())..];
        let month = MONTHS.find(month.get(..3)?).filter(|at| at % 3 == 0)? as u32 / 3 + 1;
        let time = if rest.is_empty() {
            NaiveTime::MIN
        } else {
            clock(rest)?
        };
        let day = day.parse().ok()?;
        let on = |year| local(NaiveDate::from_ymd_opt(year, month, day)?, time);
        match year {
            Some(year) => on(year)?,
            None => on(now.year())
                .filter(later)
                .or_else(|| on(now.year() + 1))?,
        }
    };
    Some(at.to_utc())
        .filter(plausible)
        .map(|at| (at, time.is_none()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn local(text: &str) -> DateTime<Local> {
        let time = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        Local.from_local_datetime(&time).earliest().unwrap()
    }

    #[test]
    fn a_redrawn_usage_screen_recovers_distinct_session_and_weekly_resets() {
        let now = local("2026-12-28 15:00");
        let text = "Current session\n10% used\nCurrent week (all models)\n20% used\nResets 6pm\nResets Dec 29 at 7pm\nPlan: Max 20x";
        let reversed = text.replace(
            "Resets 6pm\nResets Dec 29 at 7pm",
            "Resets Dec 29 at 7pm\nResets 6pm",
        );
        for screen in [text, reversed.as_str()] {
            let report = windows(screen, now);
            let [session, weekly] = report.as_slice() else {
                panic!("expected two windows");
            };
            assert_eq!(session.used, 10.0);
            assert_eq!(weekly.used, 20.0);
            assert_eq!(session.reset, Some(local("2026-12-28 18:00").to_utc()));
            assert_eq!(weekly.reset, Some(local("2026-12-29 19:00").to_utc()));
        }
        let sonnet = text.replace(
            "Resets Dec 29 at 7pm",
            "Current week (Sonnet only)\n30% used\nResets Dec 29 at 7pm",
        );
        let report = windows(&sonnet, now);
        assert_eq!(report[0].reset, None);
        assert_eq!(report[1].reset, Some(local("2026-12-28 18:00").to_utc()));
        let named: Vec<_> = report
            .iter()
            .map(|window| window.bucket.as_deref())
            .collect();
        assert_eq!(named, [None, None, Some("Sonnet")]);
        assert_eq!((report[2].minutes, report[2].used), (10080, 30.0));
        assert_eq!(report[2].reset, Some(local("2026-12-29 19:00").to_utc()));
        assert_eq!(plan(text), Some("Ultra"));
        assert_eq!(plan("Subscription: Max 5x"), Some("Max"));
        assert_eq!(plan("Plan: fixture@example.test"), None);
    }

    /// Every window as its minutes, used share and reset in local time.
    fn read(text: &str) -> Vec<(u32, f64, Option<String>)> {
        let windows = windows(text, local("2026-06-13 15:00")).into_iter();
        let reset = |at: DateTime<Utc>| at.with_timezone(&Local).format("%Y-%m-%d %H:%M");
        let shown = |window: Window| window.reset.map(|at| reset(at).to_string());
        windows
            .map(|window| (window.minutes, window.used, shown(window)))
            .collect()
    }

    #[test]
    fn the_printed_usage_has_the_session_the_week_and_the_weeks_of_models() {
        let at = |text: &str| Some(text.to_owned());
        let both = |session: f64, week: f64| {
            vec![
                (300, session, at("2026-06-13 18:00")),
                (10080, week, at("2026-06-19 18:00")),
            ]
        };
        for (text, expected) in [
            (
                "Current session: 12% used · resets 6pm\nCurrent week (all models): 34% used · resets Jun 19, 6pm",
                both(12.0, 34.0),
            ),
            (
                "Current session\n1% used\nResets6pm(Asia/Hong_Kong)\n\nCurrent week (all models)\n0% used\nResetsJun19at6pm(Asia/Hong_Kong)",
                both(1.0, 0.0),
            ),
            (
                "Current session\n95.5% left\nResets:5:59am\nCurrent week\n80% left\nResets: Jan 2",
                vec![
                    (300, 4.5, at("2026-06-14 05:59")),
                    (10080, 20.0, at("2027-01-02 00:00")),
                ],
            ),
            // The last week of a year names the next one.
            (
                "Current session: 3% used · resets 6pm\nCurrent week (all models): 2% used · resets Jan 7, 2027, 4am (America/Chicago)\nCurrent week (Fable): 0% used · resets Jan 7, 2027, 4:30am (America/Chicago)",
                vec![
                    (300, 3.0, at("2026-06-13 18:00")),
                    (10080, 2.0, at("2027-01-07 04:00")),
                    (10080, 0.0, at("2027-01-07 04:30")),
                ],
            ),
            (
                "Current week\n2% used\nResets Jan 7, 2027",
                vec![(10080, 2.0, at("2027-01-07 00:00"))],
            ),
            // A model has a week of its own, which is not the account's.
            (
                "Current session\nCurrent week (all models)\n40% used\nCurrent week (Sonnet only)\n80% used\nResets Jun 19",
                vec![(10080, 40.0, None), (10080, 80.0, at("2026-06-19 00:00"))],
            ),
            (
                "Current week (all models)\nCurrent week (Sonnet only)\n80% used",
                vec![(10080, 80.0, None)],
            ),
            (
                "Current week (Fable): 7% used · resets Jun 19, 6pm\nCurrent week (<odd>): 9% used",
                vec![(10080, 7.0, at("2026-06-19 18:00"))],
            ),
            // It can be printed right after the reset.
            (
                "Current session\n1% used\nResets 2:55pm\nCurrent week\n2% used\nResets Jun 13 at 3pm",
                vec![
                    (300, 1.0, at("2026-06-13 14:55")),
                    (10080, 2.0, at("2026-06-13 15:00")),
                ],
            ),
            (
                "Current session\n1% used\nResets 2:45pm",
                vec![(300, 1.0, at("2026-06-14 14:45"))],
            ),
            ("Current session\n12%\nResets 13pm", vec![]),
            ("Total cost: $0.00\n65% used", vec![]),
        ] {
            assert_eq!(read(text), expected, "{text}");
        }
        for unknown in [
            "Resets",
            "Resets soon",
            "Resets 13pm",
            "Resets Foo 3",
            "Resets Jun 31",
        ] {
            let text = format!("Current session\n1% used\n{unknown}");
            assert_eq!(read(&text), [(300, 1.0, None)], "{unknown}");
        }
    }

    #[test]
    fn claude_code_is_asked_only_when_it_knows_the_command_and_is_signed_in() {
        use tool_limits::Error as Failed;
        const IN: Result<&str, Failed> =
            Ok(r#"{"loggedIn":true,"email":"ada@example.com","subscriptionType":"max"}"#);
        const NEW: &str = "2.1.178 (Claude Code)\r\n";
        let cases = [
            (NEW, IN, Ok(("text".to_owned(), Some("Max"))), 3),
            (
                NEW,
                Ok(r#"{"loggedIn":true}"#),
                Ok(("text".to_owned(), None)),
                3,
            ),
            ("2.1.177 (Claude Code)", IN, Err(Error::Missing), 1),
            ("3.0.0-beta (Claude Code)", IN, Err(Error::Missing), 1),
            ("Claude 1.2.3", IN, Err(Error::Missing), 1),
            (NEW, Ok(r#"{"loggedIn":false}"#), Err(Error::SignedOut), 2),
            (NEW, Ok("not json"), Err(Error::SignedOut), 2),
            (NEW, Err(Failed::CliFailed), Err(Error::SignedOut), 2),
            (NEW, Err(Failed::Timeout), Err(Error::TimedOut), 2),
        ];
        for (version, status, expected, runs) in cases {
            let mut asked = Vec::new();
            let result = ask(|args, seconds| {
                asked.push((args.join(" "), seconds));
                let answer = match args.last() {
                    Some(&"--version") => Ok(version),
                    Some(&"/usage") => Ok("text"),
                    _ => status,
                };
                answer.map(|text| text.as_bytes().to_vec())
            });
            assert_eq!(result, expected, "{version} {status:?}");
            assert_eq!(asked.len(), runs);
            let restricted = |(args, _): &(String, u64)| {
                args == "auth status --json"
                    || args.starts_with("--allowed-tools  --setting-sources user --settings {")
            };
            assert!(asked.iter().all(restricted));
            assert!(asked.iter().map(|(_, seconds)| seconds).sum::<u64>() <= 43);
        }
    }

    #[test]
    fn a_stand_in_program_is_read_in_its_own_folder() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("other home");
        let folder = root.path().join("state/claude-probe");
        let (name, script) = if cfg!(windows) {
            (
                "claude.cmd",
                "@if \"%1\"==\"auth\" (echo {\"loggedIn\":true}& exit /b)\r\n\
                 @echo %* | findstr /C:\"--version\" >nul && (echo 2.1.200 ^(Claude Code^)& exit /b)\r\n\
                 @cd > folder.txt\r\n@echo %CLAUDE_CONFIG_DIR%> home.txt\r\n\
                 @echo Current session: 12%% used\r\n",
            )
        } else {
            (
                "claude",
                "#!/bin/sh\ncase \"$*\" in\nauth*) echo '{\"loggedIn\":true}';;\n\
                 *--version) echo '2.1.200 (Claude Code)';;\n\
                 *) pwd > folder.txt; echo \"$CLAUDE_CONFIG_DIR\" > home.txt\n\
                 echo 'Current session: 12% used';;\nesac\n",
            )
        };
        let exe = root.path().join(name);
        fs::write(&exe, script).unwrap();
        #[cfg(unix)]
        fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let command = Command::stand_in(folder.clone(), exe);
        let windows = command
            .read(&home, &AtomicBool::new(false))
            .unwrap()
            .windows;
        assert_eq!((windows.len(), windows[0].used), (1, 12.0));
        let written = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        assert!(written("folder.txt").trim_end().ends_with("claude-probe"));
        assert_eq!(Path::new(written("home.txt").trim_end()), home);
        // A stopped check starts nothing, and a file in the way is not used as a folder.
        assert_eq!(
            command.read(&home, &AtomicBool::new(true)).err(),
            Some(Error::Unavailable)
        );
        let taken = Command::stand_in(root.path().join(name), root.path().join(name));
        assert_eq!(
            taken.read(&home, &AtomicBool::new(false)).err(),
            Some(Error::Start)
        );
    }
}
