//! The limits for the terminal agent. It has no saved credentials, so it asks only the tools and
//! uses only the sign-ins that are already on this computer.

use super::codex_limits::{self, Limits, claude::command::Command};
use super::limit_checks::{Checks, Failure, Job, Origin};
use super::limit_credentials::{Credentials, renewals::Renewals};
use super::limit_providers::{CATALOG, CLAUDE, CODEX, Entry, Providers, find};
use super::limit_readings::{self, Quota, State, Status};
use super::limit_settings::Saved;
use super::shared_limits::Shared;
use super::tool_limits;
use crate::agent::limits::Row;
use crate::language::Language;
use chrono::Utc;
use eframe::egui::Context;
use serde_json::Value;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Its time is the one of the last answers.
const ANSWERED: &str = "answered";

/// The tools whose limits need no saved credential.
pub(crate) fn choices() -> Vec<&'static str> {
    let own = |check: &&str| tool_limits::reads_a_cli(check) || tool_limits::reads_a_sign_in(check);
    let known = |entry: &&Entry| [CLAUDE, CODEX].contains(&entry.id);
    let entries = CATALOG.iter();
    let entries = entries.filter(|entry| known(entry) || entry.adapters.iter().any(own));
    entries.map(|entry| entry.id).collect()
}

/// Those of them that are used here. This starts nothing.
pub(crate) fn found() -> Vec<&'static str> {
    let mut found = choices();
    let [codex, claude] = homes();
    found.retain(|id| match *id {
        CODEX => codex.join("sessions").is_dir(),
        CLAUDE => claude.join("projects").is_dir(),
        id => tool_limits::installed(id),
    });
    found
}

/// The folders of Codex and Claude Code.
fn homes() -> [PathBuf; 2] {
    let home = env::home_dir().unwrap_or_default();
    [("CODEX_HOME", ".codex"), ("CLAUDE_CONFIG_DIR", ".claude")].map(|(variable, usual)| {
        let own = env::var_os(variable).filter(|own| !own.is_empty());
        own.map_or_else(|| home.join(usual), PathBuf::from)
    })
}

pub(crate) struct AgentLimits {
    folder: PathBuf,
    providers: Providers,
    /// `None` only while this is dropped.
    checks: Option<Checks>,
    /// Every thread that asks a tool shares it.
    asking: Arc<()>,
    /// Codex and Claude Code.
    readers: [Limits; 2],
    settings: Saved,
    /// Nothing is asked before this, so a restart asks no sooner.
    from: Instant,
    started: bool,
    states: Vec<State>,
    shared: Shared,
    computer: String,
    interval: Duration,
}

