use crate::usage::{Collector, Config, Session, Snapshot, Tool, Update};
use chrono::{Local, TimeZone};
use eframe::egui::{self, Color32, Context, RichText, Ui, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::{env, thread};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

const TITLE: &str = "Token Monitor Rust";
const ACCENT: Color32 = Color32::from_rgb(132, 227, 175);
const CARD: Color32 = Color32::from_rgb(27, 35, 40);
const TEXT: Color32 = Color32::from_rgb(235, 242, 239);
const SECONDARY: Color32 = Color32::from_rgb(163, 180, 180);

enum Action {
    Toggle,
    Show,
    Hide,
    Refresh,
    Quit,
}

struct Options {
    config: Config,
    benchmark: bool,
}

fn path_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn options() -> io::Result<Options> {
    let mut args = env::args_os().skip(1);
    let mut scanner = None;
    let mut benchmark = false;
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--scanner") => {
                scanner = Some(PathBuf::from(args.next().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--scanner needs an executable path",
                    )
                })?));
            }
            Some("--benchmark") => benchmark = true,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Unknown option",
                ));
            }
        }
    }
    let home = path_env("USERPROFILE")
        .or_else(|| path_env("HOME"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Could not find the Windows profile",
            )
        })?;
    let app_data = path_env("LOCALAPPDATA").unwrap_or_else(|| home.join(r"AppData\Local"));
    let scanner = scanner.unwrap_or_else(|| app_data.join(
        r"Programs\token-monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe",
    ));
    let scanner = if scanner.is_absolute() {
        scanner
    } else {
        env::current_dir()?.join(scanner)
    };
    let cache_override = if benchmark {
        path_env("TOKSCALE_CONFIG_DIR")
    } else {
        None
    };
    let cache = cache_override.unwrap_or_else(|| app_data.join(r"TokenMonitorRust\tokscale"));
    let codex_home = path_env("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    let claude_home = path_env("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"));
    Ok(Options {
        config: Config {
            scanner,
            cache,
            codex_home,
            claude_home,
        },
        benchmark,
    })
}

pub fn run() -> eframe::Result {
    let options = options().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([430.0, 580.0])
            .with_min_inner_size([340.0, 390.0])
            .with_visible(options.benchmark)
            .with_active(options.benchmark)
            .with_icon(egui::IconData {
                rgba: icon_pixels(),
                width: 32,
                height: 32,
            }),
        ..Default::default()
    };
    eframe::run_native(
        TITLE,
        native,
        Box::new(move |cc| Ok(Box::new(TrayApp::new(cc.egui_ctx.clone(), options)?))),
    )
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint();
    }
}

fn make_tray(
    ctx: &Context,
    sender: &Sender<Action>,
) -> Result<TrayIcon, Box<dyn std::error::Error + Send + Sync>> {
    let open = MenuItem::new("Open usage", true, None);
    let refresh = MenuItem::new("Refresh", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::with_items(&[&open, &refresh, &quit])?;
    let open = open.id().clone();
    let refresh = refresh.id().clone();
    let quit = quit.id().clone();
    let menu_ctx = ctx.clone();
    let menu_sender = sender.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let action = if event.id == open {
            Action::Show
        } else if event.id == refresh {
            Action::Refresh
        } else if event.id == quit {
            Action::Quit
        } else {
            return;
        };
        dispatch(&menu_sender, &menu_ctx, action);
    })));
    let tray_ctx = ctx.clone();
    let tray_sender = sender.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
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
    let icon = Icon::from_rgba(icon_pixels(), 32, 32)?;
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(TITLE)
        .with_icon(icon)
        .build()?)
}

