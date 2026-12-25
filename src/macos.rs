mod bubble;
mod edge_dock;
mod icloud;
mod notch;
mod panel;
mod platform;
mod preferences;
mod readout;
mod usage_totals;
mod widget;

use crate::desktop_import;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::marks;
use crate::desktop_plugins::{self, PageAction as PluginPageAction};
use crate::desktop_ui::ThemeChoice;
use crate::desktop_usage::{Collector, LaunchArgs, PERIODS, Reports, TITLE, usage_view, viewport};
use crate::edge_geometry::{Edge, Mode as DockMode};
use crate::notch_geometry::NotchMode;
use crate::scanner_report::ModelReport;
use bubble::Bubble;
use edge_dock::{Dock, FIXTURE_DISPLAY};
use eframe::egui::{self, Context, Key, Ui, ViewportCommand};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState, hotkey::HotKey};
use notch::Notch;
use platform::{LoginItem, LoginStatus, apply_window_mode, set_window_alpha, window_state};
use preferences::{Preferences, Saved, WindowMode, Zoom};
use readout::{Content, Layout, Period};
use serde_json::json;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::thread;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

struct Options {
    scanner: PathBuf,
    profile: PathBuf,
    benchmark: bool,
    login_changes: bool,
    benchmark_profile: bool,
    scanner_override: Option<PathBuf>,
}

impl Options {
    fn parse() -> io::Result<Self> {
        let LaunchArgs {
            scanner,
            profile,
            benchmark,
        } = LaunchArgs::parse()?;
        let scanner_override = scanner.clone();
        let scanner = scanner
            .or_else(|| {
                let exe = std::env::current_exe().ok()?;
                let resource = exe.parent()?.join("../Resources/tokscale");
                resource.is_file().then_some(resource)
            })
            .unwrap_or_else(|| PathBuf::from("tokscale"));
        let login_changes = !benchmark && profile.is_none();
        let benchmark_profile = benchmark && profile.is_some();
        let profile = profile
            .or_else(|| {
                let home = PathBuf::from(std::env::var_os("HOME")?);
                Some(home.join("Library/Application Support/Token Monitor Rust"))
            })
            .ok_or_else(|| {
                io::Error::other("The macOS application support folder is unavailable.")
            })?;
        Ok(Self {
            scanner,
            profile,
            benchmark,
            login_changes,
            benchmark_profile,
            scanner_override,
        })
    }
}

pub(crate) fn run() -> eframe::Result {
    let options = Options::parse().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let _instance = match crate::profile_json::lock_directory(&options.profile, "app.lock") {
        // A second launch leaves the profile to the running app, as on Windows.
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
        lock => lock.map_err(|error| eframe::Error::AppCreation(Box::new(error)))?,
    };
    let initial = Preferences::read(&options.profile);
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: viewport(),
            ..Default::default()
        },
        Box::new(move |context| Ok(Box::new(Desktop::new(&context.egui_ctx, options, initial)?))),
    )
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

#[derive(Clone, Copy)]
enum Action {
    Open(Page),
    Period(usize),
    Toggle,
    Shortcut(u32),
    Refresh,
    CheckProviderStatus,
    DiscordSharing(bool),
    PluginCommand(desktop_plugins::Command),
    Language(Language),
    Quit,
    Zoom(Zoom),
    Theme(ThemeChoice),
    Mode(Page, WindowMode),
    StartHidden(bool),
    SetShortcut(Option<HotKey>),
    TestShortcutConflict(HotKey),
    NotchMode(NotchMode),
    NotchHover(bool),
    NotchClick,
    NotchPress,
    Dock(DockCommand),
    BubbleEnabled(bool),
    BubbleLayout(Layout),
    BubbleTestDrag(f64, f64, bool),
    BubblePress,
    MenuLayout(Layout),
    WidgetSharing(bool),
    ChooseIcloudFixture,
    IcloudToggle(bool),
    IcloudRefresh,
}

