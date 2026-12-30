//! A script stands in for the scanner, so nothing here reaches Cursor.

use super::*;
use crate::desktop_look::rows::drawn;
use crate::platform::testing::stand_in;
use crate::windows::tool_limits::Credential;
use serde_json::{Value, json};
use tempfile::TempDir;

const CACHE: [&str; 2] = [
    r"%HOME%\.config\tokscale\cursor-cache\usage.json",
    "$HOME/.config/tokscale/cursor-cache/usage.json",
];
/// Never ends within a test.
const HANGS: [&str; 2] = [
    r#""%SystemRoot%\System32\ping.exe" -n 60 127.0.0.1 >nul"#,
    "/bin/sleep 60",
];

struct Fixture {
    root: TempDir,
    credentials: Credentials,
    sync: Sync,
    now: DateTime<Utc>,
}

fn sign_in(value: &str) -> Credential {
    Credential::new(format!("WorkosCursorSessionToken={value}"), String::new())
}

fn usage(id: &str, tag: u32) -> Value {
    json!({"_tokscale": {"version": 1, "accountId": id}, "usageEventsDisplay": [], "tag": tag})
}

impl Fixture {
    /// `tokens` are the values of the saved cookies.
    fn new(tokens: &[&str]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        fs::create_dir(&state).unwrap();
        let mut credentials = Credentials::open(&state);
        for token in tokens {
            credentials.save(None, "cursor", &sign_in(token)).unwrap();
        }
        Self {
            sync: Sync::open(root.path().join("scanner.cmd"), state),
            credentials,
            root,
            now: "2026-12-24T12:00:00Z".parse().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn folder(&self) -> PathBuf {
        self.path("state").join("cursor-sync").join("0")
    }

    fn kept(&self, id: &str) -> Option<Value> {
        let kept = fs::read(self.folder().join(file_name(id))).ok()?;
        Some(serde_json::from_slice(&kept).unwrap())
    }

    /// What the stand-in does after it noted how it was started.
    fn scanner(&self, [batch, shell]: [&str; 2]) {
        let [cache, unix_cache] = CACHE;
        let batch = format!(
            ">>\"%~dp0args.txt\" echo %*\r\n\
             set >\"%~dp0env.txt\"\r\n\
             copy /y \"%HOME%\\.config\\tokscale\\cursor-credentials.json\" \"%~dp0sign-in.json\" >nul\r\n\
             if exist \"{cache}\" copy /y \"{cache}\" \"%~dp0before.json\" >nul\r\n\
             {batch}"
        );
        let shell = format!(
            "echo \"$*\" >> \"$here/args.txt\"\n\
             /usr/bin/env > \"$here/env.txt\"\n\
             /bin/cp \"$HOME/.config/tokscale/cursor-credentials.json\" \"$here/sign-in.json\"\n\
             [ -e \"{unix_cache}\" ] && /bin/cp \"{unix_cache}\" \"$here/before.json\"\n\
             {shell}"
        );
        stand_in(&self.path("scanner.cmd"), &batch, &shell);
    }

    /// The stand-in leaves `usage` and prints `answer`.
    fn answers(&self, usage: Option<&Value>, answer: &str, exit: u8) {
        fs::write(self.path("answer.json"), answer).unwrap();
        let mut does = [String::new(), String::new()];
        if let Some(usage) = usage {
            fs::write(self.path("new.json"), usage.to_string()).unwrap();
            does = [
                format!("copy /y \"%~dp0new.json\" \"{}\" >nul\r\n", CACHE[0]),
                format!("/bin/cp \"$here/new.json\" \"{}\"\n", CACHE[1]),
            ];
        }
        does[0] += &format!("type \"%~dp0answer.json\"\r\nexit /b {exit}");
        does[1] += &format!("/bin/cat \"$here/answer.json\"\nexit {exit}");
        self.scanner(does.each_ref().map(String::as_str));
    }

    fn poll(&mut self, on: bool) -> Option<Duration> {
        let folder = self.folder();
        self.sync
            .poll(on, &folder, &self.credentials, self.now, || {})
    }

    /// Starts a sync that is due and waits for its end.
    fn run(&mut self) {
        assert_eq!(self.poll(true), None);
        assert!(self.sync.running());
        self.end();
    }

    fn end(&mut self) {
        let start = Instant::now();
        while self.sync.running() {
            assert!(start.elapsed() < Duration::from_secs(30));
            self.sync.take_answers();
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Lets the time pass, also for the clock that can't be set.
    fn later(&mut self, time: TimeDelta) {
        self.now += time;
        self.sync.started.clear();
    }

    fn started(&self) -> usize {
        let args = fs::read_to_string(self.path("args.txt")).unwrap_or_default();
        args.lines().count()
    }

    fn wait_for_start(&self) {
        let start = Instant::now();
        while !self.path("before.json").exists() && !self.path("sign-in.json").exists() {
            assert!(start.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn outcomes(&self) -> Vec<(Outcome, u32)> {
        let accounts = self.credentials.accounts("cursor");
        accounts
            .filter_map(|record| self.sync.saved.value.accounts.get(&record.id))
            .map(|asked| (asked.outcome, asked.failures))
            .collect()
    }

    /// Everything in the profile, so also a private home that stayed.
    fn profile(&self) -> Vec<String> {
        let entries = fs::read_dir(self.path("state")).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

const PROFILE: [&str; 3] = ["cursor-sync", "cursor-sync.json", "limit-credentials.json"];
const COMPLETE: &str = r#"{"synced":true,"rows":1,"error":null}"#;

#[test]
fn a_sync_has_a_home_of_its_own_and_leaves_only_the_usage() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture-secret"]);
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Complete, 0)]);
    assert_eq!(test.kept("user_a"), Some(usage("user_a", 1)));
    assert_eq!(test.profile(), PROFILE);
    let folder = fs::read_dir(test.folder()).unwrap();
    assert_eq!(folder.count(), 1);

    let args = fs::read_to_string(test.path("args.txt")).unwrap();
    let expected = "cursor sync --json --stored-only --billing-since 2026-10-01";
    assert_eq!(args.trim(), expected);
    let environment = fs::read_to_string(test.path("env.txt")).unwrap();
    let variable = |name: &str| {
        let mut lines = environment.lines().filter_map(|line| line.split_once('='));
        let found = lines.find(|(known, _)| known.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.to_owned())
    };
    assert!(!environment.contains("fixture-secret") && !environment.contains("user_a"));
    let home = variable("HOME").unwrap();
    let state = test.path("state");
    assert!(Path::new(&home).parent() == Some(state.as_path()) && home.contains(HOME));
    for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
        assert_eq!(variable(name).as_ref(), Some(&home), "{name}");
    }
    assert_eq!(
        variable("TOKSCALE_CURSOR_SKIP_DESKTOP_IMPORT").as_deref(),
        Some("1")
    );
    // Cargo sets the first one for a test, so it stands for what this app was started with.
    assert!(env::var_os("CARGO_MANIFEST_DIR").is_some());
    for name in [
        "CARGO_MANIFEST_DIR",
        "TOKSCALE_CONFIG_DIR",
        crate::hub::SECRET_ENV,
    ] {
        assert_eq!(variable(name), None, "{name}");
    }

    let read = |name: &str| -> Value {
        serde_json::from_slice(&fs::read(test.path(name)).unwrap()).unwrap()
    };
    let seen = read("sign-in.json");
    assert_eq!(
        (&seen["version"], &seen["activeAccountId"]),
        (&json!(1), &json!("user_a"))
    );
    let account = &seen["accounts"]["user_a"];
    assert_eq!(account["sessionToken"], "user_a%3A%3Afixture-secret");
    assert_eq!(account["userId"], "user_a");
    let created = account["createdAt"].as_str().unwrap();
    assert!(DateTime::parse_from_rfc3339(created).is_ok());
    // What this app keeps names neither the token nor the account.
    let saved = fs::read_to_string(state.join("cursor-sync.json")).unwrap();
    assert!(!saved.contains("fixture-secret") && !saved.contains("user_a"));
    assert!(!test.path("before.json").exists());

    // The next sync goes on from the usage there is.
    test.answers(Some(&usage("user_a", 2)), COMPLETE, 0);
    test.later(TimeDelta::hours(1));
    test.run();
    let before = fs::read(test.path("before.json")).unwrap();
    let before: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(before, usage("user_a", 1));
    assert_eq!(test.kept("user_a"), Some(usage("user_a", 2)));
    assert_eq!(test.profile(), PROFILE);
}

#[test]
fn an_incomplete_sync_is_marked_and_a_failed_one_changes_no_usage() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
    let partial =
        r#"{"synced":true,"rows":1,"error":"user_a: Cursor Billing V2 backfill incomplete"}"#;
    // The scanner also ends with an error then.
    test.answers(Some(&usage("user_a", 1)), partial, 1);
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Partial, 0)]);
    assert_eq!(test.kept("user_a"), Some(usage("user_a", 1)));
    let labels = drawn(|ui| test.sync.ui(ui));
    let incomplete = |label: &String| label.starts_with("Partly synced");
    assert!(labels.keys().any(incomplete), "{labels:?}");