fn icon_pixels() -> Vec<u8> {
    let mut rgba = vec![0; 32 * 32 * 4];
    for y in 3_usize..29 {
        for x in 3_usize..29 {
            let corner_x = x.clamp(8, 23);
            let corner_y = y.clamp(8, 23);
            if x.abs_diff(corner_x).pow(2) + y.abs_diff(corner_y).pow(2) > 25 {
                continue;
            }
            let bar = ((8..12).contains(&x) && (17..24).contains(&y))
                || ((14..18).contains(&x) && (13..24).contains(&y))
                || ((20..24).contains(&x) && (8..24).contains(&y));
            let pixel = (y * 32 + x) * 4;
            let color = if bar {
                [132, 227, 175, 255]
            } else {
                [27, 35, 40, 255]
            };
            rgba[pixel..pixel + 4].copy_from_slice(&color);
        }
    }
    rgba
}

fn listen_for_benchmark(sender: Sender<Action>, ctx: Context) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let action = match line.as_str() {
                "show" => Action::Show,
                "hide" => Action::Hide,
                "quit" => Action::Quit,
                _ => continue,
            };
            let quit = matches!(action, Action::Quit);
            dispatch(&sender, &ctx, action);
            if quit {
                break;
            }
        }
    });
}

fn emit_benchmark(event: serde_json::Value) {
    let mut output = io::stdout().lock();
    let _ = writeln!(output, "{event}").and_then(|_| output.flush());
}

struct TrayApp {
    _tray: TrayIcon,
    collector: Collector,
    actions: Receiver<Action>,
    snapshot: Option<Snapshot>,
    message: Option<&'static str>,
    expanded: Option<(Tool, String)>,
    visible: bool,
    quitting: bool,
    benchmark: bool,
    tray_start: bool,
    hide_after_frame: bool,
    report_hidden: bool,
    drawn_total: Option<u64>,
    reported_total: Option<u64>,
}

impl TrayApp {
    fn new(
        ctx: Context,
        options: Options,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::from_rgb(18, 24, 28);
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = Color32::from_rgb(41, 80, 64);
        ctx.set_visuals(visuals);
        let (sender, actions) = mpsc::channel();
        let tray = make_tray(&ctx, &sender)?;
        if options.benchmark {
            listen_for_benchmark(sender, ctx.clone());
        }
        let wake = ctx.clone();
        let collector = Collector::start(options.config, move || wake.request_repaint());
        Ok(Self {
            _tray: tray,
            collector,
            actions,
            snapshot: None,
            message: None,
            expanded: None,
            visible: true,
            quitting: false,
            benchmark: options.benchmark,
            tray_start: !options.benchmark,
            hide_after_frame: false,
            report_hidden: false,
            drawn_total: None,
            reported_total: None,
        })
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        self.tray_start = false;
        self.hide_after_frame = false;
        self.visible = visible;
        self.report_hidden = self.benchmark && !visible;
        self.drawn_total = None;
        self.reported_total = None;
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        ctx.request_repaint();
    }

    fn refresh(&mut self) {
        self.message = Some("Refreshing usage…");
        self.collector.refresh();
    }
}

