mod launch;
mod tray;

use crate::desktop_usage::{Collector, LaunchArgs, PERIODS, Reports, TITLE, usage_view, viewport};
use eframe::egui::{self, Context, Ui, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::json;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

const APP_ID: &str = "token-monitor-rust";

pub(crate) fn run() -> eframe::Result {
    let app_error = |error| eframe::Error::AppCreation(Box::new(error));
    let LaunchArgs {
        scanner,
        profile,
        benchmark,
    } = LaunchArgs::parse().map_err(app_error)?;
    let launch = if profile.is_none() {
        launch::Entry::open(scanner.as_deref()).ok()
    } else {
        None
    };
    let scanner = scanner.unwrap_or_else(|| PathBuf::from("tokscale"));
    let profile = profile.or_else(default_profile).ok_or_else(|| {
        app_error(io::Error::other(
            "The Linux application state folder is unavailable.",
        ))
    })?;
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: viewport().with_app_id(APP_ID),
            ..Default::default()
        },
        Box::new(move |context| {
            let ctx = &context.egui_ctx;
            ctx.set_theme(egui::ThemePreference::System);
            let (sender, actions) = mpsc::channel();
            let tray = tray::Worker::start(ctx.clone(), sender.clone()).ok();
            if benchmark {
                listen_for_benchmark(ctx.clone(), sender);
            }
            Ok(Box::new(Desktop {
                collector: Collector::new(ctx.clone(), scanner, profile)?,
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
    Refresh,
    Quit,
    Toggle,
    Hide,
    TrayReady(bool),
    StartAtLogin(bool),
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint();
    }
}

fn listen_for_benchmark(ctx: Context, sender: Sender<Action>) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let action = match line.as_str() {
                "home" => Action::Open(Page::Home),
                "dashboard" => Action::Open(Page::Dashboard),
                "today" => Action::Period(0),
                "month" => Action::Period(1),
                "all-time" => Action::Period(2),
                "refresh" => Action::Refresh,
                "quit" => Action::Quit,
                "hide" => Action::Hide,
                "login-on" => Action::StartAtLogin(true),
                "login-off" => Action::StartAtLogin(false),
                _ => continue,
            };
            dispatch(&sender, &ctx, action);
        }
    });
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
            Action::Open(page) => {
                self.page = page;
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
        }
        self.pending_report = true;
    }

    fn launch_state(&self) -> launch::State {
        self.launch
            .as_ref()
            .map_or(launch::State::Unavailable, |entry| entry.state)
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
        for result in self.collector.updates.try_iter() {
            match result {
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
        if !self.visible {
            return;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for page in [Page::Home, Page::Dashboard] {
                    ui.selectable_value(&mut self.page, page, page.label());
                }
                if ui.button("Refresh").clicked() {
                    self.refresh();
                }
                if self.can_hide() && ui.button("Hide to tray").clicked() {
                    self.action(ui.ctx(), Action::Hide);
                }
            });
            usage_view(
                ui,
                &mut self.period,
                self.reports.as_ref(),
                self.error.as_ref(),
                self.page == Page::Dashboard,
            );
            ui.separator();
            let state = self.launch_state();
            let mut enabled = state == launch::State::On;
            if ui
                .add_enabled(
                    matches!(state, launch::State::On | launch::State::Off),
                    egui::Checkbox::new(&mut enabled, "Start at Login"),
                )
                .changed()
            {
                self.action(ui.ctx(), Action::StartAtLogin(enabled));
            }
            if state == launch::State::OtherEntry {
                ui.label("A different sign-in entry already exists.");
            } else if self.launch_error {
                ui.label("Could not update Start at Login.");
            }
        });
        self.size = ui.max_rect().size();
        self.emit();
    }
}