#[derive(Clone, Copy)]
enum DockCommand {
    Mode(DockMode),
    Edge(Edge),
    SelectFixtureDisplay,
    DisplaysChanged(bool),
    Fullscreen(bool),
    Hover(bool),
    Click,
    Press,
}

fn menu_action(id: &str) -> Option<Action> {
    match id {
        "home" => Some(Action::Open(Page::Home)),
        "dashboard" => Some(Action::Open(Page::Dashboard)),
        "settings" => Some(Action::Open(Page::Settings)),
        "refresh" => Some(Action::Refresh),
        "quit" => Some(Action::Quit),
        _ => None,
    }
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint();
    }
}

fn menu(language: Language) -> Result<Menu, tray_icon::menu::Error> {
    let menu = Menu::new();
    for (id, label) in [
        ("home", language.text(Text::Home)),
        ("dashboard", language.text(Text::Dashboard)),
        ("settings", language.text(Text::Settings)),
        ("refresh", language.text(Text::Refresh)),
        ("quit", language.phrase("Quit")),
    ] {
        menu.append(&MenuItem::with_id(id, label, true, None))?;
    }
    Ok(menu)
}

fn tray(sender: &Sender<Action>, ctx: &Context) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let tray = TrayIconBuilder::new()
        .with_tooltip(TITLE)
        .with_menu(Box::new(menu(desktop_locale::language_of(ctx))?))
        .with_menu_on_left_click(false)
        // The menu bar shows it 18 points high, on a Retina display with twice the pixels.
        .with_icon(Icon::from_rgba(marks::app_icon(36), 36, 36)?)
        .build()?;
    let (menu_sender, menu_ctx) = (sender.clone(), ctx.clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        if let Some(action) = menu_action(event.id.as_ref()) {
            dispatch(&menu_sender, &menu_ctx, action);
        }
    })));
    let (tray_sender, tray_ctx) = (sender.clone(), ctx.clone());
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            dispatch(&tray_sender, &tray_ctx, Action::Toggle);
        }
    }));
    Ok(tray)
}

