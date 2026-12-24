mod appimage;
mod credentials;
mod launch;
mod settings;
mod tray;

use crate::desktop_import;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_plugins::{self, PageAction as PluginPageAction};
use crate::desktop_ui::ThemeChoice;
use crate::desktop_usage::{Collector, LaunchArgs, PERIODS, Reports, TITLE, usage_view, viewport};
use eframe::egui::{self, Context, Ui, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::json;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use zeroize::Zeroizing;

const APP_ID: &str = "token-monitor-rust";

pub(crate) fn run() -> eframe::Result {
    let app_error = |error| eframe::Error::AppCreation(Box::new(error));
    let LaunchArgs {
        scanner,
        profile,
        benchmark,
    } = LaunchArgs::parse().map_err(app_error)?;
    let import_scanner = scanner.clone();
    let exe = std::env::current_exe().ok();
    let image = exe.as_deref().and_then(appimage::AppImage::detect);
    let program = match &image {
        Some(image) => image.file.as_deref(),
        None => exe.as_deref(),
    };
    let import_program = program.map(PathBuf::from);
    let launch = program
        .filter(|_| profile.is_none())
        .and_then(|program| launch::Entry::open(program, scanner.as_deref()).ok());
    let scanner = scanner
        .or_else(|| image.map(|image| image.scanner))
        .unwrap_or_else(|| PathBuf::from("tokscale"));
    let profile = profile.or_else(default_profile).ok_or_else(|| {
        app_error(io::Error::other(
            "The Linux application state folder is unavailable.",
        ))
    })?;
    let _instance = match crate::profile_json::lock_directory(&profile, "app.lock") {
        // A second launch leaves the profile to the running app, as on Windows.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        lock => lock.map_err(app_error)?,
    };
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: viewport().with_app_id(APP_ID),
            ..Default::default()
        },
        Box::new(move |context| {
            let ctx = &context.egui_ctx;
            let collector = Collector::new(ctx.clone(), scanner, profile.clone())?;
            let settings = settings::Settings::open(ctx, &profile);
            let provider_status = crate::desktop_status::Status::open(&profile, benchmark);
            let discord = crate::discord_presence::Presence::open(&profile, benchmark);
            let plugins = desktop_plugins::Plugins::open(&profile, benchmark);
            let language = desktop_locale::Settings::open(&profile, ctx, benchmark);
            let import = desktop_import::Wizard::open(&profile);
            let (sender, actions) = mpsc::channel();
            let tray = tray::Worker::start(ctx.clone(), sender.clone()).ok();
            if benchmark {
                listen_for_benchmark(ctx.clone(), sender);
            }
            Ok(Box::new(Desktop {
                collector,
                settings,
                provider_status,
                discord,
                plugins,
                language,
                import,
                import_program,
                import_scanner,
                page: Page::Home,
                period: 0,
                reports: None,
                error: None,
                actions,
                _tray: tray,
                tray_ready: false,
                backend: None,
                visible: true,
                size: egui::Vec2::ZERO,
                launch,
                launch_error: false,
                benchmark,
                pending_report: true,
                generation: 0,
            }))
        }),
    )
}

fn default_profile() -> Option<PathBuf> {
    xdg_home("XDG_STATE_HOME", ".local/state").map(|state| state.join(APP_ID))
}

fn xdg_home(key: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(fallback))
        })
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Page {
    Home,
    Dashboard,
    Status,
    Plugins,
    Settings,
}

impl Page {
    fn label(self) -> &'static str {
        Language::English.text(self.title())
    }

    fn title(self) -> Text {
        match self {
            Self::Home => Text::Home,
            Self::Dashboard => Text::Dashboard,
            Self::Status => Text::Status,
            Self::Plugins => Text::Plugins,
            Self::Settings => Text::Settings,
        }
    }
}

