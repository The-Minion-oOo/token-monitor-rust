pub(super) mod accounts;
pub(super) mod claude;
pub(super) mod history;
mod rpc;

use super::appearance::Palette;
use super::hub_receiver::{AccountIdentity, AccountProvider};
use super::limit_checks::{self, Timing};
use super::limit_readings::{Account, Provider, Quota, State as ProviderState, Status, Window};
use super::{BenchmarkEvent, emit_benchmark, home, limit_settings, proxy};
use crate::desktop_plugins::QuotaReading;
use crate::usage::Tool;
use accounts::{Action, Choice, Profiles};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use std::num::NonZeroU64;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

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
    Read(Quota),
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
    timing: Timing,
    /// Keep checking while the page is closed.
    background: bool,
    /// How the last check ended, and when.
    outcome: Option<(Status, DateTime<Utc>)>,
    accounts: Option<Profiles>,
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

/// Keeps the limits page that is open current, and Codex behind any other page.
pub(super) fn refresh_due(
    open: Option<Source>,
    [codex, claude]: [&mut Limits; 2],
    ctx: &Context,
    benchmark: bool,
) {
    if open == Some(Source::Claude) {
        claude.refresh_when_due(ctx);
    }
    if open == Some(Source::Codex) {
        codex.refresh_when_due(ctx);
    } else if codex.in_background() {
        codex.poll(benchmark);
        codex.refresh_when_due(ctx);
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
        Self {
            source,
            home,
            history: Arc::new(Mutex::new(history)),
            state: State::Idle,
            latest: Latest::default(),
            settings,
            polling: None,
            attempted: None,
            timing: Timing::default(),
            background: false,
            outcome: None,
            accounts,
            proxy,
            switching: None,
            workers: Vec::new(),
            reported: None,
        }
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

    /// Reads the limits again once the refresh interval has passed.
    pub fn refresh_when_due(&mut self, ctx: &Context) {
        let now = Instant::now();
        let due = if self.background {
            self.timing.due(self.settings, now)
        } else {
            let interval = self.timing.interval(self.settings);
            self.attempted.map(|attempted| attempted + interval)
        };
        let Some(due) = due else {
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

    /// Whether the last read worked, once it has ended.
    pub fn outcome(&self) -> Option<bool> {
        match self.state {
            State::Reading(_) => None,
            State::Loaded(_) => Some(true),
            State::Idle | State::Failed(_) => Some(false),
        }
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

    fn read_current(&mut self, ctx: &Context) -> Result<Request, rpc::Error> {
        let now = Instant::now();
        self.attempted = Some(now);
        self.timing.started(now);
        if self
            .accounts
            .as_ref()
            .is_some_and(|accounts| !accounts.readable())
        {
            return Err(rpc::Error::ProfileSettings);
        }
        let (home, expected, local_only) = self.accounts.as_ref().map_or_else(
            || (self.home.clone(), None, false),
            |accounts| {
                (
                    accounts
                        .home(accounts.active())
                        .unwrap_or(&self.home)
                        .to_owned(),
                    accounts.binding().map(str::to_owned),
                    accounts.active() != Choice::Default,
                )
            },
        );
        self.start(home, ReadMode::Current(expected), local_only, ctx)
    }

    fn start(
        &mut self,
        home: PathBuf,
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
        let worker = thread::Builder::new()
            .name("quota-limits".into())
            .spawn(move || {
                let home = if local_only {
                    accounts::local_home(&home).map_err(|_| rpc::Error::ProfileSettings)
                } else {
                    Ok(home)
                };
                let reading = home.and_then(|home| match source {
                    Source::Codex => rpc::read(&home, &worker_cancelled, route.as_ref()),
                    Source::Claude => claude::read(&home),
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
                                Some(history::record(&path, account, &snapshot, Utc::now()))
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
        let status = match error {
            rpc::Error::SignedOut => {
                self.latest = Latest::SignedOut(Utc::now());
                Status::SignedOut
            }
            rpc::Error::DifferentAccount => {
                self.latest = Latest::OtherAccount;
                Status::NotSetUp
            }
            rpc::Error::Unavailable | rpc::Error::TimedOut => Status::Unavailable,
            _ => Status::NotSetUp,
        };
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
        accounts.message = None;
        self.polling = None;
        match self.start(home, mode, target != Choice::Default, ctx) {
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

    pub(super) fn quota_reading(&self, now: DateTime<Utc>) -> Option<QuotaReading<'_>> {
        if self.source != Source::Codex || self.switching.is_some() {
            return None;
        }
        let State::Loaded(reading) = &self.state else {
            return None;
        };
        let snapshot = &reading.snapshot;
        if !fresh(snapshot.checked, now, MAX_AGE) {
            return None;
        }
        let account = snapshot.account.as_ref()?.binding();
        let session = snapshot.quota_session.as_ref()?;
        let reset = session.reset.filter(|reset| *reset > now)?;
        Some(QuotaReading {
            account,
            checked: snapshot.checked,
            reset,
            remaining: 100.0 - session.used,
        })
    }

    fn load(&mut self, reading: Box<Reading>) {
        let snapshot = &reading.snapshot;
        let windows = snapshot.windows.iter().map(|window| {
            Window::timed(window.minutes, window.used, window.reset).pool(window.bucket.as_deref())
        });
        let age = self.max_age();
        let mut quota = Quota::read(self.provider(), snapshot.checked, age, windows);
        let key = snapshot.account.as_ref();
        quota.accounts = vec![Account {
            key: key
                .and_then(|account| account.presentation_key.clone())
                .map(|key| AccountIdentity {
                    provider: AccountProvider::Codex,
                    key,
                }),
            plan: snapshot.plan.clone(),
            credits: snapshot.credits.map(|credits| match credits {
                rpc::Credits::Balance(balance) => balance.to_string(),
                rpc::Credits::Unlimited => "∞".into(),
            }),
            reset_credits: snapshot.reset_credits.map(NonZeroU64::get),
        }];
        self.finish_timing(Ok(&quota));
        self.outcome = Some((Status::Ready, Utc::now()));
        self.latest = Latest::Read(quota);
        self.state = State::Loaded(reading);
    }

    fn provider(&self) -> Provider {
        match self.source {
            Source::Codex => Provider::CODEX,
            Source::Claude => Provider::CLAUDE,
        }
    }

    /// The provider as the limits views show it. `None` while it is turned off.
    pub(super) fn state(&self, local: Option<Quota>, now: DateTime<Utc>) -> Option<ProviderState> {
        self.enabled().then(|| {
            let current = self.choose(local, now);
            let newer = |quota: &Quota| self.outcome.is_none_or(|(_, at)| quota.checked > at);
            let status = match self.outcome {
                _ if current.as_ref().is_some_and(newer) => Status::Ready,
                Some((status, _)) => status,
                None if self.background => Status::Pending,
                None => Status::Idle,
            };
            let last = || match &self.latest {
                Latest::Read(quota) => Some(quota.clone()),
                _ => None,
            };
            ProviderState {
                provider: self.provider(),
                status,
                quota: current.or_else(last),
                account: None,
            }
        })
    }

    /// The reading every surface shows: the newer of the last check and
    /// `local`, which comes from the files of the default profile.
    pub(super) fn choose(&self, local: Option<Quota>, now: DateTime<Utc>) -> Option<Quota> {
        if !self.enabled() {
            return None;
        }
        let default = self
            .accounts
            .as_ref()
            .is_none_or(|accounts| accounts.readable() && accounts.active() == Choice::Default);
        let local = local.filter(|local| match self.latest {
            _ if !default => false,
            Latest::SignedOut(at) => local.checked > at,
            Latest::OtherAccount => false,
            Latest::Unknown | Latest::Read(_) => true,
        });
        let read = match &self.latest {
            Latest::Read(quota) => quota.current(now),
            _ => None,
        };
        // Local files know the windows but not the plan or the credits.
        let accounts = read.as_ref().map(|quota| quota.accounts.clone());
        let mut newest = local
            .into_iter()
            .chain(read)
            .max_by_key(|quota| quota.checked)?;
        newest.accounts = accounts.unwrap_or_default();
        Some(newest)
    }

    /// A reading stays on screen until the next timed read has had a minute to finish.
    fn max_age(&self) -> TimeDelta {
        match self.source {
            Source::Codex => TimeDelta::from_std(self.settings.interval())
                .map_or(MAX_AGE, |interval| interval + TimeDelta::minutes(1))
                .max(MAX_AGE),
            Source::Claude => MAX_AGE,
        }
    }

    pub(super) fn poll(&mut self, benchmark: bool) -> bool {
        let received = self.receive();
        let switched = self.receive_switch(benchmark);
        received || switched
    }

    pub fn ui(&mut self, ui: &mut Ui, benchmark: bool, hub: &mut super::hub_receiver::Receiver) {
        let mut palette = Palette::workspace(ui);
        palette.accent = palette.tool_color(match self.source {
            Source::Codex => Tool::Codex,
            Source::Claude => Tool::Claude,
        });
        let now = Utc::now();
        let max_age = self.max_age();
        let show_used = self.settings.show_used;
        let mut rows = Vec::new();
        let status = egui::ScrollArea::vertical().id_salt("quota-windows").show(ui, |ui| {
            let status = match &self.state {
                State::Idle if !self.enabled() => "disabled",
                State::Idle | State::Reading(_) => "reading",
                State::Failed(rpc::Error::SignedOut) => "signed-out",
                State::Failed(_) => "unavailable",
                State::Loaded(reading) if !fresh(reading.snapshot.checked, now, max_age) => "stale",
                State::Loaded(reading) if reading.snapshot.windows.is_empty() && reading.snapshot.credits.is_none() => "empty",
                State::Loaded(_) => "current",
            };
            let account_key = self.verified_presentation_key(now);
            let account_label = account_key
                .and_then(|key| hub.account_label(key))
                .map(|label| limit_settings::account_label(ui.ctx(), label).into_owned());
            ui.horizontal(|ui| {
                let label = match self.source {
                    Source::Codex => {
                        let (mark, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                        home::tool_mark(ui, mark.center(), Tool::Codex, palette.text);
                        "Codex"
                    }
                    Source::Claude => "Claude Code",
                };
                ui.label(RichText::new(label).strong().monospace());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = match status {
                        "disabled" => "Disabled",
                        "reading" => "Reading…",
                        "signed-out" => "Signed out",
                        "unavailable" => "Unavailable",
                        "stale" => "Out of date",
                        "empty" => "No quota windows",
                        _ if self.source == Source::Claude => "Latest status line",
                        _ => account_label.as_deref().unwrap_or(""),
                    };
                    let response = ui.small(RichText::new(label).monospace().color(palette.secondary));
                    if matches!((&self.source, &self.state), (Source::Codex, State::Failed(rpc::Error::Unavailable))) {
                        let hint = "Codex limits unavailable. Check that Codex is signed in, then refresh.";
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, hint));
                        response.on_hover_text(hint);
                    }
                });
            });
            match &self.state {
                State::Idle | State::Reading(_) => {}
                State::Failed(rpc::Error::Unavailable) if self.source == Source::Codex => {}
                State::Failed(error) => {
                    ui.small(match (self.source, error) {
                        (Source::Claude, rpc::Error::Missing) => "Set up the Claude Code status line, then refresh after a reply.",
                        (Source::Claude, _) => "Could not read the Claude Code status line. Check the setup, then refresh.",
                        (_, rpc::Error::Missing) => "Codex was not found. Install Codex CLI or add codex.exe to PATH, then refresh.",
                        (_, rpc::Error::Start) => "Could not start Codex. Check the installation, then refresh.",
                        (_, rpc::Error::SignedOut) => "Sign in to Codex, then refresh.",
                        (_, rpc::Error::Unavailable) => "Check that Codex is signed in, then refresh.",
                        (_, rpc::Error::TimedOut) => "Codex did not respond in time. Try refreshing again.",
                        (_, rpc::Error::DifferentAccount) => "This profile’s account changed. Check the profile and confirm again.",
                        (_, rpc::Error::ProfileSettings) => "Check that the saved Codex profile and its local folder are available.",
                        (_, rpc::Error::ProxyConfiguration) => "Check the saved proxy under Advanced in General settings.",
                    });
                }
                State::Loaded(record) => {
                    let reading = &record.snapshot;
                    let time_label = match self.source { Source::Codex => "Checked", Source::Claude => "Captured" };
                    let exact = format!("{time_label} {}", local_time(reading.checked));
                    let age = (now - reading.checked).num_minutes();
                    let stale = status == "stale";
                    let mut updated = match (self.source, stale, age) {
                        (Source::Codex, false, 0) => "Updated just now".to_owned(),
                        (Source::Codex, false, 1) => "Updated 1 minute ago".to_owned(),
                        (Source::Codex, false, 2..=59) => format!("Updated {age} minutes ago"),
                        _ => exact.clone(),
                    };
                    if self.settings.show_source && !stale {
                        updated.push_str(match self.source {
                            Source::Codex => " · RPC",
                            Source::Claude => " · Local",
                        });
                    }
                    ui.small(RichText::new(updated).monospace().color(palette.secondary))
                        .on_hover_text(exact);
                    if stale {
                        ui.label(match self.source {
                            Source::Codex => "Refresh to check the current limits.",
                            Source::Claude => "Get a new reply in Claude Code, then refresh.",
                        });
                    } else {
                        let expiry = reading.windows.iter()
                            .filter_map(|window| window.reset)
                            .filter(|&reset| reset > now)
                            .fold(reading.checked + max_age, |end, reset| end.min(reset));
                        let next_update = expiry.min(now + TimeDelta::minutes(1));
                        if let Ok(wait) = (next_update - now).to_std() {
                            ui.ctx().request_repaint_after(wait);
                        }
                        ui.add_space(6.0);
                        show_windows(ui, &reading.windows, now, show_used, palette, benchmark.then_some(&mut rows));
                        if let Some(credits) = reading.credits {
                            let label = match credits {
                                rpc::Credits::Balance(balance) => format!("{balance} credits"),
                                rpc::Credits::Unlimited => "Unlimited".into(),
                            };
                            ui.horizontal(|ui| {
                                ui.small(RichText::new("Credits").monospace().color(palette.secondary));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.small(RichText::new(&label).monospace().strong());
                                });
                            });
                            if benchmark {
                                rows.extend(["Codex reported credits".to_owned(), label]);
                            }
                        }
                        if let Some(resets) = reading.reset_credits {
                            let label = if resets.get() == 1 {
                                "1 reset".to_owned()
                            } else {
                                format!("{resets} resets")
                            };
                            ui.small(RichText::new(&label).monospace().strong());
                            if benchmark {
                                rows.push(label);
                            }
                        }
                    }
                    if let Some(key) = account_key {
                        hub.account_label_ui(ui, key);
                    }
                    show_history(ui, record, account_label.as_deref(), show_used);
                    if benchmark && let Some(label) = account_label {
                        rows.push(label);
                    }
                }
            }
            ui.add_space(6.0);
            ui.separator();
            if let Some(accounts) = &mut self.accounts
                && let Some(action) = accounts.ui(ui, self.switching.is_some(), matches!(self.state, State::Reading(_)))
            {
                self.start_switch(action, ui.ctx());
            }
            status
        }).inner;
        if benchmark {
            let history_samples = match &self.state {
                State::Loaded(reading) => reading
                    .history
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .map(Vec::len),
                _ => None,
            };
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
}

fn show_history(ui: &mut Ui, reading: &Reading, label: Option<&str>, show_used: bool) {
    let Some(account) = &reading.snapshot.account else {
        return;
    };
    ui.collapsing(
        format!("Quota history · {}", label.unwrap_or(&account.label)),
        |ui| match &reading.history {
            Some(Ok(samples)) if !samples.is_empty() => {
                for sample in samples {
                    ui.small(local_time(sample.checked));
                    for window in &sample.windows {
                        let [range, amount, _] = window_text(window, sample.checked, show_used);
                        ui.label(format!("{range} · {amount}"));
                    }
                    ui.separator();
                }
            }
            Some(Err(_)) => {
                ui.small("Could not read or save the quota history.");
            }
            _ => {
                ui.small("No saved quota readings in the last 14 days.");
            }
        },
    );
}

impl Drop for Limits {
    fn drop(&mut self) {
        self.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn show_windows(
    ui: &mut Ui,
    windows: &[rpc::Window],
    now: DateTime<Utc>,
    show_used: bool,
    palette: Palette,
    mut recorded: Option<&mut Vec<String>>,
) {
    let mut show = |ui: &mut Ui, window: &rpc::Window| {
        let [label, amount, reset] = window_text(window, now, show_used);
        if let Some(rows) = &mut recorded {
            rows.extend([label.clone(), amount.clone(), reset.clone()]);
        }
        let percent = window
            .reset
            .is_none_or(|reset| reset > now)
            .then_some(limit_settings::shown(window.used, show_used).0 as f32 / 100.0);
        ui.horizontal_wrapped(|ui| {
            ui.small(RichText::new(label).monospace().color(palette.secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.small(RichText::new(amount).monospace().strong());
            });
        });
        if let Some(value) = percent {
            meter(ui, value, palette);
        }
        if let Some(date) = window.reset.filter(|&date| date > now) {
            ui.small(
                RichText::new(reset_countdown(date - now))
                    .monospace()
                    .color(palette.secondary),
            )
            .on_hover_text(reset);
        } else {
            ui.small(RichText::new(reset).monospace().color(palette.secondary));
        }
        ui.add_space(7.0);
    };
    let minimum_column_width = ui.text_style_height(&egui::TextStyle::Small) * 13.0;
    let rest = match windows {
        [first, second, rest @ ..]
            if first.bucket.is_none()
                && second.bucket.is_none()
                && ui.available_width() >= 2.0 * minimum_column_width =>
        {
            ui.columns(2, |columns| {
                show(&mut columns[0], first);
                show(&mut columns[1], second);
            });
            rest
        }
        _ => windows,
    };
    for window in rest {
        show(ui, window);
    }
}

fn fresh(checked: DateTime<Utc>, now: DateTime<Utc>, max_age: TimeDelta) -> bool {
    checked <= now && now < checked + max_age
}

fn local_time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format("%b %-d, %-I:%M %p (%:z)")
        .to_string()
}

pub(super) fn reset_countdown(until: TimeDelta) -> String {
    let minutes = until.num_minutes();
    let hours = minutes / 60;
    if hours >= 24 {
        format!("Reset {}d {}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("Reset {hours}h {}m", minutes % 60)
    } else if minutes > 0 {
        format!("Reset {minutes}m")
    } else {
        "Reset in less than 1m".into()
    }
}

pub(super) fn meter(ui: &mut Ui, value: f32, palette: Palette) {
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(bar, 3, palette.card);
    if value > 0.0 {
        let fill =
            egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * value, bar.height()));
        ui.painter().rect_filled(fill, 3, palette.accent);
    }
}

fn window_text(window: &rpc::Window, now: DateTime<Utc>, show_used: bool) -> [String; 3] {
    let duration = crate::tray_quota::duration_label(window.minutes);
    let label = match &window.bucket {
        Some(name) => format!("{name} · {duration} window"),
        None => match window.minutes {
            300 => "Session".into(),
            10080 => "Weekly".into(),
            43200 => "Monthly".into(),
            _ => format!("{duration} window"),
        },
    };
    let (amount, reset) = if window.reset.is_some_and(|reset| reset <= now) {
        (
            "Awaiting a new reading".to_string(),
            "Reset time passed · Refresh to check again".to_string(),
        )
    } else {
        let (percent, word) = limit_settings::shown(window.used, show_used);
        (
            format!("{percent:.1}% {word}").replace(".0%", "%"),
            window.reset.map_or_else(
                || "Reset time unavailable".into(),
                |reset| format!("Resets {}", local_time(reset)),
            ),
        )
    };
    [label, amount, reset]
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
        limits.attempted = Instant::now().checked_sub(std::time::Duration::from_secs(3600));
        limits.refresh_when_due(&ctx);
        assert!(limits.polling.is_none());
        let state = limits.state(None, Utc::now()).unwrap();
        assert_eq!((state.status, state.quota), (Status::SignedOut, None));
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
    fn codex_is_checked_behind_every_page_but_its_own() {
        let ctx = Context::default();
        for (open, polled) in [
            (None, [true, false]),
            (Some(Source::Claude), [true, true]),
            (Some(Source::Codex), [true, false]),
        ] {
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
        limits.latest = Latest::Read(Quota::read(Provider::CODEX, now, MAX_AGE, windows));
        let later = now + TimeDelta::minutes(20);
        assert!(limits.choose(None, later).is_none());
        limits.configure(every(30), true);
        assert!(limits.choose(None, later).is_some());
    }

    #[test]
    fn an_existing_profile_starts_no_check() {
        use super::super::limit_checks::Checks;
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
            let providers = Providers::start(state, &mut settings, false, new_profile);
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
                providers.configure(true, settings.saved(), &credentials, &mut checks, limits);
                for open in [None, Some(Source::Claude), Some(Source::Codex)] {
                    refresh_due(open, [&mut codex, &mut claude], &ctx, false);
                }
                checks.refresh();
                codex.check_again();
                thread::sleep(std::time::Duration::from_millis(50));
            }
            let polled = [codex, claude].map(|limits| limits.attempted.is_some());
            (count.load(Ordering::Relaxed) > 0, polled)
        };
        assert_eq!(asked(None), (false, [false, false]));
        // The same steps do ask once a new profile begins with these. The stand-in for Codex
        // follows the Claude Code switch.
        assert_eq!(
            asked(Some(vec!["codex", "claude", "muse"])),
            (true, [true, false])
        );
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
                    quota_session: None,
                    account: Some(account(name)),
                    plan: Some("plus".into()),
                    credits: Some(rpc::Credits::Balance(12.5)),
                    reset_credits: NonZeroU64::new(2),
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
            (Some("plus"), Some("12.5"))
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
        assert!(limits.receive_switch(false));
        assert_eq!(used(&limits, local(30)), Some(20.0));
        limits.latest = Latest::Unknown;
        assert_eq!(used(&limits, local(30)), None);
    }

    #[test]
    fn hides_remaining_at_reset_and_expires_reading_at_five_minutes() {
        let now = DateTime::from_timestamp(1800000000, 0).unwrap();
        let reset = now + TimeDelta::seconds(9);
        let mut window = rpc::Window {
            bucket: None,
            minutes: 300,
            used: 0.0,
            reset: Some(reset),
        };
        assert_eq!(window_text(&window, now, false)[1], "100% left");
        assert_eq!(window_text(&window, now, true)[1], "0% used");
        assert_eq!(
            window_text(&window, reset, false)[1],
            "Awaiting a new reading"
        );
        window.reset = None;
        window.used = 100.0;
        assert_eq!(
            window_text(&window, now, false)[1..],
            ["0% left", "Reset time unavailable"]
        );
        assert!(fresh(now, now + MAX_AGE - TimeDelta::seconds(1), MAX_AGE));
        assert!(!fresh(now, now + MAX_AGE, MAX_AGE));
        assert!(!fresh(now, now - TimeDelta::seconds(1), MAX_AGE));
    }
}