impl eframe::App for TrayApp {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.hide_after_frame {
            self.set_visible(ctx, false);
        }
        while let Ok(update) = self.collector.updates.try_recv() {
            match update {
                Update::Data(snapshot) => {
                    self.snapshot = Some(snapshot);
                    self.message = None;
                }
                Update::Error(message) => self.message = Some(message),
            }
        }
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::Toggle => {
                    let minimized = ctx.input(|input| input.viewport().minimized == Some(true));
                    self.set_visible(ctx, !self.visible || minimized);
                }
                Action::Show => self.set_visible(ctx, true),
                Action::Hide => self.set_visible(ctx, false),
                Action::Refresh => self.refresh(),
                Action::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.set_visible(ctx, false);
        }
        if self.report_hidden {
            if is_window_visible(frame) == Some(false) {
                self.report_hidden = false;
                emit_benchmark(serde_json::json!({"event": "hidden"}));
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(35));
            }
        }
        if self.benchmark && self.visible && self.drawn_total != self.reported_total {
            self.reported_total = self.drawn_total;
            if let Some(tokens) = self.drawn_total {
                emit_benchmark(serde_json::json!({"event": "render", "tokens": tokens}));
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.tray_start) {
            // eframe shows the root after its first paint. Hide it on the next pass.
            self.hide_after_frame = true;
            ui.ctx().request_repaint();
            return;
        }
        if !self.visible {
            return;
        }
        egui::Frame::new().inner_margin(22).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Today");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Refresh").clicked() {
                        self.refresh();
                    }
                });
            });
            if let Some(message) = self.message {
                ui.label(RichText::new(message).color(SECONDARY));
            }
            let Some(snapshot) = &self.snapshot else {
                if self.message.is_none() {
                    ui.label("Reading local usage…");
                }
                return;
            };
            if snapshot.day != Local::now().date_naive() {
                ui.label("Waiting for today’s usage…");
                return;
            }
            ui.add_space(14.0);
            egui::Frame::new()
                .fill(CARD)
                .corner_radius(10)
                .inner_margin(15)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(RichText::new("Total tokens").color(SECONDARY));
                    ui.label(
                        RichText::new(format_tokens(snapshot.total))
                            .size(36.0)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.add_space(6.0);
                    for tool in [Tool::Codex, Tool::Claude] {
                        let total = snapshot.tools.get(&tool).map_or(0, |tokens| tokens.total());
                        usage_row(ui, tool.name(), total);
                    }
                });
            ui.add_space(18.0);
            ui.heading("Recent sessions");
            if snapshot.sessions.is_empty() {
                ui.label("No sessions today.");
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for session in snapshot.sessions.iter().take(40) {
                            show_session(ui, session, &mut self.expanded);
                        }
                    });
            }
            if self.benchmark && self.drawn_total != Some(snapshot.total) {
                self.drawn_total = Some(snapshot.total);
                ui.ctx().request_repaint();
            }
        });
    }
}

fn is_window_visible(frame: &eframe::Frame) -> Option<bool> {
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    // The window handle is valid for the lifetime of this frame borrow.
    Some(unsafe { IsWindowVisible(handle.hwnd.get() as _) } != 0)
}

fn usage_row(ui: &mut Ui, name: &str, tokens: u64) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format_tokens(tokens)).strong());
        });
    });
}

fn show_session(ui: &mut Ui, session: &Session, expanded: &mut Option<(Tool, String)>) {
    let active = session
        .last_active_ms
        .and_then(|ms| Local.timestamp_millis_opt(ms).single())
        .map(|time| time.format("%H:%M").to_string())
        .unwrap_or_default();
    let label = format!(
        "{}  ·  {} tokens  {}",
        session.tool.name(),
        format_tokens(session.tokens.total()),
        active
    );
    let is_expanded = expanded
        .as_ref()
        .is_some_and(|(tool, id)| *tool == session.tool && *id == session.id);
    let response = ui.add(
        egui::Button::new(label)
            .selected(is_expanded)
            .min_size(egui::vec2(ui.available_width(), 30.0)),
    );
    if response.clicked() {
        *expanded = if is_expanded {
            None
        } else {
            Some((session.tool, session.id.clone()))
        };
    }
    if expanded
        .as_ref()
        .is_some_and(|(tool, id)| *tool == session.tool && *id == session.id)
    {
        egui::Frame::new()
            .fill(CARD)
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (model, tokens) in &session.models {
                    usage_row(ui, model, tokens.total());
                }
                ui.separator();
                usage_row(ui, "Input", session.tokens.input);
                usage_row(ui, "Output", session.tokens.output);
                usage_row(ui, "Cache read", session.tokens.cache_read);
                usage_row(ui, "Cache write", session.tokens.cache_write);
                if session.tokens.reasoning != 0 {
                    usage_row(ui, "Reasoning", session.tokens.reasoning);
                }
            });
    }
}

fn format_tokens(tokens: u64) -> String {
    let digits = tokens.to_string();
    let mut result = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(digit);
    }
    result
}