enum Action {
    Open(Page),
    Period(usize),
    Refresh,
    CheckProviderStatus,
    DiscordSharing(bool),
    PluginCommand(desktop_plugins::Command),
    Language(Language),
    Quit,
    Toggle,
    Hide,
    TrayReady(bool),
    StartAtLogin(bool),
    Theme(ThemeChoice),
    Zoom(u8),
    HubAddress(String),
    HubAddressDraft(String),
    HubToken(Zeroizing<String>),
    HubTest,
    HubForget,
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint();
    }
}

fn listen_for_benchmark(ctx: Context, sender: Sender<Action>) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let line = Zeroizing::new(line);
            if let Some(action) = benchmark_action(&line) {
                dispatch(&sender, &ctx, action);
            }
        }
    });
}

fn benchmark_action(line: &str) -> Option<Action> {
    if let Some(tag) = line.strip_prefix("language ") {
        return Language::choice(tag).map(Action::Language);
    }
    if let Some(command) = desktop_plugins::Command::parse(line) {
        return Some(Action::PluginCommand(command));
    }
    if let Some(address) = line.strip_prefix("hub-draft ") {
        return Some(Action::HubAddressDraft(address.into()));
    }
    if let Some(address) = line.strip_prefix("hub-address ") {
        return Some(Action::HubAddress(address.into()));
    }
    if let Some(token) = line.strip_prefix("hub-token ") {
        return Some(Action::HubToken(Zeroizing::new(token.into())));
    }
    if let Some(zoom) = line.strip_prefix("zoom ") {
        return zoom.parse().ok().map(Action::Zoom);
    }
    match line {
        "home" => Some(Action::Open(Page::Home)),
        "dashboard" => Some(Action::Open(Page::Dashboard)),
        "provider-status" => Some(Action::Open(Page::Status)),
        "plugins" => Some(Action::Open(Page::Plugins)),
        "provider-status-check" => Some(Action::CheckProviderStatus),
        "discord-on" => Some(Action::DiscordSharing(true)),
        "discord-off" => Some(Action::DiscordSharing(false)),
        "settings" => Some(Action::Open(Page::Settings)),
        "today" => Some(Action::Period(0)),
        "month" => Some(Action::Period(1)),
        "all-time" => Some(Action::Period(2)),
        "refresh" => Some(Action::Refresh),
        "quit" => Some(Action::Quit),
        "hide" => Some(Action::Hide),
        "login-on" => Some(Action::StartAtLogin(true)),
        "login-off" => Some(Action::StartAtLogin(false)),
        "theme-light" => Some(Action::Theme(ThemeChoice::Light)),
        "theme-dark" => Some(Action::Theme(ThemeChoice::Dark)),
        "hub-test" => Some(Action::HubTest),
        "hub-forget" => Some(Action::HubForget),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Backend {
    X11(u64),
    Wayland,
}

impl Backend {
    fn from_frame(frame: &eframe::Frame) -> Option<Self> {
        match frame.window_handle().ok()?.as_raw() {
            RawWindowHandle::Xlib(handle) => Some(Self::X11(handle.window.into())),
            RawWindowHandle::Xcb(handle) => Some(Self::X11(handle.window.get().into())),
            RawWindowHandle::Wayland(_) => Some(Self::Wayland),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::X11(_) => "x11",
            Self::Wayland => "wayland",
        }
    }
}

struct Desktop {
    collector: Collector,
    settings: settings::Settings,
    provider_status: crate::desktop_status::Status,
    discord: crate::discord_presence::Presence,
    plugins: desktop_plugins::Plugins,
    language: desktop_locale::Settings,
    import: desktop_import::Wizard,
    import_program: Option<PathBuf>,
    import_scanner: Option<PathBuf>,
    page: Page,
    period: usize,
    reports: Option<Reports>,
    error: Option<io::Error>,
    actions: Receiver<Action>,
    _tray: Option<tray::Worker>,
    tray_ready: bool,
    backend: Option<Backend>,
    visible: bool,
    size: egui::Vec2,
    launch: Option<launch::Entry>,
    launch_error: bool,
    benchmark: bool,
    pending_report: bool,
    generation: u64,
}

impl Desktop {
    fn refresh(&self) {
        let _ = self.collector.refresh.try_send(());
    }

    fn can_hide(&self) -> bool {
        self.tray_ready && matches!(self.backend, Some(Backend::X11(_)))
    }

    fn show(&mut self, ctx: &Context) {
        self.visible = true;
        if matches!(self.backend, Some(Backend::X11(_))) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else {
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    fn hide(&mut self, ctx: &Context) {
        if self.can_hide() {
            self.visible = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn action(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::CheckProviderStatus => {
                if self.visible && self.page == Page::Status {
                    self.provider_status.check(ctx);
                }
            }
            Action::DiscordSharing(enabled) => self.discord.fixture_sharing(enabled),
            Action::Language(choice) => {
                self.language.choose(choice, ctx);
                self.action(ctx, Action::Open(Page::Settings));
            }
            Action::PluginCommand(command)
                if self.visible
                    && self.page
                        == if command.edits_settings() {
                            Page::Settings
                        } else {
                            Page::Plugins
                        } =>
            {
                if let Some(PluginPageAction::Settings) = self.plugins.command(command, ctx) {
                    self.action(ctx, Action::Open(Page::Settings));
                }
            }
            Action::PluginCommand(_) => {}
            Action::Open(page) => {
                self.open_page(page);
                self.show(ctx);
            }
            Action::Period(period) => self.period = period,
            Action::Refresh => self.refresh(),
            Action::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            Action::Toggle if self.visible && self.can_hide() => self.hide(ctx),
            Action::Toggle => self.show(ctx),
            Action::Hide => self.hide(ctx),
            Action::TrayReady(ready) => {
                self.tray_ready = ready;
                if !ready && !self.visible {
                    self.show(ctx);
                }
            }
            Action::StartAtLogin(enable) => {
                self.launch_error = self
                    .launch
                    .as_mut()
                    .is_some_and(|entry| entry.set(enable).is_err());
            }
            Action::Theme(theme) => self.settings.appearance(ctx, Some(theme), None),
            Action::Zoom(zoom) => self.settings.appearance(ctx, None, Some(zoom)),
            Action::HubAddress(address) => self.settings.set_address(address),
            Action::HubAddressDraft(address) => self.settings.set_address_draft(address),
            Action::HubToken(token) => self.settings.save_secret(token),
            Action::HubTest => self.settings.request(credentials::Operation::Test),
            Action::HubForget => self.settings.request(credentials::Operation::Forget),
        }
        self.pending_report = true;
    }

    fn open_page(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        if self.page == Page::Settings {
            self.settings.leave();
            self.plugins.leave_settings();
        }
        self.page = page;
        if page == Page::Settings {
            self.settings.enter();
        }
    }

    fn launch_state(&self) -> launch::State {
        self.launch
            .as_ref()
            .map_or(launch::State::Unavailable, |entry| entry.state)
    }

    fn discord_today(&self) -> Option<crate::discord_presence::Today> {
        self.reports
            .as_ref()
            .filter(|_| self.error.is_none())
            .and_then(|reports| crate::discord_presence::Today::from_report(&reports[0]))
    }

    fn emit(&mut self) {
        if !self.benchmark || !self.pending_report {
            return;
        }
        self.pending_report = false;
        let window_id = match self.backend {
            Some(Backend::X11(id)) => Some(id),
            _ => None,
        };
        let report = self.reports.as_ref().map(|reports| &reports[self.period]);
        println!(
            "{}",
            json!({
                "backend": self.backend.map(Backend::label),
                "window_id": window_id,
                "size": [self.size.x, self.size.y],
                "visible": self.visible,
                "tray": self.tray_ready,
                "start_at_login": self.launch_state(),
                "settings": self.settings.status(),
                "provider_status": self.provider_status.evidence(),
                "discord": self.discord.evidence(),
                "plugins": self.plugins.evidence(self.visible && self.page == Page::Settings),
                "language": self.language.evidence(),
                "page": self.page.label(),
                "period": PERIODS[self.period],
                "generation": self.generation,
                "tokens": report.map(|report| report.tool_totals().into_iter().sum::<u128>()),
                "model_rows": report.filter(|_| self.page == Page::Dashboard)
                    .map(|report| report.models.values().map(|rows| rows.len()).sum::<usize>()),
                "stale": self.error.is_some(),
            })
        );
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.backend.is_none() {
            self.backend = Backend::from_frame(frame);
        }
        while let Ok(action) = self.actions.try_recv() {
            self.action(ctx, action);
        }
        self.pending_report |= self.settings.poll();
        let visible_status = self.visible
            && self.page == Page::Status
            && ctx.input(|input| input.viewport().minimized != Some(true));
        self.pending_report |= self.provider_status.update(ctx, visible_status);
        self.pending_report |= self.plugins.poll(ctx);
        for result in self.collector.updates.try_iter() {
            match result {
                Ok(None) => continue,
                Ok(Some(reports)) => {
                    self.reports = Some(reports);
                    self.error = None;
                    self.generation += 1;
                }
                Err(error) => self.error = Some(error),
            }
            self.pending_report = true;
        }
        let discord_today = self
            .discord
            .enabled()
            .then(|| self.discord_today())
            .flatten();
        self.pending_report |= self.discord.update(ctx, discord_today);
        if !self.visible {
            self.emit();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.plugins.begin_frame();
        if !self.visible {
            return;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let mut page = self.page;
            ui.horizontal_wrapped(|ui| {
                for choice in [Page::Home, Page::Dashboard, Page::Status, Page::Plugins, Page::Settings] {
                    ui.selectable_value(&mut page, choice, desktop_locale::text(ui, choice.title()));
                }
                if !matches!(page, Page::Status | Page::Plugins) && ui.button(desktop_locale::text(ui, Text::Refresh)).clicked() {
                    self.refresh();
                }
                if self.can_hide() && ui.button(desktop_locale::text(ui, Text::HideToTray)).clicked() {
                    self.action(ui.ctx(), Action::Hide);
                }
            });
            if self.page != page {
                self.open_page(page);
                ui.ctx().request_repaint();
            }
            if self.page == Page::Settings {
                ui.separator();
                self.pending_report |= self.language.ui(ui);
                let state = self.launch_state();
                let mut enabled = matches!(state, launch::State::On | launch::State::EarlierEntry);
                if ui
                    .add_enabled(
                        matches!(state, launch::State::On | launch::State::Off | launch::State::EarlierEntry),
                        egui::Checkbox::new(&mut enabled, desktop_locale::text(ui, Text::StartAtLogin)),
                    )
                    .changed()
                {
                    self.action(ui.ctx(), Action::StartAtLogin(enabled));
                }
                if state == launch::State::OtherEntry {
                    ui.label("A different sign-in entry already exists.");
                } else if state == launch::State::EarlierEntry {
                    ui.label("Sign-in uses an earlier launch path. Turn Start at login off and back on to update it.");
                } else if self.launch_error {
                    ui.label("Could not update Start at login.");
                }
                ui.separator();
                let today = self.discord_today();
                self.settings.ui(ui, |ui| {
                    self.import.ui(ui, |profile| {
                        desktop_import::launch(profile, self.import_program.as_deref(), self.import_scanner.as_deref())
                    });
                    ui.separator();
                    ui.heading(desktop_locale::text(ui, Text::Status));
                    crate::desktop_look::rows::card(ui, "Provider status", |ui| self.provider_status.settings(ui));
                    ui.separator();
                    ui.heading("Discord");
                    self.discord.settings(ui, today);
                    if self.plugins.installed() {
                        ui.separator();
                        self.plugins.settings(ui);
                    }
                });
                return;
            }
            if self.page == Page::Status {
                self.provider_status.page(ui);
                return;
            }
            if self.page == Page::Plugins {
                if let Some(PluginPageAction::Settings) = self.plugins.page(ui) {
                    self.action(ui.ctx(), Action::Open(Page::Settings));
                }
                return;
            }
            usage_view(
                ui,
                &mut self.period,
                self.reports.as_ref(),
                self.error.as_ref(),
                self.page == Page::Dashboard,
            );
        });
        self.size = ui.max_rect().size();
        self.emit();
    }
}
