use crate::desktop_usage::{Collector, LaunchArgs, PERIODS, Reports, TITLE, usage_view, viewport};
use eframe::egui::{self, Context, Ui, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde_json::json;
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

pub(crate) fn run() -> eframe::Result {
    let app_error = |error| eframe::Error::AppCreation(Box::new(error));
    let LaunchArgs {
        scanner,
        profile,
        benchmark,
    } = LaunchArgs::parse().map_err(app_error)?;
    let scanner = scanner.unwrap_or_else(|| PathBuf::from("tokscale"));
    let profile = profile.or_else(default_profile).ok_or_else(|| {
        app_error(io::Error::other(
            "The Linux application state folder is unavailable.",
        ))
    })?;
    eframe::run_native(
        TITLE,
        eframe::NativeOptions {
            viewport: viewport().with_app_id("token-monitor-rust"),
            ..Default::default()
        },
        Box::new(move |context| {
            let ctx = &context.egui_ctx;
            ctx.set_theme(egui::ThemePreference::System);
            Ok(Box::new(Desktop {
                collector: Collector::new(ctx.clone(), scanner, profile)?,
                page: Page::Home,
                period: 0,
                reports: None,
                error: None,
                actions: benchmark.then(|| benchmark_actions(ctx.clone())),
                pending_report: true,
                generation: 0,
            }))
        }),
    )
}

fn default_profile() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|state| state.join("token-monitor-rust"))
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

enum Action {
    Open(Page),
    Period(usize),
    Refresh,
    Quit,
}

fn benchmark_actions(ctx: Context) -> Receiver<Action> {
    let (send, actions) = mpsc::channel();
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
                _ => continue,
            };
            if send.send(action).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    actions
}

struct Desktop {
    collector: Collector,
    page: Page,
    period: usize,
    reports: Option<Reports>,
    error: Option<io::Error>,
    actions: Option<Receiver<Action>>,
    pending_report: bool,
    generation: u64,
}

impl Desktop {
    fn refresh(&self) {
        let _ = self.collector.refresh.try_send(());
    }

    fn emit(&mut self, frame: &eframe::Frame, size: egui::Vec2) {
        if self.actions.is_none() || !self.pending_report {
            return;
        }
        self.pending_report = false;
        let backend = frame
            .window_handle()
            .ok()
            .and_then(|handle| match handle.as_raw() {
                RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_) => Some("x11"),
                RawWindowHandle::Wayland(_) => Some("wayland"),
                _ => None,
            });
        let report = self.reports.as_ref().map(|reports| &reports[self.period]);
        println!(
            "{}",
            json!({
                "backend": backend,
                "size": [size.x, size.y],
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
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if let Some(actions) = &self.actions {
            for action in actions.try_iter() {
                match action {
                    Action::Open(page) => self.page = page,
                    Action::Period(period) => self.period = period,
                    Action::Refresh => self.refresh(),
                    Action::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
                self.pending_report = true;
            }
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
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for page in [Page::Home, Page::Dashboard] {
                    ui.selectable_value(&mut self.page, page, page.label());
                }
                if ui.button("Refresh").clicked() {
                    self.refresh();
                }
            });
            usage_view(
                ui,
                &mut self.period,
                self.reports.as_ref(),
                self.error.as_ref(),
                self.page == Page::Dashboard,
            );
        });
        self.emit(frame, ui.max_rect().size());
    }
}
