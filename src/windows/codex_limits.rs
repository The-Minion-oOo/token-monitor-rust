pub(super) mod account_switch;
pub(super) mod accounts;
pub(super) mod claude;
pub(super) mod history;
pub(super) mod login;
mod removal;
mod rpc;

use super::hub_receiver::{AccountIdentity, AccountProvider};
use super::limit_checks::{self, Failure, Job, Timing};
use super::limit_readings::{
    Account, Provider, Quota, State as ProviderState, Status, Window, codex_plan,
};
use super::{BenchmarkEvent, emit_benchmark};
use super::{limit_settings, proxy, tray::AccountMenu};
use crate::desktop_look::rows;
use account_switch::Button;
use accounts::{Action, Beside, Choice, Profiles};
use chrono::{DateTime, TimeDelta, Utc};
use eframe::egui::{Context, Ui};
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Instant, SystemTime};

const MAX_AGE: TimeDelta = TimeDelta::minutes(5);

struct Request {
    result: Receiver<Result<Box<Reading>, rpc::Error>>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Request {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Reading(Request),
    Loaded(Box<Reading>),
    Failed(rpc::Error),
}

/// What the last finished check says to the other surfaces. It outlives the page.
#[derive(Default)]
enum Latest {
    #[default]
    Unknown,
    Read(Box<Quota>),
    SignedOut(DateTime<Utc>),
    OtherAccount,
}

pub(super) struct Limits {
    source: Source,
    home: PathBuf,
    history: Arc<Mutex<PathBuf>>,
    state: State,
    latest: Latest,
    settings: limit_settings::Saved,
    /// A timed read that keeps the last reading on screen until it finishes.
    polling: Option<Request>,
    attempted: Option<Instant>,
    /// The key of the account Claude Code uses, and when it was read.
    account_key: RefCell<claude::OwnKey>,
    timing: Timing,
    /// Keep checking while the page is closed.
    background: bool,
    /// When the sign-in file was written that Codex called signed out.
    signed_out: Option<Option<SystemTime>>,
    /// How the last check ended, and when.
    outcome: Option<(Status, DateTime<Utc>)>,
    accounts: Option<Profiles>,
    /// How Claude Code is asked in the background. Without it only its status line is read.
    command: Option<claude::command::Command>,
    sign_in: Option<claude::sign_in::SignIn>,
    sign_in_message: Option<&'static str>,
    proxy: Option<proxy::Settings>,
    switching: Option<Switch>,
    workers: Vec<thread::JoinHandle<()>>,
    reported: Option<(&'static str, Vec<String>, Option<usize>)>,
}

struct Switch {
    target: Choice,
    commit: bool,
    request: Request,
}

enum ReadMode {
    Current(Option<String>),
    Preview,
    Confirm(String),
}

struct Reading {
    snapshot: rpc::Snapshot,
    history: Option<std::io::Result<Vec<history::Sample>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Codex,
    Claude,
}

/// Keeps the open Limits page current, and what is asked in the background behind any other page. Returns whether
/// Codex has something new.
pub(super) fn refresh_due(
    open: bool,
    [codex, claude]: [&mut Limits; 2],
    ctx: &Context,
    benchmark: bool,
) -> (bool, bool) {
    let received = codex.poll(benchmark);
    let mut changed = claude.poll(benchmark) || received;
    for limits in [codex, claude] {
        if open || limits.in_background() {
            let before = limits.outcome;
            limits.refresh_when_due(ctx);
            changed |= limits.outcome != before;
        }
    }
    (received, changed)
}

/// Reads the limits of a profile beside the active one. Like every read of Codex, this asks its
/// app server and leaves the sign-in of the folder alone.
pub(super) fn read_beside(
    profile: &Beside,
    history: &Mutex<PathBuf>,
    job: &Job,
) -> Result<Quota, Failure> {
    let cancelled = &job.cancelled;
    let route = proxy::active().map_err(|_| Status::NotSetUp)?;
    let home = if profile.is_default() {
        profile.home.clone()
    } else {
        accounts::local_home(&profile.home).map_err(|_| Status::NotSetUp)?
    };
    let codex = profile.codex.as_deref();
    let snapshot = account_switch::read(&home, codex, cancelled, route.as_ref());
    let snapshot = snapshot.map_err(|error| error.status())?;
    let samples = snapshot.account.as_ref().and_then(|account| {
        let path = history.lock().ok()?;
        let (checked, windows) = (snapshot.checked, &snapshot.windows);
        let wanted = !cancelled.load(Ordering::Relaxed);
        let record = || history::record(&path, account.binding(), checked, windows, Utc::now());
        wanted.then(record)?.ok()
    });
    let mut quota = snapshot.quota(Provider::CODEX, job.max_age);
    if let Some(samples) = samples {
        quota.history = samples.as_slice().into();
    }
    Ok(quota)
}

impl rpc::Snapshot {
    fn quota(&self, provider: Provider, max_age: TimeDelta) -> Quota {
        let windows = self.windows.iter().map(|window| {
            let bucket = window.bucket.as_deref();
            let mut shown = Window::timed(window.minutes, window.used, window.reset).pool(bucket);
            // The week of a single model counts like the others. Codex has additional pools.
            shown.extra &= provider == Provider::CODEX;
            shown
        });
        let mut quota = Quota::read(provider, self.checked, max_age, windows);
        let key = self.account.as_ref();
        quota.accounts = vec![Account {
            key: key
                .and_then(|account| account.presentation_key.clone())
                .map(|key| AccountIdentity {
                    provider: AccountProvider::Codex,
                    key,
                }),
            plan: if provider == Provider::CLAUDE {
                self.plan.clone()
            } else {
                self.plan.as_deref().and_then(codex_plan)
            },
            credits: self.credits.map(|credits| match credits {
                rpc::Credits::Balance(balance) => balance.to_string(),
                rpc::Credits::Unlimited => "∞".into(),
            }),
            reset_credits: self.reset_credits.map(NonZeroU64::get),
            reset_ends: self.reset_ends.clone(),
            name: key.and_then(|account| account.email.clone()),
            origin: None,
        }];
        quota
    }
}

impl Limits {
    pub fn new(
        source: Source,
        home: PathBuf,
        history: PathBuf,
        settings: limit_settings::Saved,
    ) -> Self {
        let accounts = (source == Source::Codex).then(|| {
            Profiles::open(
                history.with_file_name("codex-quota-profiles.json"),
                home.clone(),
            )
        });
        // The saved proxy began as a Codex setting and keeps that file name.
        let proxy = (source == Source::Codex).then(|| {
            let settings = proxy::Settings::open(history.with_file_name("codex-proxy.json"));
            settings.activate();
            settings
        });
        let history = Arc::new(Mutex::new(history));
        let saved = Arc::clone(&history);
        // What this leaves behind goes at the next start.
        let _ = thread::Builder::new()
            .name("quota-history".into())
            .spawn(move || history::prune(&saved.lock().ok()?, Utc::now()).ok());
        Self {
            source,
            home,
            history,
            state: State::Idle,
            latest: Latest::default(),
            settings,
            polling: None,
            attempted: None,
            account_key: RefCell::default(),
            timing: Timing::default(),
            signed_out: None,
            background: false,
            outcome: None,
            accounts,
            command: None,
            sign_in: None,
            sign_in_message: None,
            proxy,
            switching: None,
            workers: Vec::new(),
            reported: None,
        }
    }