impl AgentLimits {
    /// `computer` is its ID on the Hub, and `interval` the time between two uploads.
    pub(crate) fn open(
        folder: &Path,
        chosen: &[&'static str],
        computer: &str,
        interval: Duration,
    ) -> io::Result<Self> {
        let renewals = Renewals::new(folder);
        Self::open_with(
            folder,
            chosen,
            computer,
            interval,
            move |job, history| match &job.wanted.origin {
                Origin::Codex(profile) => codex_limits::read_beside(profile, history, job),
                _ => tool_limits::check_in_background(job, &renewals),
            },
        )
    }

    fn open_with(
        folder: &Path,
        chosen: &[&'static str],
        computer: &str,
        interval: Duration,
        check: impl Fn(&Job, &std::sync::Mutex<PathBuf>) -> Result<Quota, Failure>
        + Send
        + Sync
        + 'static,
    ) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let mut settings = Saved::default();
        settings.codex = chosen.contains(&CODEX);
        settings.claude = chosen.contains(&CLAUDE);
        let mut providers = Providers::open(folder, settings, None);
        for entry in CATALOG {
            let saved = providers.set_enabled(entry.id, false);
            let on = chosen.contains(&entry.id);
            let saved = saved.and_then(|()| providers.set_enabled(entry.id, on));
            saved.map_err(io::Error::other)?;
        }
        let [codex, claude] = homes();
        let reader = |source, home, file| Limits::new(source, home, folder.join(file), settings);
        let codex = reader(
            codex_limits::Source::Codex,
            codex,
            "codex-quota-history.json",
        );
        let claude = reader(
            codex_limits::Source::Claude,
            claude,
            "claude-quota-history.json",
        );
        let claude = claude.ask_with(crate::this_computer::claude_probe().map(Command::new));
        let asking = Arc::new(());
        let (asks, history) = (Arc::clone(&asking), codex.history());
        let checks = Checks::new(
            move |job| {
                let _asks = &asks;
                check(job, &history)
            },
            || (),
        );
        let answered = fs::metadata(folder.join(ANSWERED)).and_then(|file| file.modified());
        let since = answered.ok().and_then(|at| at.elapsed().ok());
        let rest = since.map_or(Duration::ZERO, |since| {
            settings.interval().saturating_sub(since)
        });
        Ok(Self {
            folder: folder.to_owned(),
            providers,
            checks: Some(checks),
            asking,
            readers: [codex, claude],
            settings,
            from: Instant::now() + rest,
            started: false,
            states: Vec::new(),
            shared: Shared::default(),
            computer: computer.to_owned(),
            interval: interval.max(settings.interval()),
        })
    }

    /// Asks what is due and takes what came in.
    pub(crate) fn poll(&mut self) {
        let Some(checks) = self.checks.as_mut().filter(|_| Instant::now() >= self.from) else {
            return;
        };
        let [codex, claude] = &mut self.readers;
        if !self.started {
            self.started = true;
            let none = Credentials::open(&self.folder);
            let readers = [&mut *codex, &mut *claude];
            self.providers
                .configure(true, self.settings, &none, None, checks, readers);
        }
        // Nothing is drawn with it.
        codex_limits::refresh_due(
            false,
            [&mut *codex, &mut *claude],
            &Context::default(),
            false,
        );
        if checks.begins() {
            return;
        }
        let now = Utc::now();
        let mut states: Vec<_> = codex.state(None, now).into_iter().collect();
        states.extend(claude.state(None, now));
        states.extend(checks.states());
        let states = limit_readings::arrange(self.providers.shown(), states);
        if self.states == states {
            return;
        }
        self.states = states;
        if self
            .states
            .iter()
            .any(|state| state.status != Status::Pending)
        {
            // Without the file a restart asks at once.
            let _ = fs::write(self.folder.join(ANSWERED), []);
        }
        self.shared
            .update(&self.states, &self.computer, self.interval);
    }

    /// Whether a tool hasn't answered for the first time yet.
    pub(crate) fn waits(&self) -> bool {
        let pending = |state: &State| state.status == Status::Pending;
        Instant::now() >= self.from && (self.states.is_empty() || self.states.iter().any(pending))
    }

    /// The limits for an upload, once there are any. Until then the Hub keeps the earlier ones.
    /// `spend` adds what was spent from balances.
    pub(crate) fn upload(&self, spend: bool) -> Option<Value> {
        let answered = |state: &State| state.status != Status::Pending;
        self.shared
            .upload(spend)
            .filter(|_| self.states.iter().any(answered))
    }

    /// The windows with a percentage. Accounts and balances don't reach the terminal.
    pub(crate) fn rows(&self, language: Language) -> Vec<Row> {
        let quotas = limit_readings::current(self.states.clone(), Utc::now());
        let mut rows = Vec::new();
        for quota in &quotas {
            let entry = quota.provider.entry();
            let windows = quota.windows.iter().filter(|window| window.money.is_none());
            rows.extend(windows.filter_map(|window| {
                Some(Row {
                    vendor: entry.color,
                    name: language.phrase(entry.settings_label),
                    window: window.title(language, true),
                    left: window.left()?,
                    reset: window.reset,
                })
            }));
        }
        rows
    }
}

impl Drop for AgentLimits {
    /// The agent is about to end, and nothing that it started may stay.
    fn drop(&mut self) {
        self.checks = None;
        let start = Instant::now();
        while Arc::strong_count(&self.asking) > 1 && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The IDs in a list with commas, or `None` when one of them isn't a choice.
pub(crate) fn parse(list: &str) -> Option<Vec<&'static str>> {
    let choices = choices();
    let ids = list.split(',').map(str::trim).filter(|id| !id.is_empty());
    ids.map(|id| {
        find(id)
            .map(|entry| entry.id)
            .filter(|id| choices.contains(id))
    })
    .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::windows::limit_readings::{Account, Window};
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    const FIVE: Duration = Duration::from_secs(300);

    fn reading(job: &Job) -> Quota {
        let provider = limit_readings::Provider::find(job.wanted.check).unwrap();
        let reset = Utc::now() + chrono::TimeDelta::hours(2);
        let mut balance = Window::named("Credits".into(), None, None, Some("5".into()), None);
        balance.money = Some(("usd".into(), "5".into()));
        let windows = [
            Window::named(
                "Weekly".into(),
                Some(10_080.0),
                Some(75.0),
                None,
                Some(reset),
            ),
            balance,
        ];
        let mut quota = Quota::read(provider, Utc::now(), job.max_age, windows);
        quota.accounts = vec![Account {
            plan: Some("ada@example.com".into()),
            ..Default::default()
        }];
        quota
    }

    /// Kiro answers and nothing else is asked.
    pub(crate) fn stand_in(folder: &Path) -> AgentLimits {
        AgentLimits::open_with(folder, &["kiro"], "generated", FIVE, |job, _| {
            thread::sleep(Duration::from_millis(50));
            Ok(reading(job))
        })
        .unwrap()
    }

    fn until(limits: &mut AgentLimits, done: impl Fn(&AgentLimits) -> bool) {
        let start = Instant::now();
        while !done(limits) {
            assert!(start.elapsed() < Duration::from_secs(10));
            limits.poll();
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn only_tools_with_a_sign_in_of_their_own_can_be_chosen() {
        let choices = choices();
        for id in ["codex", "claude", "kiro", "opencode", "hermes", "minimax"] {
            assert!(choices.contains(&id), "{id}");
        }
        for id in ["manus", "thirdparty", "typesafe"] {
            assert!(!choices.contains(&id), "{id}");
        }
        assert_eq!(parse(" codex, kiro,"), Some(vec!["codex", "kiro"]));
        assert_eq!(parse(""), Some(vec![]));
        assert_eq!(parse("codex,manus"), None);
        assert_eq!(parse("generated"), None);
    }

    #[test]
    fn the_agent_asks_only_what_was_chosen_and_a_restart_asks_no_sooner() {
        let root = tempfile::tempdir().unwrap();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let open = |chosen: &[&'static str]| {
            let asked = Arc::clone(&asked);
            AgentLimits::open_with(root.path(), chosen, "generated", FIVE, move |job, _| {
                asked.lock().unwrap().push(job.wanted.check);
                match job.wanted.check {
                    "kiro-cli" => Ok(reading(job)),
                    _ => Err(Status::NotSetUp.into()),
                }
            })
            .unwrap()
        };
        let mut limits = open(&["kiro", "muse"]);
        assert!(limits.waits() && limits.upload(false).is_none());
        until(&mut limits, |limits| !limits.waits());
        let mut checks = asked.lock().unwrap().clone();
        checks.sort_unstable();
        assert_eq!(checks, ["kiro-cli", "muse"]);

        let upload = limits.upload(false).unwrap();
        assert_eq!(upload["refreshMs"], 300_000);
        let rows = upload["providers"].as_array().unwrap();
        let seen: Vec<_> = rows
            .iter()
            .map(|row| (&row["provider"], &row["status"]))
            .map(|(id, status)| format!("{id} {status}"))
            .collect();
        assert_eq!(seen, [r#""muse" "notConfigured""#, r#""kiro" "ok""#]);
        // The name of an account isn't sent, as in the app.
        assert!(!upload.to_string().contains("ada@"));
        let rows = limits.rows(Language::English);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(
            (row.name, &row.window[..], row.left),
            ("Kiro", "Weekly", 25.0)
        );

        drop(limits);
        let mut again = open(&["kiro"]);
        again.poll();
        assert!(!again.waits() && again.upload(false).is_none());
        assert_eq!(asked.lock().unwrap().len(), 2);
        fs::remove_file(root.path().join(ANSWERED)).unwrap();
        until(&mut open(&["kiro"]), |limits| !limits.waits());
        assert_eq!(asked.lock().unwrap()[2..], ["kiro-cli"]);
    }

    #[test]
    fn a_check_that_still_runs_ends_with_the_agent() {
        let root = tempfile::tempdir().unwrap();
        let running = Arc::new(Mutex::new([false; 2]));
        let seen = Arc::clone(&running);
        let check = move |job: &Job, _: &Mutex<PathBuf>| {
            seen.lock().unwrap()[0] = true;
            while !job.cancelled.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(5));
            }
            seen.lock().unwrap()[1] = true;
            Err(Status::Unavailable.into())
        };
        let mut limits =
            AgentLimits::open_with(root.path(), &["kiro"], "generated", FIVE, check).unwrap();
        until(&mut limits, |_| running.lock().unwrap()[0]);
        assert!(limits.waits());
        drop(limits);
        assert_eq!(*running.lock().unwrap(), [true, true]);
    }
}