    let failed = r#"{"synced":false,"rows":0,"error":"user_a: no route"}"#;
    let other = usage("user_b", 2);
    for (failures, (usage, answer)) in (1..).zip([
        (Some(&other), failed),
        (Some(&other), COMPLETE),
        (Some(&json!([])), COMPLETE),
        (None, "not JSON"),
        (None, ""),
    ]) {
        test.answers(usage, answer, 0);
        test.later(TimeDelta::days(2));
        test.run();
        assert_eq!(test.outcomes(), [(Outcome::Failed, failures)], "{answer}");
        assert_eq!(test.kept("user_a").unwrap()["tag"], 1);
        assert_eq!(test.profile(), PROFILE);
    }
    fs::remove_file(test.path("scanner.cmd")).unwrap();
    test.later(TimeDelta::days(2));
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Failed, 6)]);
    assert!(test.sync.needs_attention());
    let report = test.sync.report(desktop_locale::Language::English);
    let starts = ["The last sync failed.", "Last tried ", "Last succeeded "];
    assert_eq!(report.len(), starts.len());
    for (line, start) in report.iter().zip(starts) {
        assert!(line.starts_with(start), "{line}");
    }
    assert_eq!(test.profile(), PROFILE);
}

#[test]
fn the_scanners_answers_have_one_fixed_meaning_each() {
    for (synced, error, expected) in [
        (true, None, Outcome::Complete),
        (true, Some(""), Outcome::Complete),
        (
            true,
            Some("a: Cursor legacy usage refresh failed (HTTP 500); kept Billing V2 usage"),
            Outcome::Complete,
        ),
        (
            true,
            Some("a: Cursor legacy usage failed; more; kept Billing V2 usage"),
            Outcome::Partial,
        ),
        (
            true,
            Some("a: Cursor Billing V2 is unavailable; kept legacy usage"),
            Outcome::Partial,
        ),
        (
            true,
            Some("a: Cursor session expired. Please sign in; kept cached usage"),
            Outcome::Refused,
        ),
        (
            false,
            Some("Session token expired or invalid"),
            Outcome::Refused,
        ),
        (false, Some("Not authenticated"), Outcome::Refused),
        (false, Some("a: request timed out"), Outcome::Failed),
        (false, None, Outcome::Failed),
    ] {
        let answer = Answer {
            synced,
            error: error.map(str::to_owned),
        };
        assert_eq!(answer.outcome("a"), expected, "{error:?}");
    }
    assert_eq!(account_id("user_a%3A%3Atoken"), Some("user_a"));
    assert_eq!(account_id("user_a::token"), Some("user_a"));
    for nameless in ["token", "%3A%3Atoken", "::token"] {
        assert_eq!(account_id(nameless), None);
    }
}