    pub fn ask_with(mut self, command: Option<claude::command::Command>) -> Self {
        self.command = command;
        self
    }

    pub fn close(&mut self) {
        self.state = State::Idle;
        self.polling = None;
        self.attempted = None;
        self.timing = Timing::default();
        self.switching = None;
        if let Some(accounts) = &mut self.accounts {
            accounts.cancel();
        }
        self.reported = None;
    }

    /// Ends the page's own work. A background check carries on.
    pub fn leave(&mut self) {
        if !self.background {
            self.close();
        } else if let Some(accounts) = &mut self.accounts {
            accounts.cancel();
            self.switching = None;
        }
    }

    pub fn configure(&mut self, settings: limit_settings::Saved, background: bool) {
        self.settings = settings;
        self.background = background && self.enabled();
        if !self.enabled() {
            self.close();
            self.latest = Latest::Unknown;
            self.outcome = None;
        }
        let age = self.max_age();
        if let Latest::Read(quota) = &mut self.latest {
            quota.keep_for(age);
        }
    }

    /// The profiles to read beside the active one.
    pub fn beside(&self) -> Vec<Beside> {
        let accounts = self.accounts.as_ref();
        accounts.map(Profiles::beside).unwrap_or_default()
    }

    pub fn profile_name(&self, slot: u64) -> Option<&str> {
        self.accounts.as_ref()?.name(slot)
    }

    /// The added accounts that Codex on this computer can be switched to.
    pub fn switch_buttons(&self) -> Vec<(u64, Button)> {
        let accounts = self.accounts.as_ref().filter(|_| self.enabled());
        accounts.map(Profiles::buttons).unwrap_or_default()
    }

    /// The same accounts for the tray menu. Before the first switch the one of Codex has no slot.
    pub fn menu(&self, ctx: &Context) -> AccountMenu {
        let accounts = self.accounts.as_ref().filter(|_| self.enabled());
        accounts.map(|own| own.menu(ctx)).unwrap_or_default()
    }

    /// Why the last switch failed, once it has ended.
    pub fn switch_ended(&self) -> Option<Option<&'static str>> {
        self.accounts.as_ref()?.switch_ended()
    }

    /// Signs Codex on this computer in to an added account.
    pub fn switch_account(&mut self, slot: u64, ctx: &Context) {
        if let Some(accounts) = &mut self.accounts {
            accounts.ask_switch(slot);
        }
        self.start_account_switch(ctx);
    }

    /// Starts a switch that was clicked. Its account can be in a check, which it waits for.
    fn start_account_switch(&mut self, ctx: &Context) {
        if self.switching.is_none()
            && let Some(accounts) = &mut self.accounts
            && accounts.start_switch(ctx)
        {
            self.polling = None;
        }
    }

    /// The history file of every profile, one writer at a time.
    pub fn history(&self) -> Arc<Mutex<PathBuf>> {
        Arc::clone(&self.history)
    }

    pub fn in_background(&self) -> bool {
        self.background
    }

    /// Brings the next background check forward.
    pub fn check_again(&mut self) {
        self.timing.refresh();
    }

    fn enabled(&self) -> bool {
        match self.source {
            Source::Codex => self.settings.codex,
            Source::Claude => self.settings.claude,
        }
    }

    fn next_check(&self, now: Instant) -> Option<Instant> {
        let due = if self.background {
            Some(self.timing.due(self.settings, now))
        } else {
            self.attempted
                .map(|attempted| attempted + self.timing.interval(self.settings))
        };
        match self.signed_out {
            // After a sign-in in a terminal the limits come without a click.
            Some(before) if self.sign_in_written() != before => Some(now),
            Some(_) => Some(due.map_or(now + limit_checks::LOOK, |due| {
                due.min(now + limit_checks::LOOK)
            })),
            None => due,
        }
    }

    /// Reads the limits again once the refresh interval has passed.
    pub fn refresh_when_due(&mut self, ctx: &Context) {
        self.poll_sign_in();
        let now = Instant::now();
        let Some(due) = self.next_check(now) else {
            return;
        };
        if self.polling.is_some()
            || self.switching.is_some()
            || matches!(self.state, State::Reading(_))
        {
            return;
        }
        if due > now {
            ctx.request_repaint_after(due - now);
            return;
        }
        match self.read_current(ctx) {
            Ok(request) => self.polling = Some(request),
            Err(error) => self.fail(error),
        }
    }

    #[cfg(test)]
    pub(super) fn asked(&self) -> bool {
        self.attempted.is_some()
    }

    /// Whether the last read worked, once it has ended.
    pub fn outcome(&self) -> Option<bool> {
        match self.state {
            State::Reading(_) => None,
            State::Loaded(_) => Some(true),
            State::Idle | State::Failed(_) => Some(false),
        }
    }

    /// How the last read ended.
    pub fn status(&self) -> Status {
        self.outcome.map_or(Status::Idle, |(status, _)| status)
    }

