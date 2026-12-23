pub(super) mod accounts;
pub(super) mod claude;
pub(super) mod history;
mod rpc;

use super::appearance::Palette;
use super::{BenchmarkEvent, emit_benchmark, home, proxy};
use crate::desktop_plugins::QuotaReading;
use crate::usage::Tool;
use accounts::{Action, Choice, Profiles};
use chrono::{DateTime, Local, TimeDelta, Utc};
use eframe::egui::{self, Context, RichText, Ui};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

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

pub(super) struct Limits {
    source: Source,
    home: PathBuf,
    history: Arc<Mutex<PathBuf>>,
    state: State,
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

impl Limits {
    pub fn new(source: Source, home: PathBuf, history: PathBuf) -> Self {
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
            accounts,
            proxy,
            switching: None,
            workers: Vec::new(),
            reported: None,
        }
    }

    pub fn close(&mut self) {
        self.state = State::Idle;
        self.switching = None;
        if let Some(accounts) = &mut self.accounts {
            accounts.cancel();
        }
        self.reported = None;
    }

    pub fn refresh(&mut self, ctx: &Context) {
        if matches!(self.state, State::Reading(_)) || self.switching.is_some() {
            return;
        }
        if self
            .accounts
            .as_ref()
            .is_some_and(|accounts| !accounts.readable())
        {
            self.state = State::Failed(rpc::Error::ProfileSettings);
            return;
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
        self.state = match self.start(home, ReadMode::Current(expected), local_only, ctx) {
            Ok(request) => State::Reading(request),
            Err(error) => State::Failed(error),
        };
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
        let State::Reading(request) = &self.state else {
            return false;
        };
        match request.result.try_recv() {
            Ok(Ok(reading)) => self.state = State::Loaded(reading),
            Ok(Err(error)) => self.state = State::Failed(error),
            Err(mpsc::TryRecvError::Disconnected) => {
                self.state = State::Failed(rpc::Error::Unavailable)
            }
            Err(mpsc::TryRecvError::Empty) => return false,
        }
        true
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
                                self.state = State::Loaded(reading);
                                accounts.message = Some("Switched the Codex limits profile.");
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
                selected: accounts.active(),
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
        if !fresh(reading.snapshot.checked, now) {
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
        if !fresh(snapshot.checked, now) {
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
        let mut rows = Vec::new();
        let status = egui::ScrollArea::vertical().id_salt("quota-windows").show(ui, |ui| {
            let status = match &self.state {
                State::Idle | State::Reading(_) => "reading",
                State::Failed(rpc::Error::SignedOut) => "signed-out",
                State::Failed(_) => "unavailable",
                State::Loaded(reading) if !fresh(reading.snapshot.checked, now) => "stale",
                State::Loaded(reading) if reading.snapshot.windows.is_empty() && reading.snapshot.credits.is_none() => "empty",
                State::Loaded(_) => "current",
            };
            let account_key = self.verified_presentation_key(now);
            let account_label = account_key.and_then(|key| hub.account_label(key)).map(str::to_owned);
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
                    let updated = match (self.source, stale, age) {
                        (Source::Codex, false, 0) => "Updated just now".to_owned(),
                        (Source::Codex, false, 1) => "Updated 1 minute ago".to_owned(),
                        (Source::Codex, false, 2..=59) => format!("Updated {age} minutes ago"),
                        _ => exact.clone(),
                    };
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
                            .fold(reading.checked + MAX_AGE, |end, reset| end.min(reset));
                        let next_update = expiry.min(now + TimeDelta::minutes(1));
                        if let Ok(wait) = (next_update - now).to_std() {
                            ui.ctx().request_repaint_after(wait);
                        }
                        ui.add_space(6.0);
                        show_windows(ui, &reading.windows, now, palette, benchmark.then_some(&mut rows));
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
                    show_history(ui, record, account_label.as_deref());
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

fn show_history(ui: &mut Ui, reading: &Reading, label: Option<&str>) {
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
                        let [range, remaining, _] = window_text(window, sample.checked);
                        ui.label(format!("{range} · {remaining}"));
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
    palette: Palette,
    mut recorded: Option<&mut Vec<String>>,
) {
    let mut show = |ui: &mut Ui, window: &rpc::Window| {
        let [label, amount, reset] = window_text(window, now);
        if let Some(rows) = &mut recorded {
            rows.extend([label.clone(), amount.clone(), reset.clone()]);
        }
        let percent = window
            .reset
            .is_none_or(|reset| reset > now)
            .then_some((100.0 - window.used) as f32 / 100.0);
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

fn fresh(checked: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    checked <= now && now < checked + MAX_AGE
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

fn window_text(window: &rpc::Window, now: DateTime<Utc>) -> [String; 3] {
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
    let (remaining, reset) = if window.reset.is_some_and(|reset| reset <= now) {
        (
            "Awaiting a new reading".to_string(),
            "Reset time passed · Refresh to check again".to_string(),
        )
    } else {
        (
            format!("{:.1}% left", 100.0 - window.used).replace(".0%", "%"),
            window.reset.map_or_else(
                || "Reset time unavailable".into(),
                |reset| format!("Resets {}", local_time(reset)),
            ),
        )
    };
    [label, remaining, reset]
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(window_text(&window, now)[1], "100% left");
        assert_eq!(window_text(&window, reset)[1], "Awaiting a new reading");
        window.reset = None;
        window.used = 100.0;
        assert_eq!(
            window_text(&window, now)[1..],
            ["0% left", "Reset time unavailable"]
        );
        assert!(fresh(now, now + MAX_AGE - TimeDelta::seconds(1)));
        assert!(!fresh(now, now + MAX_AGE));
        assert!(!fresh(now, now - TimeDelta::seconds(1)));
    }
}