#[test]
fn at_most_one_sync_an_hour_and_longer_pauses_after_failures() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    test.run();
    // The clock of the computer went forward, and that is no hour.
    test.now += TimeDelta::days(1);
    assert!(test.poll(true).unwrap() > HOUR - Duration::from_secs(60));
    test.now -= TimeDelta::days(1);
    test.later(TimeDelta::minutes(59));
    assert_eq!(test.poll(true), Some(Duration::from_secs(60)));
    // It went back, and the hour begins again.
    test.later(TimeDelta::days(-30));
    assert_eq!(test.poll(true), Some(HOUR));
    test.later(TimeDelta::minutes(30));
    assert_eq!(test.poll(true), Some(HOUR / 2));
    test.later(TimeDelta::minutes(30));

    test.answers(None, "", 1);
    for hours in [2, 4, 8, 16, 24, 24] {
        test.run();
        let wait = Duration::from_secs(hours * 60 * 60);
        assert_eq!(test.poll(true), Some(wait));
        // A restart keeps the pause.
        let state = test.path("state");
        test.sync = Sync::open(test.path("scanner.cmd"), state);
        assert_eq!(test.poll(true), Some(wait));
        test.later(TimeDelta::from_std(wait).unwrap());
    }
    assert_eq!(test.started(), 7);
    test.answers(Some(&usage("user_a", 2)), COMPLETE, 0);
    test.run();
    test.sync.started.clear();
    assert_eq!(test.poll(true), Some(HOUR));
}