    /// Returns false when these limits can't be read now.
    pub fn refresh(&mut self, ctx: &Context) -> bool {
        if !self.enabled() || self.switching.is_some() {
            return false;
        }
        if matches!(self.state, State::Reading(_)) {
            return true;
        }
        let request = match self.polling.take() {
            Some(request) => Ok(request),
            None => self.read_current(ctx),
        };
        match request {
            Ok(request) => self.state = State::Reading(request),
            Err(error) => self.fail(error),
        }
        true
    }

    /// Only the time of the file is looked at.
    fn sign_in_written(&self) -> Option<SystemTime> {
        let accounts = self.accounts.as_ref();
        let home = accounts.and_then(|accounts| accounts.home(accounts.active()));
        let file = match self.source {
            Source::Codex => home.unwrap_or(&self.home).join("auth.json"),
            Source::Claude => return None,
        };
        file.metadata().and_then(|file| file.modified()).ok()
    }

    fn read_current(&mut self, ctx: &Context) -> Result<Request, rpc::Error> {
        let now = Instant::now();
        self.attempted = Some(now);
        self.signed_out = None;
        self.timing.started(now);
        if self
            .accounts
            .as_ref()
            .is_some_and(|accounts| !accounts.readable())
        {
            return Err(rpc::Error::ProfileSettings);
        }
        let (home, expected, local_only, codex) = self.accounts.as_ref().map_or_else(
            || (self.home.clone(), None, false, None),
            |accounts| {
                (
                    accounts
                        .home(accounts.active())
                        .unwrap_or(&self.home)
                        .to_owned(),
                    accounts.binding().map(str::to_owned),
                    accounts.active() != Choice::Default,
                    accounts.codex_of(accounts.active()),
                )
            },
        );
        self.start(home, codex, ReadMode::Current(expected), local_only, ctx)
    }

    fn start(
        &mut self,
        home: PathBuf,
        codex: Option<PathBuf>,
        mode: ReadMode,
        local_only: bool,
        ctx: &Context,
    ) -> Result<Request, rpc::Error> {
        let route = self
            .proxy
            .as_ref()
            .map(proxy::Settings::route)
            .transpose()
            .map_err(|_| rpc::Error::ProxyConfiguration)?
            .flatten();
        self.workers.retain(|worker| !worker.is_finished());
        let (send, result) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let ctx = ctx.clone();
        let history = Arc::clone(&self.history);
        let source = self.source;
        let command = self.command.clone().filter(|_| self.background);
        let recent = self
            .settings
            .interval()
            .min(MAX_AGE.to_std().unwrap_or_default());
        let worker = thread::Builder::new()
            .name("quota-limits".into())
            .spawn(move || {
                let home = if local_only {
                    accounts::local_home(&home).map_err(|_| rpc::Error::ProfileSettings)
                } else {
                    Ok(home)
                };
                let reading = home.and_then(|home| match source {
                    Source::Codex => {
                        let codex = codex.as_deref();
                        account_switch::read(&home, codex, &worker_cancelled, route.as_ref())
                    }
                    Source::Claude => {
                        claude::read(&home, command.as_ref(), recent, &worker_cancelled)
                    }
                });
                let reading = reading.and_then(|snapshot| {
                    let binding = snapshot.account.as_ref().map(history::Account::binding);
                    let expected = match &mode {
                        ReadMode::Current(expected) => expected.as_deref(),
                        ReadMode::Preview => None,
                        ReadMode::Confirm(expected) => Some(expected.as_str()),
                    };
                    if expected.is_some_and(|expected| Some(expected) != binding) {
                        return Err(rpc::Error::DifferentAccount);
                    }
                    let saved = snapshot.account.as_ref().and_then(|account| {
                        let path = history.lock().ok()?;
                        if worker_cancelled.load(Ordering::Relaxed) {
                            return None;
                        }
                        match mode {
                            ReadMode::Current(_) => {
                                let (checked, windows) = (snapshot.checked, &snapshot.windows);
                                let account = account.binding();
                                Some(history::record(
                                    &path,
                                    account,
                                    checked,
                                    windows,
                                    Utc::now(),
                                ))
                            }
                            ReadMode::Preview => None,
                            ReadMode::Confirm(_) => Some(history::load(&path, account, Utc::now())),
                        }
                    });
                    Ok(Box::new(Reading {
                        snapshot,
                        history: saved,
                    }))
                });
                if send.send(reading).is_ok() {
                    ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
                }
            });
        self.workers.push(worker.map_err(|_| rpc::Error::Start)?);
        Ok(Request { result, cancelled })
    }

    fn receive(&mut self) -> bool {
        let request = match (&self.state, &self.polling) {
            (State::Reading(request), _) | (_, Some(request)) => request,
            _ => return false,
        };
        match request.result.try_recv() {
            Ok(Ok(reading)) => self.load(reading),
            Ok(Err(error)) => self.fail(error),
            Err(mpsc::TryRecvError::Disconnected) => self.fail(rpc::Error::Unavailable),
            Err(mpsc::TryRecvError::Empty) => return false,
        }
        self.polling = None;
        true
    }

    fn fail(&mut self, error: rpc::Error) {
        let status = error.status();
        match error {
            rpc::Error::SignedOut => {
                self.latest = Latest::SignedOut(Utc::now());
                self.signed_out = Some(self.sign_in_written());
            }
            rpc::Error::DifferentAccount => self.latest = Latest::OtherAccount,
            _ => (),
        }
        self.finish_timing(Err(status));
        self.outcome = Some((status, Utc::now()));
        self.state = State::Failed(error);
    }

    fn finish_timing(&mut self, result: Result<&Quota, Status>) {
        let now = Instant::now();
        let started = self.attempted.unwrap_or(now);
        let result = result.map_err(Into::into);
        self.timing
            .finished(result, started, now, limit_checks::random());
    }

    /// Lets the installed Codex sign in to one more account or out of an added one, once that
    /// was clicked.
    fn sign_in_or_out(&mut self, ctx: &Context) {
        let Some(accounts) = &mut self.accounts else {
            return;
        };
        let sign_in = std::mem::take(&mut accounts.logins.asked);
        let sign_out = accounts.removals.confirmed.take();
        if !sign_in && sign_out.is_none() {
            return;
        }
        let route = self.proxy.as_ref().map(proxy::Settings::route).transpose();
        if let Some(choice) = sign_out {
            // Without its proxy Codex isn't started, and only the folder is deleted.
            let proxy_is_valid = route.is_ok();
            let exe = move || proxy_is_valid.then(rpc::executable).flatten();
            accounts.remove(choice, exe, route.ok().flatten().flatten(), ctx);
            return;
        }
        match route {
            Ok(route) => accounts.sign_in(rpc::executable, route.flatten(), ctx),
            Err(_) => {
                let error = rpc::Error::ProxyConfiguration;
                accounts.message = Some(error.message(self.source));
            }
        }
    }

