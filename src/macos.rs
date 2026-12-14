use crate::agent::scan::Scanner;
use crate::desktop_ui::{format_tokens, icon_pixels, token_total, usage_row};
use crate::scanner_report::{ModelReport, ScannerClient, Tool, shared_model_label};
use eframe::egui::{self, Context, Ui, ViewportCommand};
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
        })
    }
}

pub(crate) fn run() -> eframe::Result {
    let options = Options::parse().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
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
        Box::new(move |context| Ok(Box::new(Desktop::new(&context.egui_ctx, options)?))),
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
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Dashboard => "Dashboard",
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Open(Page),
    Period(usize),
    Toggle,
    Refresh,
    Quit,
}

fn menu_action(id: &str) -> Option<Action> {
    match id {
        "home" => Some(Action::Open(Page::Home)),
        "dashboard" => Some(Action::Open(Page::Dashboard)),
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

fn listen_for_benchmark(sender: Sender<Action>, ctx: Context) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let action = match line.as_str() {
                "today" => Some(Action::Period(0)),
                "month" => Some(Action::Period(1)),
                "all-time" => Some(Action::Period(2)),
                "toggle" => Some(Action::Toggle),
                name => menu_action(name),
            };
            if let Some(action) = action {
                dispatch(&sender, &ctx, action);
            }
        }
    });
}

struct Desktop {
    collector: Collector,
    tray: Option<TrayIcon>,
    actions: Receiver<Action>,
    page: Page,
    period: usize,
    reports: Option<Reports>,
    error: Option<io::Error>,
    visible: bool,
    quitting: bool,
    benchmark: bool,
    pending_report: bool,
    generation: u64,
}

impl Desktop {
    fn new(ctx: &Context, options: Options) -> io::Result<Self> {
        let collector = Collector::new(ctx.clone(), options.scanner, options.profile)?;
        let (sender, actions) = mpsc::channel();
        let tray = tray(&sender, ctx)
            .map_err(|error| eprintln!("Could not create the menu bar item: {error}"))
            .ok();
        if options.benchmark {
            listen_for_benchmark(sender, ctx.clone());
        }
        Ok(Self {
            collector,
            tray,
            actions,
            page: Page::Home,
            period: 0,
            reports: None,
            error: None,
            visible: true,
            quitting: false,
            benchmark: options.benchmark,
            pending_report: true,
            generation: 0,
        })
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        self.visible = visible;
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        self.pending_report = true;
    }

    fn action(&mut self, ctx: &Context, action: Action) {
        match action {
            Action::Open(page) => {
                self.page = page;
                self.set_visible(ctx, true);
            }
            Action::Period(period) => self.period = period,
            Action::Toggle => self.set_visible(ctx, !self.visible),
            Action::Refresh => {
                let _ = self.collector.refresh.try_send(());
            }
            Action::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        self.pending_report = true;
    }

    fn emit(&mut self) {
        if self.benchmark && std::mem::take(&mut self.pending_report) {
            let report = self.reports.as_ref().map(|reports| &reports[self.period]);
            let tokens = report.map(|report| report.tool_totals().into_iter().sum::<u128>());
            let cost = report.map(|report| report.pricing_totals().0);
            println!(
                "{}",
                json!({
                    "page": self.page.label(),
                    "period": PERIODS[self.period],
                    "tokens": tokens,
                    "cost": cost,
                    "visible": self.visible,
                    "menu": self.tray.is_some(),
                    "stale": self.error.is_some(),
                    "generation": self.generation,
                })
            );
        }
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if !self.quitting
            && self.tray.is_some()
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.set_visible(ctx, false);
        }
        while let Ok(action) = self.actions.try_recv() {
            self.action(ctx, action);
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
        if !self.visible {
            self.emit();
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.page, Page::Home, Page::Home.label());
                ui.selectable_value(&mut self.page, Page::Dashboard, Page::Dashboard.label());
                if ui.button("Refresh").clicked() {
                    self.action(ui.ctx(), Action::Refresh);
                }
            });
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
        self.emit();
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