#[test]
fn a_refused_sign_in_is_not_sent_again_until_it_is_replaced() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
    let refused = r#"{"synced":false,"rows":0,"error":"user_a: Cursor session expired."}"#;
    test.answers(None, refused, 1);
    test.run();
    assert_eq!(test.outcomes()[0].0, Outcome::Refused);
    test.later(TimeDelta::days(30));
    assert_eq!(test.poll(true), None);
    assert!(!test.sync.running() && test.started() == 1);

    let id = test.credentials.accounts("cursor").next().unwrap().id;
    let new = sign_in("user_a%3A%3Areplaced");
    test.credentials.save(Some(id), "cursor", &new).unwrap();
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Complete, 0)]);

    // Without the account in the cookie, nothing is even started.
    let mut test = Fixture::new(&["fixture-without-account"]);
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    test.run();
    assert_eq!(test.outcomes()[0].0, Outcome::Nameless);
    test.later(TimeDelta::days(30));
    assert_eq!(test.poll(true), None);
    assert_eq!((test.sync.running(), test.started()), (false, 0));
}

#[test]
fn nothing_is_asked_while_it_is_off_or_without_a_sign_in() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    assert_eq!(test.poll(false), None);
    let mut nobody = Fixture::new(&[]);
    assert_eq!(nobody.poll(true), None);
    assert!(!test.sync.running() && !nobody.sync.running());
    assert_eq!(test.profile(), ["limit-credentials.json"]);
    assert!(nobody.profile().is_empty());
    let labels = drawn(|ui| nobody.sync.ui(ui));
    assert!(labels.contains_key("Save a Cursor session token under AI Tool Limits first."));
}

#[test]
fn an_ended_sync_leaves_no_home_and_counts_as_no_failure() {
    for end in ["quit", "off", "signed out", "replaced"] {
        let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
        test.scanner(HANGS);
        assert_eq!(test.poll(true), None);
        test.wait_for_start();
        assert_eq!(test.profile().len(), PROFILE.len() + 1, "{end}");
        let id = test.credentials.accounts("cursor").next().unwrap().id;
        let start = Instant::now();
        match end {
            "quit" => test.sync.stop(),
            "off" => _ = test.poll(false),
            "signed out" => {
                test.credentials.remove(id).unwrap();
                test.poll(true);
            }
            _ => {
                let new = sign_in("user_a%3A%3Areplaced");
                test.credentials.save(Some(id), "cursor", &new).unwrap();
                test.poll(true);
            }
        }
        test.end();
        assert!(start.elapsed() < Duration::from_secs(20), "{end}");
        let homes = test
            .profile()
            .into_iter()
            .filter(|name| name.starts_with(HOME));
        assert_eq!(homes.count(), 0, "{end}");
        assert!(test.outcomes().is_empty(), "{end}");
        // The next one doesn't wait for it.
        assert_eq!(test.poll(true), None, "{end}");
        assert_eq!(test.sync.running(), end != "signed out", "{end}");
    }
}