    fn start_switch(&mut self, action: Action, ctx: &Context) {
        if self.switching.is_some() || matches!(self.state, State::Reading(_)) {
            return;
        }
        let Some(accounts) = &mut self.accounts else {
            return;
        };
        if !accounts.readable() {
            return;
        }
        let (target, mode, commit) = match action {
            Action::Check(choice) => {
                accounts.cancel();
                (choice, ReadMode::Preview, false)
            }
            Action::Confirm => {
                let Some((choice, account)) = accounts.preview.take() else {
                    return;
                };
                (
                    choice,
                    ReadMode::Confirm(account.binding().to_owned()),
                    true,
                )
            }
        };
        let Some(home) = accounts.home(target).map(PathBuf::from) else {
            return;
        };
        let codex = accounts.codex_of(target);
        accounts.message = None;
        self.polling = None;
        match self.start(home, codex, mode, target != Choice::Default, ctx) {
            Ok(request) => {
                self.switching = Some(Switch {
                    target,
                    commit,
                    request,
                })
            }
            Err(_) => {
                if let Some(accounts) = &mut self.accounts {
                    accounts.message = Some("Could not start the Codex account check.");
                }
            }
        }
    }

    #[cfg_attr(not(windows), allow(unused_variables))]
    fn receive_switch(&mut self, benchmark: bool) -> bool {
        let Some(switching) = self.switching.take() else {
            return false;
        };
        let outcome = match switching.request.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                self.switching = Some(switching);
                return false;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(rpc::Error::Unavailable),
            Ok(outcome) => outcome,
        };
        let Some(accounts) = &mut self.accounts else {
            return false;
        };
        let mut status = "failed";
        match outcome {
            Ok(reading) => {
                if let Some(account) = &reading.snapshot.account {
                    if switching.commit {
                        match accounts.activate(switching.target, account) {
                            Ok(()) => {
                                self.timing = Timing::default();
                                accounts.message = Some("Switched the Codex limits profile.");
                                self.load(reading);
                                status = "active";
                            }
                            Err(message) => accounts.message = Some(message),
                        }
                    } else {
                        accounts.preview = Some((switching.target, account.clone()));
                        status = "preview";
                    }
                } else {
                    accounts.message =
                        Some("Codex did not confirm this profile’s user and workspace.");
                }
            }
            Err(rpc::Error::DifferentAccount) => {
                accounts.message =
                    Some("The Codex account changed during confirmation. Check the profile again.");
            }
            Err(_) => {
                accounts.message =
                    Some("Could not check this Codex profile. Verify its sign-in and try again.");
            }
        }
        if benchmark {
            emit_benchmark(BenchmarkEvent::CodexProfile {
                status,
                selected: self
                    .accounts
                    .as_ref()
                    .map_or(Choice::Default, Profiles::active),
            });
        }
        status == "active"
    }

    pub fn benchmark_account(&mut self, command: accounts::BenchmarkCommand, ctx: &Context) {
        let Some(accounts) = &mut self.accounts else {
            return;
        };
        use accounts::BenchmarkCommand as Command;
        let status = match command {
            Command::Register(profile) => {
                if accounts.add(profile).is_ok() {
                    "saved"
                } else {
                    "failed"
                }
            }
            Command::Check(choice) => {
                self.start_switch(Action::Check(choice), ctx);
                return;
            }
            Command::Confirm => {
                self.start_switch(Action::Confirm, ctx);
                return;
            }
            Command::Cancel if self.switching.is_none() => {
                accounts.cancel();
                "cancelled"
            }
            Command::Cancel => return,
            Command::Switch(slot) => {
                self.switch_account(slot, ctx);
                return;
            }
        };
        emit_benchmark(BenchmarkEvent::CodexProfile {
            status,
            selected: accounts.active(),
        });
    }

    pub fn proxy_ui(&mut self, ui: &mut Ui) -> bool {
        self.proxy.as_mut().is_some_and(|settings| settings.ui(ui))
    }