fn benchmark_action(line: &str) -> Option<Action> {
    if let Some(tag) = line.strip_prefix("language ") {
        return Language::choice(tag).map(Action::Language);
    }
    if let Some(command) = desktop_plugins::Command::parse(line) {
        return Some(Action::PluginCommand(command));
    }
    if let Some(shortcut) = line.strip_prefix("shortcut ") {
        return shortcut
            .parse()
            .ok()
            .map(|hotkey| Action::SetShortcut(Some(hotkey)));
    }
    if let Some(shortcut) = line.strip_prefix("shortcut-conflict ") {
        return shortcut.parse().ok().map(Action::TestShortcutConflict);
    }
    if let Some(shortcut) = line.strip_prefix("shortcut-press ") {
        return shortcut.parse().ok().map(Action::Shortcut);
    }
    match line {
        "provider-status" => Some(Action::Open(Page::Status)),
        "plugins" => Some(Action::Open(Page::Plugins)),
        "provider-status-check" => Some(Action::CheckProviderStatus),
        "discord-on" => Some(Action::DiscordSharing(true)),
        "discord-off" => Some(Action::DiscordSharing(false)),
        "today" => Some(Action::Period(0)),
        "month" => Some(Action::Period(1)),
        "all-time" => Some(Action::Period(2)),
        "toggle" => Some(Action::Toggle),
        "zoom-in" => Some(Action::Zoom(Zoom::In)),
        "zoom-out" => Some(Action::Zoom(Zoom::Out)),
        "zoom-reset" => Some(Action::Zoom(Zoom::Reset)),
        "theme-light" => Some(Action::Theme(ThemeChoice::Light)),
        "theme-dark" => Some(Action::Theme(ThemeChoice::Dark)),
        "theme-system" => Some(Action::Theme(ThemeChoice::System)),
        "home-desktop" => Some(Action::Mode(Page::Home, WindowMode::Desktop)),
        "dashboard-floating" => Some(Action::Mode(Page::Dashboard, WindowMode::Floating)),
        "start-hidden" => Some(Action::StartHidden(true)),
        "clear-shortcut" => Some(Action::SetShortcut(None)),
        "notch-auto" => Some(Action::NotchMode(NotchMode::Auto)),
        "notch-pill" => Some(Action::NotchMode(NotchMode::Pill)),
        "notch-off" => Some(Action::NotchMode(NotchMode::Off)),
        "notch-enter" => Some(Action::NotchHover(true)),
        "notch-leave" => Some(Action::NotchHover(false)),
        "notch-click" => Some(Action::NotchClick),
        "notch-press" => Some(Action::NotchPress),
        "dock-auto" => Some(Action::Dock(DockCommand::Mode(DockMode::AutoHide))),
        "dock-always" => Some(Action::Dock(DockCommand::Mode(DockMode::Always))),
        "dock-fullscreen-mode" => Some(Action::Dock(DockCommand::Mode(
            DockMode::FullscreenAutoHide,
        ))),
        "dock-off" => Some(Action::Dock(DockCommand::Mode(DockMode::Off))),
        "dock-left" => Some(Action::Dock(DockCommand::Edge(Edge::Left))),
        "dock-right" => Some(Action::Dock(DockCommand::Edge(Edge::Right))),
        "dock-test-display" => Some(Action::Dock(DockCommand::SelectFixtureDisplay)),
        "dock-display-disconnected" => Some(Action::Dock(DockCommand::DisplaysChanged(false))),
        "dock-display-returned" => Some(Action::Dock(DockCommand::DisplaysChanged(true))),
        "dock-fullscreen-on" => Some(Action::Dock(DockCommand::Fullscreen(true))),
        "dock-fullscreen-off" => Some(Action::Dock(DockCommand::Fullscreen(false))),
        "dock-enter" => Some(Action::Dock(DockCommand::Hover(true))),
        "dock-leave" => Some(Action::Dock(DockCommand::Hover(false))),
        "dock-click" => Some(Action::Dock(DockCommand::Click)),
        "dock-press" => Some(Action::Dock(DockCommand::Press)),
        "bubble-on" => Some(Action::BubbleEnabled(true)),
        "bubble-off" => Some(Action::BubbleEnabled(false)),
        "widgets-on" => Some(Action::WidgetSharing(true)),
        "widgets-off" => Some(Action::WidgetSharing(false)),
        "icloud-fixture" => Some(Action::ChooseIcloudFixture),
        "icloud-on" => Some(Action::IcloudToggle(true)),
        "icloud-off" => Some(Action::IcloudToggle(false)),
        "icloud-refresh" => Some(Action::IcloudRefresh),
        "bubble-today" => Some(Action::BubbleLayout(Layout {
            content: Content::Tokens,
            ..Layout::default()
        })),
        "bubble-drag" => Some(Action::BubbleTestDrag(-120.0, 45.0, false)),
        "bubble-drop" => Some(Action::BubbleTestDrag(-140.0, 50.0, true)),
        "bubble-click" => Some(Action::BubbleTestDrag(1.0, 0.0, true)),
        "bubble-press" => Some(Action::BubblePress),
        "menu-icon" => Some(Action::MenuLayout(Layout::default())),
        "menu-all-time" => Some(Action::MenuLayout(Layout {
            content: Content::TokensAndCost,
            period: Period::AllTime,
            cost_first: true,
        })),
        name => menu_action(name),
    }
}

fn listen_for_benchmark(sender: Sender<Action>, ctx: Context) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(action) = benchmark_action(&line) {
                dispatch(&sender, &ctx, action);
            }
        }
    });
}