#[test]
fn a_refresh_and_a_new_sign_in_do_not_wait() {
    let mut test = Fixture::new(&["user_a%3A%3Afixture"]);
    test.answers(None, "", 1);
    test.run();
    assert!(test.poll(true).is_some());
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    // Without the switch a refresh asks nothing, also not later.
    test.sync.refresh();
    assert_eq!(test.poll(false), None);
    assert!(test.poll(true).is_some() && test.started() == 1);
    test.sync.refresh();
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Complete, 0)]);
    assert!(test.poll(true).is_some() && test.started() == 2);

    // A second account is asked for at once, and the first one keeps its hour.
    let second = sign_in("user_b%3A%3Afixture");
    test.credentials.save(None, "cursor", &second).unwrap();
    test.answers(Some(&usage("user_b", 1)), COMPLETE, 0);
    test.run();
    let sent = fs::read_to_string(test.path("sign-in.json")).unwrap();
    assert!(test.started() == 3 && sent.contains("user_b") && !sent.contains("user_a"));

    // Signing one out keeps the usage and the hour of the other.
    let first = test.credentials.accounts("cursor").next().unwrap().id;
    test.credentials.remove(first).unwrap();
    assert!(test.poll(true).is_some() && test.started() == 3);
    assert!(test.kept("user_a").is_some() && test.kept("user_b").is_some());
    assert_eq!(test.outcomes(), [(Outcome::Complete, 0)]);
}

#[test]
fn a_scanner_that_never_ends_is_stopped() {
    let test = Fixture::new(&["user_a%3A%3Afixture"]);
    test.scanner(HANGS);
    let job = Job {
        scanner: test.path("scanner.cmd"),
        state_root: test.path("state"),
        folder: test.folder(),
        records: test.credentials.accounts("cursor").cloned().collect(),
        time_limit: Duration::from_millis(500),
    };
    let start = Instant::now();
    let outcomes = std::cell::RefCell::new(Vec::new());
    let left_behind = job.run(&AtomicBool::new(false), |_, outcome| {
        outcomes.borrow_mut().push(outcome);
    });
    assert!(start.elapsed() < Duration::from_secs(20) && !left_behind);
    assert_eq!(outcomes.into_inner(), [Outcome::Failed]);
    assert_eq!(test.profile(), ["cursor-sync", "limit-credentials.json"]);
}

#[test]
fn a_home_from_a_crash_goes_with_the_next_start() {
    let test = Fixture::new(&[]);
    let state = test.path("state");
    let home = state.join(format!("{HOME}0123456789abcdef"));
    fs::create_dir_all(home.join(SCANNER_FOLDER)).unwrap();
    fs::write(
        home.join(SCANNER_FOLDER).join("cursor-credentials.json"),
        "{}",
    )
    .unwrap();
    drop(test.sync);
    Sync::open(test.root.path().join("scanner.cmd"), state);
    assert!(!home.exists());
}

#[test]
fn an_account_that_is_saved_twice_is_asked_for_once() {
    let mut test = Fixture::new(&["user_a%3A%3Afirst", "user_a%3A%3Asecond"]);
    test.answers(Some(&usage("user_a", 1)), COMPLETE, 0);
    test.run();
    assert_eq!(test.outcomes(), [(Outcome::Complete, 0); 2]);
    assert_eq!(test.started(), 1);
    assert_eq!(fs::read_dir(test.folder()).unwrap().count(), 1);
}
