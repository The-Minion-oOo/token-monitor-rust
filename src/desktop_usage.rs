use crate::agent::scan::Scanner;
use crate::desktop_locale::{self, Text};
use crate::desktop_look::marks;
use crate::desktop_look::marks::{Mark, mark};
use crate::desktop_ui::{token_total, usage_row};
use crate::scanner_report::{ModelReport, ScannerClient, Tool, shared_model_label};
use crate::source_stamp::{self, Sources};
use eframe::egui::{self, Context, Ui};
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::{mpsc as async_channel, oneshot};

pub(crate) const TITLE: &str = "Token Monitor Rust";
pub(crate) const PERIODS: [&str; 3] = ["Today", "This Month", "All Time"];
const REFRESH: Duration = Duration::from_secs(60);

pub(crate) struct LaunchArgs {
    pub(crate) scanner: Option<PathBuf>,
    pub(crate) profile: Option<PathBuf>,
    pub(crate) benchmark: bool,
}

impl LaunchArgs {
    pub(crate) fn parse() -> io::Result<Self> {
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
        Ok(Self {
            scanner,
            profile,
            benchmark,
        })
    }
}

pub(crate) fn viewport() -> egui::ViewportBuilder {
    // On macOS the Dock shows the icon of the app bundle.
    let icon = if cfg!(target_os = "macos") {
        egui::IconData::default()
    } else {
        egui::IconData {
            rgba: marks::app_icon(48),
            width: 48,
            height: 48,
        }
    };
    egui::ViewportBuilder::default()
        .with_inner_size([420.0, 610.0])
        .with_min_inner_size([300.0, 380.0])
        .with_icon(icon)
}

pub(crate) type Reports = [ModelReport; 3];

pub(crate) struct Collector {
    pub(crate) refresh: async_channel::Sender<()>,
    /// The usage after each check, or nothing while it is unchanged.
    pub(crate) updates: Receiver<io::Result<Option<Reports>>>,
    shutdown: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl Collector {
    pub(crate) fn new(ctx: Context, exe: PathBuf, profile: PathBuf) -> io::Result<Self> {
        let cache = profile.join("tokscale");
        std::fs::create_dir_all(&cache)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (refresh, commands) = async_channel::channel(1);
        let (send, updates) = mpsc::channel();
        let (shutdown, closing) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("usage collection".into())
            .spawn(move || {
                let collect = async {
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
                    let sources = Sources::from_env(|key| std::env::var_os(key));
                    let stamp = move || sources.stamp();
                    let publish = |update| {
                        let sent = send.send(update).is_ok();
                        ctx.request_repaint();
                        sent
                    };
                    let scan = async || scanner.reports().await;
                    source_stamp::collect(stamp, scan, commands, publish, REFRESH).await;
                };
                source_stamp::run(runtime, closing, collect);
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

pub(crate) fn usage_view(
    ui: &mut Ui,
    period: &mut usize,
    reports: Option<&Reports>,
    error: Option<&io::Error>,
    dashboard: bool,
) {
    ui.horizontal_wrapped(|ui| {
        for (index, label) in [Text::Today, Text::ThisMonth, Text::AllTime]
            .into_iter()
            .enumerate()
        {
            ui.selectable_value(period, index, desktop_locale::text(ui, label));
        }
    });
    ui.separator();
    if let Some(error) = error {
        ui.label(error.to_string());
        if reports.is_some() {
            ui.label("Showing the last successful collection.");
        }
    }
    if let Some(report) = reports.map(|reports| &reports[*period]) {
        egui::ScrollArea::vertical()
            .show(ui, |ui| show_report(ui, dashboard, *period == 0, report));
    } else if error.is_none() {
        ui.spinner();
        ui.label(desktop_locale::text(ui, Text::CollectingUsage));
    }
}

fn show_report(ui: &mut Ui, dashboard: bool, today: bool, report: &ModelReport) {
    let language = desktop_locale::language(ui);
    let total = report.tool_totals().into_iter().sum::<u128>();
    let (cost, unpriced) = report.pricing_totals();
    let (text, secondary) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    if today {
        ui.small(language.date(report.day));
    }
    token_total(ui, total, text, secondary);
    if total > 0 && unpriced == total {
        ui.label(language.text(Text::CostUnavailable));
    } else {
        ui.label(format!("${}", language.money(cost, 2)));
    }
    if unpriced > 0 {
        ui.label(format!(
            "{} {}",
            language.count(unpriced),
            language.text(Text::UnpricedTokens)
        ));
    }
    ui.separator();
    for tool in [Tool::Codex, Tool::Claude] {
        let count = report.tools.get(&tool).map_or(0, |row| row.tokens.total());
        ui.horizontal(|ui| {
            mark(ui, Mark::Tool(tool), 10.0);
            usage_row(ui, tool.name(), count);
        });
        if dashboard && let Some(models) = report.models.get(&tool) {
            ui.indent(tool.id(), |ui| {
                for (model, usage) in models {
                    usage_row(ui, shared_model_label(model), usage.tokens.total());
                }
            });
        }
    }
}