struct Desktop {
    collector: Collector,
    tray: Option<TrayIcon>,
    menu_title: Option<String>,
    menu_language: Language,
    actions: Receiver<Action>,
    page: Page,
    period: usize,
    preferences: Preferences,
    notch: Notch,
    dock: Dock,
    bubble: Bubble,
    widgets: Option<widget::Publisher>,
    widget_failed: bool,
    icloud: Option<icloud::Sync>,
    provider_status: crate::desktop_status::Status,
    discord: crate::discord_presence::Presence,
    plugins: desktop_plugins::Plugins,
    language: desktop_locale::Settings,
    import: desktop_import::Wizard,
    import_scanner: Option<PathBuf>,
    applied_mode: Option<WindowMode>,
    login: LoginItem,
    login_error: Option<String>,
    reports: Option<Reports>,
    error: Option<io::Error>,
    visible: bool,
    quitting: bool,
    first_frame: bool,
    hide_after_first_frame: bool,
    startup_transparent: bool,
    benchmark: bool,
    pending_report: bool,
    generation: u64,
}

impl Desktop {
    fn new(ctx: &Context, options: Options, initial: io::Result<Saved>) -> io::Result<Self> {
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        let preferences = Preferences::open(&options.profile, ctx, initial);
        let widgets = widget::Publisher::open(
            &options.profile,
            options.benchmark_profile,
            options.login_changes,
            ctx,
        );
        let icloud = icloud::Sync::open(
            &options.profile,
            options.benchmark_profile,
            options.login_changes,
            ctx,
        );
        let provider_status =
            crate::desktop_status::Status::open(&options.profile, options.benchmark);
        let discord = crate::discord_presence::Presence::open(&options.profile, options.benchmark);
        let plugins = desktop_plugins::Plugins::open(&options.profile, options.benchmark);
        let language = desktop_locale::Settings::open(&options.profile, ctx, options.benchmark);
        let import = desktop_import::Wizard::open(&options.profile);
        let codex = std::env::var_os("CODEX_HOME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex")))
            .unwrap_or_else(|| options.profile.join("codex"));
        let collector = Collector::new(ctx.clone(), options.scanner, options.profile)?;
        let (sender, actions) = mpsc::channel();
        let tray = tray(&sender, ctx)
            .map_err(|error| eprintln!("Could not create the menu bar item: {error}"))
            .ok();
        let (shortcut_sender, shortcut_ctx) = (sender.clone(), ctx.clone());
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                dispatch(&shortcut_sender, &shortcut_ctx, Action::Shortcut(event.id));
            }
        }));
        let visible = !preferences.saved.start_hidden || tray.is_none();
        if preferences.saved.start_hidden && visible {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
        if options.benchmark {
            listen_for_benchmark(sender, ctx.clone());
        }
        Ok(Self {
            collector,
            tray,
            menu_title: None,
            menu_language: desktop_locale::language_of(ctx),
            actions,
            page: Page::Home,
            period: 0,
            preferences,
            notch: Notch::new(codex),
            dock: Dock::default(),
            bubble: Bubble::default(),
            widgets,
            widget_failed: false,
            icloud,
            provider_status,
            discord,
            plugins,
            language,
            import,
            import_scanner: options.scanner_override,
            applied_mode: None,
            login: LoginItem::open(options.login_changes),
            login_error: None,
            reports: None,
            error: None,
            visible,
            quitting: false,
            first_frame: true,
            hide_after_first_frame: false,
            startup_transparent: false,
            benchmark: options.benchmark,
            pending_report: true,
            generation: 0,
        })
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        self.visible = visible;
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else {
            self.preferences.cancel_capture();
        }
        self.pending_report = true;
    }

    fn action(&mut self, ctx: &Context, frame: &eframe::Frame, action: Action) {
        match action {
            Action::Open(page) => {
                self.preferences.cancel_capture();
                if self.page == Page::Settings && page != Page::Settings {
                    self.plugins.leave_settings();
                }
                self.page = page;
                self.set_visible(ctx, true);
            }
            Action::Period(period) => self.period = period,
            Action::Toggle => self.toggle(ctx, frame),
            Action::Shortcut(id) => {
                if self
                    .preferences
                    .registered()
                    .is_some_and(|shortcut| shortcut.id() == id)
                {
                    self.toggle(ctx, frame);
                }
            }
            Action::Refresh => {
                let _ = self.collector.refresh.try_send(());
            }
            Action::CheckProviderStatus => {
                if self.visible && self.page == Page::Status {
                    self.provider_status.check(ctx);
                }
            }
            Action::DiscordSharing(enabled) => self.discord.fixture_sharing(enabled),
            Action::Language(choice) => {
                self.language.choose(choice, ctx);
                self.action(ctx, frame, Action::Open(Page::Settings));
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
                    self.action(ctx, frame, Action::Open(Page::Settings));
                }
            }
            Action::PluginCommand(_) => {}
            Action::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Action::Zoom(zoom) => self.preferences.zoom(ctx, zoom),
            Action::Theme(theme) => {
                let mut next = self.preferences.saved;
                next.theme = theme;
                self.preferences.save(ctx, next);
            }
            Action::Mode(page, mode) => {
                let mut next = self.preferences.saved;
                match page {
                    Page::Home => next.home_mode = mode,
                    Page::Dashboard => next.dashboard_mode = mode,
                    Page::Settings | Page::Status | Page::Plugins => return,
                }
                self.preferences.save(ctx, next);
            }
            Action::StartHidden(hidden) => {
                let mut next = self.preferences.saved;
                next.start_hidden = hidden;
                self.preferences.save(ctx, next);
            }
            Action::SetShortcut(shortcut) => self.preferences.set_shortcut(ctx, shortcut),
            Action::TestShortcutConflict(shortcut) => {
                self.preferences.test_shortcut_conflict(ctx, shortcut);
            }
            Action::NotchMode(mode) => {
                let mut next = self.preferences.saved;
                next.notch = mode;
                self.preferences.save(ctx, next);
            }
            Action::NotchHover(value) => self.notch.benchmark_hover(value),
            Action::NotchClick => self.notch.benchmark_click(),
            Action::NotchPress => self.notch.benchmark_press(),
            Action::Dock(command) => self.dock_command(ctx, command),
            Action::BubbleTestDrag(dx, dy, finished) => self.bubble.test_drag(dx, dy, finished),
            Action::BubblePress => self.bubble.test_press(),
            Action::BubbleEnabled(enabled) => {
                let mut next = self.preferences.saved;
                next.bubble.enabled = enabled;
                self.preferences.save(ctx, next);
            }
            Action::BubbleLayout(layout) => {
                let mut next = self.preferences.saved;
                next.bubble.layout = layout;
                self.preferences.save(ctx, next);
            }
            Action::MenuLayout(layout) => {
                let mut next = self.preferences.saved;
                next.menu_readout = layout;
                self.preferences.save(ctx, next);
            }
            Action::WidgetSharing(enable) => self.share_widgets(enable),
            Action::ChooseIcloudFixture => {
                if let Some(icloud) = &mut self.icloud {
                    icloud.choose_fixture();
                }
            }
            Action::IcloudToggle(enable) => {
                if let Some(icloud) = &mut self.icloud {
                    let reports = self.reports.as_ref().filter(|_| self.error.is_none());
                    icloud.set_enabled(enable, reports);
                }
            }
            Action::IcloudRefresh => {
                if let Some(icloud) = &self.icloud {
                    icloud.refresh();
                }
            }
        }
        self.pending_report = true;
    }

    fn dock_command(&mut self, ctx: &Context, command: DockCommand) {
        let mut next = self.preferences.saved;
        match command {
            DockCommand::Mode(mode) => next.edge_dock.mode = mode,
            DockCommand::Edge(edge) => next.edge_dock.edge = edge,
            DockCommand::SelectFixtureDisplay => {
                self.dock.test_displays(true);
                next.edge_dock.display = Some(FIXTURE_DISPLAY);
            }
            DockCommand::DisplaysChanged(connected) => self.dock.test_displays(connected),
            DockCommand::Fullscreen(fullscreen) => self.dock.test_fullscreen(fullscreen),
            DockCommand::Hover(inside) => self.dock.test_hover(inside),
            DockCommand::Click => self.dock.test_click(),
            DockCommand::Press => self.dock.test_press(),
        }
        if next != self.preferences.saved {
            self.preferences.save(ctx, next);
        }
    }

    fn toggle(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let visible =
            window_state(frame).map_or(self.visible, |state| state.visible && !state.minimized);
        self.set_visible(ctx, !visible);
    }

    fn window_mode(&self) -> WindowMode {
        match self.page {
            Page::Home => self.preferences.saved.home_mode,
            Page::Dashboard => self.preferences.saved.dashboard_mode,
            Page::Settings | Page::Status | Page::Plugins => WindowMode::Normal,
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        self.pending_report |= self.language.ui(ui);
        self.import.ui(ui, |profile| {
            desktop_import::launch(profile, None, self.import_scanner.as_deref())
        });
        self.preferences.ui(ui, &edge_dock::displays());
        ui.separator();
        ui.heading("Launch");
        let status = self.login.status();
        ui.label(format!(
            "{} · {}",
            desktop_locale::text(ui, Text::StartAtLogin),
            status.label()
        ));
        if self.login.can_change() {
            let enable = status == LoginStatus::Off;
            if ui
                .button(if enable { "Turn On" } else { "Turn Off" })
                .clicked()
            {
                self.login_error = self.login.set(enable).err();
            }
            if status == LoginStatus::NeedsApproval && ui.button("Open Login Items").clicked() {
                self.login.system_settings();
            }
        }
        if let Some(error) = &self.login_error {
            ui.label(error);
        }
        ui.separator();
        ui.heading("Widgets");
        let mut enabled = self
            .widgets
            .as_ref()
            .is_some_and(widget::Publisher::sharing);
        if ui
            .add_enabled(
                self.widgets.is_some(),
                egui::Checkbox::new(&mut enabled, "Share usage with macOS widgets"),
            )
            .changed()
        {
            self.share_widgets(enabled);
        }
        if self.widgets.is_none() {
            ui.label("Widget sharing requires macOS 14 or later and a signed build.");
        } else if self.widget_failed {
            ui.label("Could not update the widget's shared usage.");
        }
        if let Some(icloud) = &mut self.icloud {
            ui.separator();
            icloud.settings(ui, self.reports.as_ref().filter(|_| self.error.is_none()));
        }
        ui.separator();
        ui.heading(desktop_locale::text(ui, Text::Status));
        crate::desktop_look::rows::card(ui, "Provider status", |ui| {
            self.provider_status.settings(ui)
        });
        ui.separator();
        ui.heading("Discord");
        let today = self.discord_today();
        self.discord.settings(ui, today);
        if self.plugins.installed() {
            ui.separator();
            self.plugins.settings(ui);
        }
    }

    fn discord_today(&self) -> Option<crate::discord_presence::Today> {
        self.reports
            .as_ref()
            .filter(|_| self.error.is_none())
            .and_then(|reports| crate::discord_presence::Today::from_report(&reports[0]))
    }

    fn share_widgets(&mut self, enable: bool) {
        if let Some(widgets) = &mut self.widgets
            && widgets.set_sharing(enable)
            && enable
            && let Some(reports) = &self.reports
            && self.error.is_none()
        {
            widgets.record(reports);
        }
    }

    fn emit(&mut self, ctx: &Context, frame: &eframe::Frame) {
        if self.benchmark && self.pending_report {
            let window = window_state(frame);
            if !self.visible
                && (self.first_frame
                    || self.hide_after_first_frame
                    || window.as_ref().is_some_and(|window| window.visible))
            {
                ctx.request_repaint_after(Duration::from_millis(10));
                return;
            }
            self.pending_report = false;
            let report = self.reports.as_ref().map(|reports| &reports[self.period]);
            let tokens = report.map(|report| report.tool_totals().into_iter().sum::<u128>());
            let pricing = report.map(ModelReport::pricing_totals);
            println!(
                "{}",
                json!({
                    "page": self.page.label(),
                    "period": PERIODS[self.period],
                    "tokens": tokens,
                    "cost": pricing.map(|(cost, _)| cost),
                    "unpriced": pricing.map(|(_, unpriced)| unpriced),
                    "visible": self.visible,
                    "menu": self.tray.is_some(),
                    "menu_title": self.tray.as_ref().and_then(readout::native_title),
                    "stale": self.error.is_some(),
                    "generation": self.generation,
                    "theme": self.preferences.saved.theme,
                    "zoom": self.preferences.saved.zoom,
                    "start_hidden": self.preferences.saved.start_hidden,
                    "shortcut": self.preferences.registered().map(|shortcut| shortcut.id()),
                    "shortcut_active": self.preferences.registered().is_some(),
                    "settings_error": self.preferences.notice.is_some(),
                    "login": self.login.status(),
                    "login_changes_allowed": self.login.can_change(),
                    "widgets_available": self.widgets.is_some(),
                    "widget_sharing": self.widgets.as_ref().is_some_and(widget::Publisher::sharing),
                    "widget_error": self.widget_failed,
                    "icloud": self.icloud.as_ref().map(icloud::Sync::evidence),
                    "provider_status": self.provider_status.evidence(),
                    "discord": self.discord.evidence(),
                    "plugins": self.plugins.evidence(self.visible && self.page == Page::Settings),
                    "language": self.language.evidence(),
                    "window": window,
                    "notch_mode": self.preferences.saved.notch,
                    "notch": self.notch.status(),
                    "dock_mode": self.preferences.saved.edge_dock.mode,
                    "dock_edge": self.preferences.saved.edge_dock.edge,
                    "dock": self.dock.status(),
                    "bubble_enabled": self.preferences.saved.bubble.enabled,
                    "bubble": self.bubble.status(),
                })
            );
        }
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.first_frame && !self.visible && !self.startup_transparent {
            self.startup_transparent = set_window_alpha(frame, 0.0);
        }
        if std::mem::take(&mut self.hide_after_first_frame) && !self.visible {
            self.set_visible(ctx, false);
        }
        if self.startup_transparent && !self.first_frame {
            if self.visible || window_state(frame).is_some_and(|window| !window.visible) {
                self.startup_transparent = !set_window_alpha(frame, 1.0);
            } else {
                ctx.request_repaint_after(Duration::from_millis(10));
            }
        }
        if !self.quitting
            && self.tray.is_some()
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.set_visible(ctx, false);
        }
        while let Ok(action) = self.actions.try_recv() {
            self.action(ctx, frame, action);
        }
        if self.visible {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::Comma)) {
                self.action(ctx, frame, Action::Open(Page::Settings));
            }
            self.preferences.keys(ctx);
        }
        let mode = self.window_mode();
        if self.applied_mode != Some(mode) && apply_window_mode(frame, mode) {
            self.applied_mode = Some(mode);
            self.pending_report = true;
        }
        while let Ok(update) = self.collector.updates.try_recv() {
            match update {
                Ok(None) => {
                    // Keeps the time of the widget's snapshot current.
                    if let Some((widgets, reports)) =
                        self.widgets.as_ref().zip(self.reports.as_ref())
                    {
                        widgets.record(reports);
                    }
                    continue;
                }
                Ok(Some(reports)) => {
                    if let Some(widgets) = &self.widgets {
                        widgets.record(&reports);
                    }
                    if let Some(icloud) = &self.icloud {
                        icloud.record(Some(&reports));
                    }
                    self.reports = Some(reports);
                    self.error = None;
                    self.generation += 1;
                }
                Err(error) => {
                    if let Some(widgets) = &self.widgets {
                        widgets.stale();
                    }
                    if let Some(icloud) = &self.icloud {
                        icloud.record(None);
                    }
                    self.error = Some(error);
                }
            }
            self.pending_report = true;
        }
        let widget_failed = self.widgets.as_ref().is_some_and(widget::Publisher::failed);
        self.pending_report |= self.widget_failed != widget_failed;
        self.widget_failed = widget_failed;
        self.pending_report |= self.icloud.as_mut().is_some_and(icloud::Sync::poll);
        let visible_status = self.visible
            && !self.quitting
            && self.page == Page::Status
            && ctx.input(|input| input.viewport().minimized != Some(true));
        self.pending_report |= self.provider_status.update(ctx, visible_status);
        self.pending_report |= self.plugins.poll(ctx);
        let discord_today = (self.discord.enabled() && !self.quitting)
            .then(|| self.discord_today())
            .flatten();
        self.pending_report |= self.discord.update(ctx, discord_today);
        let mode = self.preferences.saved.notch;
        let dock = self.preferences.saved.edge_dock;
        let reports = self.reports.as_ref().filter(|reports| {
            self.error.is_none() && reports[0].day == chrono::Local::now().date_naive()
        });
        let report = reports.map(|reports| &reports[0]);
        let today = report
            .filter(|_| mode != NotchMode::Off)
            .map(|report| report.tool_totals().into_iter().sum::<u128>());
        self.pending_report |= self.notch.update(ctx, frame, mode, today);
        let (changed, open_home) = self.dock.update(ctx, dock, report);
        self.pending_report |= changed;
        let bubble = self
            .bubble
            .update(ctx, self.preferences.saved.bubble, reports);
        self.pending_report |= bubble.changed;
        if let Some(position) = bubble.moved
            && self.preferences.saved.bubble.position != Some(position)
        {
            let mut next = self.preferences.saved;
            next.bubble.position = Some(position);
            self.preferences.save(ctx, next);
        }
        if let Some(tray) = &self.tray {
            let next = self.preferences.saved.menu_readout.text(reports);
            self.pending_report |= readout::update_title(tray, &mut self.menu_title, next);
            let language = desktop_locale::language_of(ctx);
            if language != self.menu_language
                && let Ok(menu) = menu(language)
            {
                tray.set_menu(Some(Box::new(menu)));
                self.menu_language = language;
            }
        }
        if open_home || bubble.opened {
            self.action(ctx, frame, Action::Open(Page::Home));
        }
        if !self.visible {
            self.emit(ctx, frame);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.plugins.begin_frame();
        if std::mem::take(&mut self.first_frame) && !self.visible {
            // The native renderer shows its window after the first frame.
            self.hide_after_first_frame = true;
            ui.ctx().request_repaint();
            return;
        }
        if !self.visible {
            return;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let previous = self.page;
            ui.horizontal_wrapped(|ui| {
                for page in [
                    Page::Home,
                    Page::Dashboard,
                    Page::Status,
                    Page::Plugins,
                    Page::Settings,
                ] {
                    ui.selectable_value(
                        &mut self.page,
                        page,
                        desktop_locale::text(ui, page.title()),
                    );
                }
                if !matches!(self.page, Page::Status | Page::Plugins)
                    && ui.button(desktop_locale::text(ui, Text::Refresh)).clicked()
                {
                    self.action(ui.ctx(), frame, Action::Refresh);
                }
            });
            if previous != self.page {
                self.preferences.cancel_capture();
                if previous == Page::Settings {
                    self.plugins.leave_settings();
                }
                ui.ctx().request_repaint();
            }
            if self.page == Page::Settings {
                egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui));
                return;
            }
            if self.page == Page::Status {
                self.provider_status.page(ui);
                return;
            }
            if self.page == Page::Plugins {
                match self.plugins.page(ui) {
                    Some(PluginPageAction::Settings) => {
                        self.action(ui.ctx(), frame, Action::Open(Page::Settings))
                    }
                    Some(PluginPageAction::Choose) => {
                        if let Some(path) = desktop_plugins::choose_mac() {
                            self.plugins.review(path, ui.ctx());
                        }
                    }
                    None => {}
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
            if let Some(icloud) = &self.icloud {
                icloud.show(ui, self.period);
            }
        });
        self.emit(ui.ctx(), frame);
    }
}
