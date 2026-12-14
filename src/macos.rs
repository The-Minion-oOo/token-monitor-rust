mod bubble;
mod edge_dock;
mod notch;
mod panel;
mod platform;
mod preferences;
mod readout;

use crate::agent::scan::Scanner;
use crate::desktop_ui::{ThemeChoice, format_tokens, icon_pixels, token_total, usage_row};
use crate::edge_geometry::{Edge, Mode as DockMode};
use crate::notch_geometry::NotchMode;
use crate::scanner_report::{ModelReport, ScannerClient, Tool, shared_model_label};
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
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{mpsc as async_channel, oneshot};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const TITLE: &str = "Token Monitor Rust";
const REFRESH: Duration = Duration::from_secs(60);
const PERIODS: [&str; 3] = ["Today", "This Month", "All Time"];

struct Options {
    scanner: PathBuf,
    profile: PathBuf,
    benchmark: bool,
    login_changes: bool,
}

impl Options {
    fn parse() -> io::Result<Self> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Invalid desktop option.");
        let mut args = std::env::args_os().skip(1);
        let mut scanner = None;
        let mut profile = None;
        let mut benchmark = false;
        while let Some(arg) = args.next() {
            let mut value = || {
                args.next()
                    .filter(|path| !path.is_empty() && !path.as_encoded_bytes().starts_with(b"-"))
                    .map(PathBuf::from)
                    .ok_or_else(invalid)
            };
            match arg.to_str() {
                Some("--scanner") => scanner = Some(value()?),
                Some("--profile") => profile = Some(value()?),
                Some("--benchmark") => benchmark = true,
                _ => return Err(invalid()),
            }
        }
        let scanner = scanner
            .or_else(|| {
                let exe = std::env::current_exe().ok()?;
                let resource = exe.parent()?.join("../Resources/tokscale");
                resource.is_file().then_some(resource)
            })
            .unwrap_or_else(|| PathBuf::from("tokscale"));
        let login_changes = !benchmark && profile.is_none();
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
        })
    }
}

pub(crate) fn run() -> eframe::Result {
    let options = Options::parse().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let initial = Preferences::read(&options.profile);
    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([420.0, 610.0])
        .with_min_inner_size([300.0, 380.0])
        .with_icon(egui::IconData {
            rgba: icon_pixels(),
            width: 32,
            height: 32,
        });
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport,
            ..Default::default()
        },
        Box::new(move |context| Ok(Box::new(Desktop::new(&context.egui_ctx, options, initial)?))),
    )
}

type Reports = [ModelReport; 3];