    pub fn proxy_source(&self) -> &'static str {
        self.proxy
            .as_ref()
            .map_or("inherited", proxy::Settings::source)
    }

    pub fn benchmark_proxy(&mut self, candidate: proxy::Saved, ctx: &Context) {
        let Some(settings) = &mut self.proxy else {
            return;
        };
        let status = if settings.save(candidate).is_ok() {
            self.close();
            self.refresh(ctx);
            "saved"
        } else {
            "invalid"
        };
        emit_benchmark(BenchmarkEvent::CodexProxy { status });
    }

    pub(super) fn legacy_quota_alert(
        &self,
        now: DateTime<Utc>,
    ) -> Option<crate::desktop_plugins::LegacyCodex<'_>> {
        if self.source != Source::Codex || self.switching.is_some() {
            return None;
        }
        let State::Loaded(reading) = &self.state else {
            return None;
        };
        let snapshot = &reading.snapshot;
        if !fresh(snapshot.checked, now, self.max_age()) {
            return None;
        }
        let mut sessions = snapshot
            .windows
            .iter()
            .filter(|window| window.bucket.is_none() && window.minutes == 300);
        let window = sessions.next()?;
        if sessions.next().is_some() {
            return None;
        }
        let reset = window.reset.filter(|reset| *reset > now)?;
        Some(crate::desktop_plugins::LegacyCodex {
            binding: snapshot.account.as_ref()?.binding(),
            checked: snapshot.checked,
            reset,
            started: reset - TimeDelta::minutes(i64::from(window.minutes)),
        })
    }

    pub(super) fn verified_presentation_key(&self, now: DateTime<Utc>) -> Option<&str> {
        let State::Loaded(reading) = &self.state else {
            return None;
        };
        if !fresh(reading.snapshot.checked, now, self.max_age()) {
            return None;
        }
        reading
            .snapshot
            .account
            .as_ref()?
            .presentation_key
            .as_deref()
    }

    fn load(&mut self, reading: Box<Reading>) {
        let mut quota = reading.snapshot.quota(self.provider(), self.max_age());
        if let Some(Ok(samples)) = &reading.history {
            quota.history = samples.as_slice().into();
        }
        self.finish_timing(Ok(&quota));
        self.outcome = Some((Status::Ready, Utc::now()));
        self.latest = Latest::Read(quota.into());
        self.state = State::Loaded(reading);
    }

    fn provider(&self) -> Provider {
        match self.source {
            Source::Codex => Provider::CODEX,
            Source::Claude => Provider::CLAUDE,
        }
    }

    /// Which profile is selected.
    pub(super) fn active_slot(&self) -> Option<u64> {
        self.accounts.as_ref().map(Profiles::active_slot)
    }

    /// The provider as the limits views show it. `None` while it is turned off.
    pub(super) fn state(&self, local: Option<Quota>, now: DateTime<Utc>) -> Option<ProviderState> {
        self.enabled().then(|| {
            let current = self.choose(local, now);
            let newer = |quota: &Quota| self.outcome.is_none_or(|(_, at)| quota.checked > at);
            let status = match self.outcome {
                _ if current.as_ref().is_some_and(newer) => Status::Ready,
                // Without the CLI, the readings in the local sessions still count.
                Some((Status::NotSetUp, _)) if current.is_some() => Status::Ready,
                Some((status, _)) => status,
                None if self.background || matches!(self.state, State::Reading(_)) => {
                    Status::Pending
                }
                None => Status::Idle,
            };
            let last = || match &self.latest {
                Latest::Read(quota) => Some(Quota::clone(quota)),
                _ => None,
            };
            let quota = current.or_else(last);
            ProviderState {
                provider: self.provider(),
                status,
                signed_in: self.source == Source::Codex
                    && self.reads_default()
                    && status == Status::Ready
                    && quota.is_some(),
                quota,
                account: self.accounts.as_ref().map(Profiles::active_slot),
            }
        })
    }

    /// Leaves out what Claude Code says about an account that claude.ai tells more about.
    pub(super) fn leave_out_known(&self, states: &mut Vec<ProviderState>, now: DateTime<Utc>) {
        let current = |state: &ProviderState| {
            let quota = state.quota.as_ref().filter(|_| state.account.is_some());
            quota.and_then(|quota| quota.current(now))
        };
        let web = states
            .iter()
            .filter(|state| state.provider != self.provider());
        let web = web.filter(|state| state.provider.entry().id == self.provider().entry().id);
        let quotas: Vec<_> = web.filter_map(current).collect();
        if quotas.is_empty() {
            return;
        }
        let Some(own) = self.account_key.borrow_mut().current(&self.home) else {
            return;
        };
        let accounts = quotas.iter().flat_map(|quota| &quota.accounts);
        let mut keys = accounts.filter_map(|account| account.key.as_ref());
        if keys.any(|account| account.key == own) {
            states.retain(|state| state.provider != self.provider());
        }
    }

    /// Whether the readings are of the profile Codex itself uses, not of an added one.
    fn reads_default(&self) -> bool {
        self.accounts.as_ref().is_none_or(|accounts| {
            let active = accounts.active();
            accounts.readable()
                && (active == Choice::Default || accounts.current() == Some(accounts.active_slot()))
        })
    }

    /// The reading every surface shows: the newer of the last check and
    /// `local`, which comes from the files of the default profile.
    pub(super) fn choose(&self, local: Option<Quota>, now: DateTime<Utc>) -> Option<Quota> {
        if !self.enabled() {
            return None;
        }
        let local = local.filter(|local| match self.latest {
            _ if !self.reads_default() => false,
            Latest::SignedOut(at) => local.checked > at,
            Latest::OtherAccount => false,
            Latest::Unknown | Latest::Read(_) => true,
        });
        let read = match &self.latest {
            Latest::Read(quota) => quota.current(now),
            _ => None,
        };
        // Local files know the windows and the plan but not the account or its credits.
        let accounts = read.as_ref().map(|quota| quota.accounts.clone());
        let mut newest = local
            .into_iter()
            .chain(read)
            .max_by_key(|quota| quota.checked)?;
        newest.accounts = accounts.unwrap_or(newest.accounts);
        if let Latest::Read(last) = &self.latest {
            newest.history = Arc::clone(&last.history);
        }
        Some(newest)
    }

    /// A reading stays on screen until the next timed read has had a minute to finish.
    fn max_age(&self) -> TimeDelta {
        match self.source {
            Source::Claude if !self.background => MAX_AGE,
            _ => TimeDelta::from_std(self.settings.interval())
                .map_or(MAX_AGE, |interval| interval + TimeDelta::minutes(1))
                .max(MAX_AGE),
        }
    }

    fn poll(&mut self, benchmark: bool) -> bool {
        let received = self.receive();
        let switched = self.receive_switch(benchmark);
        if let Some(accounts) = &mut self.accounts {
            // A switch names its profile by the place, which a removal can change.
            let removed = self.switching.is_none() && accounts.poll_removal();
            let running = accounts.switching();
            let switched = accounts.poll_switch();
            if benchmark && running && !accounts.switching() {
                emit_benchmark(BenchmarkEvent::CodexProfile {
                    status: if switched { "switched" } else { "not-switched" },
                    selected: accounts.active(),
                });
            }
            if switched {
                // The reading was of the account that Codex had.
                self.latest = Latest::Unknown;
                self.state = State::Idle;
                self.polling = None;
                self.outcome = None;
                self.signed_out = None;
                self.attempted = None;
                self.timing = Timing::default();
                return true;
            }
            if accounts.poll_login() || removed {
                return true;
            }
        }
        received || switched
    }

    /// The Codex profiles in Settings. Returns whether other ones are read beside the active.
    pub fn accounts_ui(&mut self, ui: &mut Ui) -> bool {
        let before = self.beside();
        let busy = matches!(self.state, State::Reading(_));
        if let Some(accounts) = &mut self.accounts
            && let Some(action) = accounts.ui(ui, self.switching.is_some(), busy)
        {
            self.start_switch(action, ui.ctx());
        }
        self.sign_in_or_out(ui.ctx());
        self.start_account_switch(ui.ctx());
        if let State::Failed(error) = &self.state {
            rows::note(ui, error.message(self.source));
        }
        before != self.beside()
    }

    /// Tells a benchmark what the page shows of this provider.
    pub fn report(&mut self, accounts: &[super::limits_view::Account], ctx: &Context) {
        let mut history_samples = None;
        let status = match &self.state {
            State::Idle if !self.enabled() => "disabled",
            State::Idle | State::Reading(_) => "reading",
            State::Failed(rpc::Error::SignedOut) => "signed-out",
            State::Failed(_) => "unavailable",
            State::Loaded(reading) => {
                let snapshot = &reading.snapshot;
                let history = reading.history.as_ref();
                history_samples = history.and_then(|read| read.as_ref().ok()).map(Vec::len);
                if !fresh(snapshot.checked, Utc::now(), self.max_age()) {
                    "stale"
                } else if snapshot.windows.is_empty() && snapshot.credits.is_none() {
                    "empty"
                } else {
                    "current"
                }
            }
        };
        let provider = self.provider();
        let own = accounts
            .iter()
            .filter(|account| account.provider == provider);
        let rows: Vec<_> = own.flat_map(|account| account.rows(ctx)).collect();
        let report = (status, rows, history_samples);
        if self.reported.as_ref() != Some(&report) {
            let rows = report.1.clone();
            emit_benchmark(match self.source {
                Source::Codex => BenchmarkEvent::CodexLimits {
                    status,
                    rows,
                    history_samples,
                },
                Source::Claude => BenchmarkEvent::ClaudeLimits {
                    status,
                    rows,
                    history_samples,
                },
            });
            self.reported = Some(report);
        }
    }
}

impl rpc::Error {
    fn status(&self) -> Status {
        match self {
            Self::SignedOut => Status::SignedOut,
            Self::Unavailable | Self::TimedOut => Status::Unavailable,
            _ => Status::NotSetUp,
        }
    }

    fn message(&self, source: Source) -> &'static str {
        match (source, self) {
            (Source::Claude, Self::Missing) => {
                "Set up the Claude Code status line, then refresh after a reply."
            }
            (Source::Claude, _) => {
                "Could not read the Claude Code status line. Check the setup, then refresh."
            }
            (_, Self::Missing) => {
                "Codex was not found. Install Codex CLI or add codex to PATH, then refresh."
            }
            (_, Self::Start) => "Could not start Codex. Check the installation, then refresh.",
            (_, Self::SignedOut) => "Sign in to Codex, then refresh.",
            (_, Self::Unavailable) => "Check that Codex is signed in, then refresh.",
            (_, Self::TimedOut) => "Codex did not respond in time. Try refreshing again.",
            (_, Self::DifferentAccount) => {
                "This profile’s account changed. Check the profile and confirm again."
            }
            (_, Self::ProfileSettings) => {
                "Check that the saved Codex profile and its local folder are available."
            }
            (_, Self::ProxyConfiguration) => {
                "Check the saved proxy under Advanced in General settings."
            }
        }
    }
}

impl Drop for Limits {
    fn drop(&mut self) {
        self.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn fresh(checked: DateTime<Utc>, now: DateTime<Utc>, max_age: TimeDelta) -> bool {
    checked <= now && now < checked + max_age
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_timed_read_keeps_the_last_reading_and_a_disabled_tool_reads_nothing() {
        let root = tempfile::tempdir().unwrap();
        let settings = |text: &str| {
            std::fs::write(root.path().join("limits.json"), text).unwrap();
            limit_settings::Settings::open(root.path()).saved()
        };
        let input =
            r#"{"rate_limits":{"five_hour":{"used_percentage":12,"resets_at":4102444800}}}"#;
        claude::record(root.path(), None, input.as_bytes(), std::io::sink()).unwrap();
        let ctx = Context::default();
        let mut limits = Limits::new(
            Source::Claude,
            root.path().into(),
            root.path().join("history.json"),
            settings(r#"{"refresh_minutes":1}"#),
        );
        let wait = |limits: &mut Limits| {
            while !limits.poll(false) {
                thread::yield_now();
            }
            assert!(matches!(limits.state, State::Loaded(_)));
        };
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        limits.refresh(&ctx);
        wait(&mut limits);

        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        limits.attempted = Instant::now().checked_sub(std::time::Duration::from_secs(61));
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_some());
        assert!(matches!(limits.state, State::Loaded(_)));
        wait(&mut limits);
        assert!(limits.polling.is_none());

        limits.configure(settings(r#"{"claude":false}"#), true);
        assert!(!limits.refresh(&ctx));
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none() && matches!(limits.state, State::Idle));
    }

    #[test]
    fn a_background_check_outlives_the_page_and_stops_on_sign_out() {
        let root = tempfile::tempdir().unwrap();
        let input =
            r#"{"rate_limits":{"five_hour":{"used_percentage":12,"resets_at":4102444800}}}"#;
        claude::record(root.path(), None, input.as_bytes(), std::io::sink()).unwrap();
        let ctx = Context::default();
        let saved = limit_settings::Saved::default();
        // The local Claude Code file stands in for the Codex request.
        let mut limits = Limits::new(
            Source::Claude,
            root.path().into(),
            root.path().join("history.json"),
            saved,
        );
        let status = |limits: &Limits| limits.state(None, Utc::now()).unwrap().status;
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        assert_eq!(status(&limits), Status::Idle);
        limits.configure(saved, true);
        assert_eq!(status(&limits), Status::Pending);
        limits.refresh_when_due(&ctx);
        limits.leave();
        while !limits.poll(false) {
            thread::yield_now();
        }
        assert_eq!(status(&limits), Status::Ready);
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());

        // A failure keeps the last reading and tries again after a short wait.
        limits.fail(rpc::Error::TimedOut);
        let state = limits.state(None, Utc::now()).unwrap();
        assert_eq!(state.status, Status::Unavailable);
        assert!(state.quota.is_some());
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        limits.check_again();
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.take().is_some());

        limits.fail(rpc::Error::SignedOut);
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        let state = limits.state(None, Utc::now()).unwrap();
        assert_eq!((state.status, state.quota), (Status::SignedOut, None));
        let next = |limits: &Limits| {
            let now = Instant::now();
            limits.next_check(now).unwrap() - now
        };
        limits.attempted = None;
        limits.fail(rpc::Error::SignedOut);
        assert!(next(&limits) <= limit_checks::LOOK && !next(&limits).is_zero());
        // A sign-in in a terminal writes the file, and nobody has to press Refresh.
        limits.source = Source::Codex;
        std::fs::write(root.path().join("auth.json"), "generated").unwrap();
        assert!(next(&limits).is_zero());
        limits.source = Source::Claude;
        limits.check_again();
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_some());
        limits.configure(settings_off(), true);
        assert!(limits.polling.is_none() && limits.state(None, Utc::now()).is_none());
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
    }