struct Collector {
    refresh: async_channel::Sender<()>,
    updates: Receiver<io::Result<Reports>>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Collector {
    fn new(ctx: Context, exe: PathBuf, profile: PathBuf) -> io::Result<Self> {
        let cache = profile.join("tokscale");
        std::fs::create_dir_all(&cache)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (refresh, mut commands) = async_channel::channel(1);
        let (send, updates) = mpsc::channel();
        let (shutdown, mut closing) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("usage collection".into())
            .spawn(move || {
                runtime.block_on(async {
                    let clients = [Tool::Codex, Tool::Claude].map(|tool| ScannerClient {
                        tool,
                        id: tool.scanner_id(),
                    });
                    let scanner = match Scanner::new(&exe, clients.to_vec(), cache) {
                        Ok(scanner) => scanner,
                        Err(error) => {
                            let _ = send.send(Err(error));
                            ctx.request_repaint();
                            return;
                        }
                    };
                    loop {
                        let result = tokio::select! {
                            biased;
                            _ = &mut closing => return,
                            result = scanner.reports() => result,
                        };
                        if send.send(result).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                        tokio::select! {
                            biased;
                            _ = &mut closing => return,
                            _ = commands.recv() => {},
                            _ = tokio::time::sleep(REFRESH) => {},
                        }
                    }
                });
            })?;
        Ok(Self {
            refresh,
            updates,
            shutdown: Some(shutdown),
            worker: Some(worker),
        })
    }
}

impl Drop for Collector {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Page {
    Home,
    Dashboard,
    Settings,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Dashboard => "Dashboard",
            Self::Settings => "Settings",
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

fn tray(sender: &Sender<Action>, ctx: &Context) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    for (id, label) in [
        ("home", "Home"),
        ("dashboard", "Dashboard"),
        ("settings", "Settings"),
        ("refresh", "Refresh"),
        ("quit", "Quit"),
    ] {
        menu.append(&MenuItem::with_id(id, label, true, None))?;
    }
    let tray = TrayIconBuilder::new()
        .with_tooltip(TITLE)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(Icon::from_rgba(icon_pixels(), 32, 32)?)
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
    actions: Receiver<Action>,
    page: Page,
    period: usize,
    preferences: Preferences,
    notch: Notch,
    dock: Dock,
    bubble: Bubble,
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
            actions,
            page: Page::Home,
            period: 0,
            preferences,
            notch: Notch::new(codex),
            dock: Dock::default(),
            bubble: Bubble::default(),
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
                    Page::Settings => return,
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
            Page::Settings => WindowMode::Normal,
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        self.preferences.ui(ui, &edge_dock::displays());
        ui.separator();
        ui.heading("Launch");
        let status = self.login.status();
        ui.label(format!("Start at Login · {}", status.label()));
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
                Ok(reports) => {
                    self.reports = Some(reports);
                    self.error = None;
                    self.generation += 1;
                }
                Err(error) => self.error = Some(error),
            }
            self.pending_report = true;
        }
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
        }
        if open_home || bubble.opened {
            self.action(ctx, frame, Action::Open(Page::Home));
        }
        if !self.visible {
            self.emit(ctx, frame);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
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
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.page, Page::Home, Page::Home.label());
                ui.selectable_value(&mut self.page, Page::Dashboard, Page::Dashboard.label());
                ui.selectable_value(&mut self.page, Page::Settings, Page::Settings.label());
                if ui.button("Refresh").clicked() {
                    self.action(ui.ctx(), frame, Action::Refresh);
                }
            });
            if previous != self.page {
                self.preferences.cancel_capture();
            }
            if self.page == Page::Settings {
                egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui));
                return;
            }
            ui.horizontal_wrapped(|ui| {
                for (period, label) in PERIODS.into_iter().enumerate() {
                    ui.selectable_value(&mut self.period, period, label);
                }
            });
            ui.separator();
            if let Some(error) = &self.error {
                ui.label(error.to_string());
                if self.reports.is_some() {
                    ui.label("Showing the last successful collection.");
                }
            }
            if let Some(report) = self.reports.as_ref().map(|reports| &reports[self.period]) {
                egui::ScrollArea::vertical().show(ui, |ui| show_report(ui, self.page, report));
            } else if self.error.is_none() {
                ui.spinner();
                ui.label("Collecting usage…");
            }
        });
        self.emit(ui.ctx(), frame);
    }
}

fn show_report(ui: &mut Ui, page: Page, report: &ModelReport) {
    let total = report.tool_totals().into_iter().sum::<u128>();
    let (cost, unpriced) = report.pricing_totals();
    let (text, secondary) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    token_total(ui, total, text, secondary);
    if total > 0 && unpriced == total {
        ui.label("Cost unavailable");
    } else {
        ui.label(format!("${cost:.4} USD"));
    }
    if unpriced > 0 {
        ui.label(format!("{} unpriced tokens", format_tokens(unpriced)));
    }
    ui.separator();
    for tool in [Tool::Codex, Tool::Claude] {
        let count = report.tools.get(&tool).map_or(0, |row| row.tokens.total());
        usage_row(ui, tool.name(), count);
        if page == Page::Dashboard
            && let Some(models) = report.models.get(&tool)
        {
            ui.indent(tool.id(), |ui| {
                for (model, usage) in models {
                    usage_row(ui, shared_model_label(model), usage.tokens.total());
                }
            });
        }
    }
}