    /// A limits page over a Claude Code file, which stands in for a request.
    fn stand_in(root: &std::path::Path) -> Limits {
        let input = r#"{"rate_limits":{"five_hour":{"used_percentage":12}}}"#;
        claude::record(root, None, input.as_bytes(), std::io::sink()).unwrap();
        let history = root.join("history.json");
        Limits::new(Source::Claude, root.into(), history, Default::default())
    }

    #[test]
    fn only_codex_is_checked_behind_other_pages() {
        let ctx = Context::default();
        for (open, polled) in [(false, [true, false]), (true, [true, true])] {
            let roots = [(); 2].map(|()| tempfile::tempdir().unwrap());
            let [mut codex, mut claude] = roots.each_ref().map(|root| stand_in(root.path()));
            codex.configure(Default::default(), true);
            // A page that was read once is due again after its interval.
            claude.attempted = Instant::now().checked_sub(std::time::Duration::from_secs(3600));
            refresh_due(open, [&mut codex, &mut claude], &ctx, false);
            assert_eq!(
                [&codex, &claude].map(|limits| limits.polling.is_some()),
                polled
            );
        }
    }

    #[test]
    fn a_start_drops_old_history_and_leaves_what_it_cant_read() {
        let root = tempfile::tempdir().unwrap();
        let history = root.path().join("history.json");
        let start = |text: &str| {
            std::fs::write(&history, text).unwrap();
            let (home, path) = (root.path().into(), history.clone());
            let limits = Limits::new(Source::Claude, home, path, Default::default());
            // The clean-up holds the other reference until it is done.
            let start = std::time::Instant::now();
            while Arc::strong_count(&limits.history) > 1 {
                assert!(start.elapsed().as_secs() < 10);
                thread::yield_now();
            }
            std::fs::read_to_string(&history).ok()
        };
        let account = |name: &str, days| {
            let checked = Utc::now() - TimeDelta::days(days);
            let checked = checked.to_rfc3339();
            format!(r#""{name}":[{{"checked":"{checked}","windows":[]}}]"#)
        };
        let (old, new) = (account("old", 181), account("new", 1));
        let kept = start(&format!("{{{old},{new}}}")).unwrap();
        assert!(kept.contains("new") && !kept.contains("old"));
        // Without a later reading the clock could just be wrong.
        assert!(start(&format!("{{{old}}}")).unwrap().contains("old"));
        for text in ["{\"old", r#"{"version":2,"accounts":{}}"#] {
            assert_eq!(start(text).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_longer_interval_keeps_the_last_background_reading() {
        let every = |minutes| -> limit_settings::Saved {
            let saved = serde_json::json!({"refresh_minutes": minutes});
            serde_json::from_value(saved).unwrap()
        };
        let root = tempfile::tempdir().unwrap();
        let history = root.path().join("history.json");
        let mut limits = Limits::new(Source::Codex, root.path().into(), history, every(1));
        let windows = [Window::timed(300, 10.0, None)];
        let now = Utc::now();
        limits.latest = Latest::Read(Quota::read(Provider::CODEX, now, MAX_AGE, windows).into());
        let later = now + TimeDelta::minutes(20);
        assert!(limits.choose(None, later).is_none());
        limits.configure(every(30), true);
        assert!(limits.choose(None, later).is_some());
    }

    #[test]
    fn an_existing_profile_starts_no_check() {
        use super::super::limit_checks::{Checks, tests::rest};
        use super::super::limit_credentials::Credentials;
        use super::super::limit_providers::Providers;
        use std::sync::atomic::AtomicUsize;
        let ctx = Context::default();
        let asked = |new_profile: Option<Vec<&str>>| {
            let root = tempfile::tempdir().unwrap();
            let state = root.path();
            std::fs::write(state.join("limits.json"), r#"{"refresh_minutes":1}"#).unwrap();
            let mut credentials = Credentials::open(state);
            let key = super::super::tool_limits::Credential::new("fixture".into(), String::new());
            credentials.save(None, "deepseek", &key).unwrap();
            let mut settings = limit_settings::Settings::open(state);
            let providers = Providers::start(state, settings.saved(), None, new_profile);
            providers.share_switches(&mut settings);
            let count = Arc::new(AtomicUsize::new(0));
            let counted = Arc::clone(&count);
            let mut checks = Checks::new(
                move |_| {
                    counted.fetch_add(1, Ordering::Relaxed);
                    Err(Status::Unavailable.into())
                },
                || (),
            );
            let homes = [(); 2].map(|()| tempfile::tempdir().unwrap());
            let [mut codex, mut claude] = homes.each_ref().map(|home| stand_in(home.path()));
            // What the app does at start, for each frame and for Refresh.
            for _ in 0..3 {
                let limits = [&mut codex, &mut claude];
                providers.configure(
                    true,
                    settings.saved(),
                    &credentials,
                    None,
                    &mut checks,
                    limits,
                );
                for open in [false, true] {
                    refresh_due(open, [&mut codex, &mut claude], &ctx, false);
                }
                checks.refresh(None);
                codex.check_again();
                rest(&mut checks);
            }
            let polled = [codex, claude].map(|limits| limits.attempted.is_some());
            (count.load(Ordering::Relaxed) > 0, polled)
        };
        assert_eq!(asked(None), (false, [false, false]));
        // The same steps do ask once a new profile begins with these. The stand-in for Codex
        // follows the Claude Code switch.
        assert_eq!(
            asked(Some(vec!["codex", "claude", "muse"])),
            (true, [true, true])
        );
    }

    #[test]
    fn a_profile_beside_the_active_one_is_checked_only_while_codex_is_on() {
        use super::super::limit_checks::{Checks, Origin, tests::rest};
        use super::super::limit_credentials::Credentials;
        use super::super::limit_providers::Providers;
        let root = tempfile::tempdir().unwrap();
        let state = root.path();
        let limits = |source| {
            let history = state.join("history.json");
            Limits::new(source, state.into(), history, Default::default())
        };
        let (mut codex, mut claude) = (limits(Source::Codex), limits(Source::Claude));
        let home = state.join("second");
        std::fs::create_dir(&home).unwrap();
        let profile = serde_json::json!({"label": "Second", "home": home});
        let accounts = codex.accounts.as_mut().unwrap();
        accounts
            .add(serde_json::from_value(profile).unwrap())
            .unwrap();
        let history = codex.history();
        // A folder that is gone ends the check before Codex starts.
        std::fs::remove_dir(&home).unwrap();
        let mut checks = Checks::new(
            move |job| {
                let Origin::Codex(profile) = &job.wanted.origin else {
                    panic!("Only the profile is checked");
                };
                read_beside(profile, &history, job)
            },
            || (),
        );
        let credentials = Credentials::open(state);
        let found = Some(vec!["codex"]);
        let mut providers = Providers::start(state, Default::default(), None, found);
        let mut shown = |on| {
            providers.set_enabled("codex", on).unwrap();
            let limits = [&mut codex, &mut claude];
            providers.configure(
                true,
                Default::default(),
                &credentials,
                None,
                &mut checks,
                limits,
            );
            rest(&mut checks);
            let states = checks.states().into_iter();
            states
                .map(|state| (state.provider, state.status, state.account, state.signed_in))
                .collect::<Vec<_>>()
        };
        let second = (Provider::CODEX, Status::NotSetUp, Some(2), false);
        assert_eq!(shown(true), [second]);
        assert_eq!(shown(false), []);
    }

    fn settings_off() -> limit_settings::Saved {
        serde_json::from_str(r#"{"codex":false,"claude":false}"#).unwrap()
    }

    #[test]
    fn every_surface_gets_the_newest_reading_of_the_active_account() {
        let root = tempfile::tempdir().unwrap();
        let settings = |text: &str| {
            std::fs::write(root.path().join("limits.json"), text).unwrap();
            limit_settings::Settings::open(root.path()).saved()
        };
        let now = Utc::now();
        let ago = |seconds| now - TimeDelta::seconds(seconds);
        let local = |seconds| {
            let windows = [Window::timed(300, 10.0, None)];
            let age = TimeDelta::minutes(15);
            Quota::new(Provider::CODEX, ago(seconds), age, windows, now)
        };
        let account = |name: &str| history::Account::codex(name, "workspace").unwrap();
        let reading = |seconds, name: &str| {
            Box::new(Reading {
                snapshot: rpc::Snapshot {
                    checked: ago(seconds),
                    windows: vec![rpc::Window {
                        bucket: None,
                        minutes: 300,
                        used: 20.0,
                        reset: None,
                    }],
                    account: Some(account(name)),
                    plan: Some("plus".into()),
                    credits: Some(rpc::Credits::Balance(12.5)),
                    reset_credits: NonZeroU64::new(2),
                    reset_ends: Vec::new(),
                },
                history: None,
            })
        };
        let request = |outcome| {
            let (send, result) = mpsc::channel();
            send.send(outcome).unwrap();
            Request {
                result,
                cancelled: Arc::default(),
            }
        };
        let mut limits = Limits::new(
            Source::Codex,
            root.path().into(),
            root.path().join("history.json"),
            settings("{}"),
        );
        let finish = |limits: &mut Limits, outcome| {
            limits.state = State::Reading(request(outcome));
            assert!(limits.receive());
        };
        let used = |limits: &Limits, local| {
            let quota = limits.choose(local, now)?;
            quota.windows[0].used
        };
        assert_eq!(used(&limits, local(30)), Some(10.0));

        // The newer reading wins and the page can close.
        finish(&mut limits, Ok(reading(60, "first")));
        limits.close();
        assert_eq!(used(&limits, None), Some(20.0));
        assert_eq!(used(&limits, local(90)), Some(20.0));
        assert_eq!(used(&limits, local(30)), Some(10.0));
        // Newer local windows keep the plan and the credits of the last check.
        let account = &limits.choose(local(30), now).unwrap().accounts[0];
        assert_eq!(
            (account.plan.as_deref(), account.credits.as_deref()),
            (Some("Plus"), Some("12.5"))
        );
        assert_eq!(account.reset_credits, Some(2));
        // A failed check keeps the last reading. A sign-out drops both.
        finish(&mut limits, Err(rpc::Error::Unavailable));
        assert_eq!(used(&limits, None), Some(20.0));
        finish(&mut limits, Err(rpc::Error::SignedOut));
        assert_eq!(used(&limits, local(30)), None);
        finish(&mut limits, Err(rpc::Error::DifferentAccount));
        assert_eq!(used(&limits, local(30)), None);

        limits.configure(settings(r#"{"codex":false}"#), false);
        assert_eq!(used(&limits, local(30)), None);
        limits.configure(settings("{}"), false);
        assert_eq!(used(&limits, local(30)), Some(10.0));

        // Local sessions belong to the default profile.
        let home = tempfile::tempdir().unwrap();
        let profile = serde_json::json!({"label": "Second", "home": home.path()});
        let accounts = limits.accounts.as_mut().unwrap();
        accounts
            .add(serde_json::from_value(profile).unwrap())
            .unwrap();
        limits.switching = Some(Switch {
            target: Choice::Saved(0),
            commit: true,
            request: request(Ok(reading(60, "second"))),
        });
        let signed_in = |limits: &Limits| limits.state(local(30), now).unwrap().signed_in;
        assert!(signed_in(&limits));
        assert!(limits.receive_switch(false));
        assert_eq!(used(&limits, local(30)), Some(20.0));
        assert!(!signed_in(&limits));
        limits.latest = Latest::Unknown;
        assert_eq!(used(&limits, local(30)), None);
    }

    #[test]
    fn a_reading_expires_at_five_minutes() {
        let now = DateTime::from_timestamp(1800000000, 0).unwrap();
        assert!(fresh(now, now + MAX_AGE - TimeDelta::seconds(1), MAX_AGE));
        assert!(!fresh(now, now + MAX_AGE, MAX_AGE));
        assert!(!fresh(now, now - TimeDelta::seconds(1), MAX_AGE));
    }
}
