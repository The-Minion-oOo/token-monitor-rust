mod activity;
mod appearance;
mod atomic_file;
mod bubble;
mod codex_limits;
mod collection_settings;
mod currency;
mod edge_dock;
mod export;
mod home;
mod model_chart;
mod model_settings;
mod ordered_rows;
mod profile_json;
mod shortcuts;
mod startup;
mod surface;
mod tray;

use crate::android_sync::AndroidSync;
use crate::history::History;
use crate::hub::{self, Hub, HubSettings};
use crate::live_rate;
use crate::projects::{ProjectRange, ProjectReport};
use crate::session_history::{SessionIndex, SessionRange};
use crate::transcripts::{Transcript, Turn, Turns};
use crate::tray_quota::Observation;
use crate::usage::{
    Collector, Config, DetailReport, DetailView, ModelReport, ModelTrends, OTHER_MODELS,
    RecentModelReports, Session, Snapshot, Tool, Update, month_start,
};
use activity::ActivityView;
use appearance::{Palette, TextSize, ToolRows, muted};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, TimeZone, Utc};
use eframe::egui::{self, Color32, Context, RichText, Ui, ViewportCommand};
use model_chart::ModelChart;
use model_settings::{Aliases, label as model_label};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;
use std::{env, thread};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible};

const TITLE: &str = "Token Monitor Rust";

enum Action {
    Toggle,
    Shortcut,
    Show,
    MoveBubble(bubble::Position),
    Settings,
    Sessions,
    CodexLimits,
    Dashboard(Option<Period>),
    ModelTrends(Period),
    Activity,
    Projects(ProjectRange),
    SearchSessions(String),
    OpenSession(String),
    Export(export::BenchmarkRequest),
    Hide,
    Refresh,
    Quit,
}

struct Options {
    config: Config,
    benchmark: bool,
    tray_start: bool,
    hub: Option<HubSettings>,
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
    let mut start_in_tray = false;
    let mut enable_hub = false;
    let mut hub_address = None;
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
            Some("--start-in-tray") => start_in_tray = true,
            Some("--hub") => enable_hub = true,
            Some("--hub-bind") => {
                hub_address = Some(
                    args.next()
                        .and_then(|address| address.into_string().ok())
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::InvalidInput,
                                "--hub-bind needs an IPv4 address and port",
                            )
                        })?,
                );
            }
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
    let home = std::path::absolute(home)?;
    let app_data = std::path::absolute(
        path_env("LOCALAPPDATA").unwrap_or_else(|| home.join(r"AppData\Local")),
    )?;
    let scanner = match scanner {
        Some(path) => std::path::absolute(path)?,
        None => {
            let bundled = env::current_exe()?.with_file_name("tokscale.exe");
            if bundled.is_file() {
                bundled
            } else {
                app_data.join(
                    r"Programs\token-monitor\resources\app.asar.unpacked\node_modules\@tokscale\cli-win32-x64-msvc\bin\tokscale.exe",
                )
            }
        }
    };
    let cache_override = if benchmark {
        path_env("TOKSCALE_CONFIG_DIR")
    } else {
        None
    };
    let cache = std::path::absolute(
        cache_override.unwrap_or_else(|| app_data.join(r"TokenMonitorRust\tokscale")),
    )?;
    let codex_home =
        std::path::absolute(path_env("CODEX_HOME").unwrap_or_else(|| home.join(".codex")))?;
    let claude_home =
        std::path::absolute(path_env("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")))?;
    let hub = if enable_hub {
        let secret = env::var(hub::SECRET_ENV).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Set {} to enable the Hub.", hub::SECRET_ENV),
            )
        })?;
        Some(HubSettings::new(
            hub_address.as_deref().unwrap_or(hub::DEFAULT_BIND),
            secret,
        )?)
    } else {
        if hub_address.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--hub-bind requires --hub",
            ));
        }
        None
    };
    Ok(Options {
        config: Config {
            scanner,
            cache,
            home,
            codex_home,
            claude_home,
            extra_roots: BTreeMap::new(),
            cadence: Default::default(),
            preserve_deleted: true,
        },
        benchmark,
        tray_start: !benchmark || start_in_tray,
        hub,
    })
}

pub fn run() -> eframe::Result {
    let options = options().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let state_dir = options.config.state_root();
    std::fs::create_dir_all(&state_dir)
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    let instance = std::fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state_dir.join("app.lock"))
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    // Keep a single scan and archive writer for this app profile until quit.
    match instance.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(()),
        Err(error) => return Err(eframe::Error::AppCreation(Box::new(error))),
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size([430.0, 580.0])
        .with_min_inner_size([340.0, 390.0])
        .with_visible(!options.tray_start)
        .with_active(!options.tray_start)
        .with_icon(egui::IconData {
            rgba: icon_pixels(),
            width: 32,
            height: 32,
        });
    if options.benchmark
        && let Ok(bounds) = env::var("TOKEN_MONITOR_BENCHMARK_VIEWPORT")
        && let Ok([x, y, width, height]) = serde_json::from_str::<[u16; 4]>(&bounds)
        && width >= 340
        && height >= 390
    {
        viewport = viewport
            .with_position([f32::from(x), f32::from(y)])
            .with_inner_size([f32::from(width), f32::from(height)]);
    }
    let native = eframe::NativeOptions {
        viewport,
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
                "sessions" => Action::Sessions,
                "codex-limits" => Action::CodexLimits,
                "dashboard" => Action::Dashboard(Some(Period::Last30)),
                "dashboard-last7" => Action::Dashboard(Some(Period::Last7)),
                "models-last30" => Action::ModelTrends(Period::Last30),
                "models-last7" => Action::ModelTrends(Period::Last7),
                "models-week" => Action::ModelTrends(Period::Week),
                "activity" => Action::Activity,
                "projects-today" => Action::Projects(ProjectRange::Today),
                "projects-last7" => Action::Projects(ProjectRange::Last7),
                "projects-month" => Action::Projects(ProjectRange::Month),
                "projects-last30" => Action::Projects(ProjectRange::Last30),
                "projects-all" => Action::Projects(ProjectRange::AllTime),
                "hide" => Action::Hide,
                "refresh" => Action::Refresh,
                "quit" => Action::Quit,
                line if line.starts_with("open-session ") => {
                    Action::OpenSession(line["open-session ".len()..].to_owned())
                }
                line if line.starts_with("export ") => {
                    let Ok(request) = serde_json::from_str(&line["export ".len()..]) else {
                        continue;
                    };
                    Action::Export(request)
                }
                _ => {
                    let Some(query) = line.strip_prefix("search ") else {
                        continue;
                    };
                    Action::SearchSessions(query.to_owned())
                }
            };
            let quit = matches!(action, Action::Quit);
            dispatch(&sender, &ctx, action);
            if quit {
                break;
            }
        }
    });
}

#[derive(serde::Serialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum BenchmarkEvent {
    Hidden,
    CodexLimits {
        status: &'static str,
        rows: Vec<String>,
    },
    ShortcutRegistration {
        status: &'static str,
        active: bool,
    },
    Shortcut {
        show: bool,
        was_focused: bool,
    },
    LiveRate {
        active: bool,
        speed: f64,
        burn: f64,
    },
    RateScan {
        active: bool,
    },
    Currency {
        amount: String,
    },
    Export {
        saved: bool,
    },
    ScheduledExport {
        outcome: &'static str,
    },
    TrayReadouts {
        rows: Vec<String>,
    },
    DockReadouts {
        rail: [String; 3],
        cards: [Vec<String>; 3],
    },
    DockPlacement {
        bounds: [i32; 4],
        work_area: [i32; 4],
        displays: usize,
        dpi: u32,
        primary: bool,
        edge: &'static str,
        card: Option<&'static str>,
        focus_preserved: bool,
    },
    DockCard {
        card: &'static str,
    },
    DockVisibility {
        visible: bool,
        fullscreen: bool,
        focus_preserved: bool,
    },
    DockTransition {
        kind: &'static str,
        elapsed_ms: u128,
    },
    BubbleReadout {
        show_tokens: bool,
        tokens: Option<u64>,
    },
    BubblePlacement {
        bounds: [i32; 4],
        work_area: [i32; 4],
        displays: usize,
        primary: bool,
        dpi: u32,
    },
    BubbleVisibility {
        visible: bool,
        fullscreen: bool,
        focus_preserved: bool,
    },
    BubbleMoved {
        saved: bool,
    },
    BubbleOpened,
    Appearance {
        dark: bool,
        text_size: TextSize,
        tools: Vec<Tool>,
        total: u128,
    },
    Render {
        tokens: u64,
    },
    History {
        yesterday: u128,
        month: u128,
        last30: u128,
    },
    Sessions {
        matches: usize,
    },
    Turns {
        rows: Vec<Turn>,
        complete: bool,
    },
    Dashboard {
        days: usize,
        codex: u128,
        claude: u128,
    },
    ModelTrends {
        range: Period,
        days: BTreeMap<NaiveDate, BTreeMap<String, u128>>,
    },
    Activity {
        first: NaiveDate,
        through: NaiveDate,
        current: usize,
        longest: usize,
        active: Vec<(NaiveDate, [u64; 2])>,
    },
    Projects {
        groups: usize,
        codex: u128,
        claude: u128,
    },
}

fn emit_benchmark(event: BenchmarkEvent) {
    let mut output = io::stdout().lock();
    if serde_json::to_writer(&mut output, &event).is_ok() {
        let _ = writeln!(output).and_then(|_| output.flush());
    }
}

#[derive(Clone, Copy, Debug, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum Period {
    Today,
    Yesterday,
    Month,
    Last30,
    AllTime,
    Last7,
    Week,
}

impl Period {
    const HOME: [Self; 7] = [
        Self::Today,
        Self::Yesterday,
        Self::Week,
        Self::Last7,
        Self::Month,
        Self::Last30,
        Self::AllTime,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Month => "This Month",
            Self::Last30 => "Last 30 Days",
            Self::AllTime => "All Time",
            Self::Last7 => "Last 7 Days",
            Self::Week => "This Week",
        }
    }

    fn dates(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        Some(match self {
            Self::Today => (today, today),
            Self::Yesterday => {
                let yesterday = today - Days::new(1);
                (yesterday, yesterday)
            }
            Self::Month => (month_start(today), today),
            Self::Last7 => (today - Days::new(6), today),
            Self::Week => (
                today - Days::new(today.weekday().num_days_from_sunday().into()),
                today,
            ),
            Self::Last30 => (today - Days::new(29), today),
            Self::AllTime => return None,
        })
    }
}

fn snapshot_totals(snapshot: &Snapshot) -> [u64; 2] {
    [Tool::Codex, Tool::Claude].map(|tool| snapshot.tools.get(&tool).map_or(0, |t| t.total()))
}

fn saved_tokens(history: Option<&History>, date: NaiveDate) -> Option<[u64; 2]> {
    let days = &history?.days;
    let row = days[days.binary_search_by_key(&date, |d| d.day).ok()?];
    Some([row.codex, row.claude])
}

struct ChartDay {
    date: NaiveDate,
    tokens: Option<[u64; 2]>,
}

#[derive(Clone, Copy)]
struct UsageView<'a> {
    today: NaiveDate,
    snapshot: Option<&'a Snapshot>,
    history: Option<&'a History>,
    recent: Option<&'a RecentModelReports>,
    lifetime: Option<&'a ModelReport>,
}

impl<'a> UsageView<'a> {
    fn current(
        today: NaiveDate,
        snapshot: Option<&'a Snapshot>,
        history: Option<&'a History>,
        recent: Option<&'a RecentModelReports>,
        lifetime: Option<&'a ModelReport>,
    ) -> Self {
        let snapshot = snapshot.filter(|snapshot| snapshot.day == today);
        Self {
            today,
            snapshot,
            history: history.filter(|history| history.through == today),
            recent: recent.filter(|reports| {
                snapshot.is_some_and(|snapshot| reports.today.matches_today(snapshot))
            }),
            lifetime: lifetime
                .filter(|report| snapshot.is_some_and(|snapshot| report.covers_today(snapshot))),
        }
    }

    fn days(self, period: Period) -> Vec<ChartDay> {
        chart_days(period, self.today, self.history, self.snapshot)
    }

    fn selected_range(self, period: Period) -> (Vec<ChartDay>, RangeUsage<'a>) {
        let days = self.days(period);
        let range = self.range(period, range_totals(&days));
        (days, range)
    }

    fn range(self, period: Period, daily_totals: Option<[u128; 2]>) -> RangeUsage<'a> {
        let totals = match period {
            Period::Today => self.snapshot.map(|s| snapshot_totals(s).map(u128::from)),
            Period::AllTime => self.lifetime.map(ModelReport::tool_totals),
            _ => self.history.and(daily_totals),
        };
        let pricing = match period {
            Period::Today => self.recent.map(|reports| &reports.today),
            Period::Month => self.recent.map(|reports| &reports.month).filter(|report| {
                totals.is_some_and(|totals| report.matches_totals(self.today, totals))
            }),
            Period::AllTime => self.lifetime,
            _ => None,
        };
        RangeUsage { totals, pricing }
    }
}

struct RangeUsage<'a> {
    totals: Option<[u128; 2]>,
    pricing: Option<&'a ModelReport>,
}

impl ChartDay {
    fn total(&self) -> Option<u128> {
        self.tokens.map(|[c, a]| u128::from(c) + u128::from(a))
    }

    fn label(&self) -> String {
        let usage = match self.tokens {
            Some([c, a]) => format!(
                "{} tokens · Codex {} · Claude Code {}",
                format_tokens(u128::from(c) + u128::from(a)),
                format_tokens(c),
                format_tokens(a)
            ),
            None => "Usage unavailable".into(),
        };
        format!("{} · {usage}", self.date.format("%b %-d, %Y"))
    }
}

fn chart_days(
    period: Period,
    today: NaiveDate,
    history: Option<&History>,
    snapshot: Option<&Snapshot>,
) -> Vec<ChartDay> {
    let Some((first, last)) = period.dates(today) else {
        return Vec::new();
    };
    first
        .iter_days()
        .take_while(|&date| date <= last)
        .map(|date| {
            let tokens = if date == today {
                snapshot.filter(|s| s.day == today).map(snapshot_totals)
            } else {
                saved_tokens(history, date)
            };
            ChartDay { date, tokens }
        })
        .collect()
}

fn range_totals(days: &[ChartDay]) -> Option<[u128; 2]> {
    days.iter().try_fold([0, 0], |[codex, claude], d| {
        let [c, a] = d.tokens?;
        Some([codex + u128::from(c), claude + u128::from(a)])
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Usage,
    Sessions,
    CodexLimits,
    Dashboard,
    Settings,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum DashboardTab {
    #[default]
    Trends,
    Activity,
    Projects,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TrendBreakdown {
    #[default]
    Tool,
    Model,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Home,
    Appearance,
    Tray,
    EdgeDock,
    Bubble,
    Shortcuts,
    Models,
    Currency,
    Collection,
    Android,
}

#[derive(Default)]
struct ProjectView {
    range: ProjectRange,
    report: Option<ProjectReport>,
    search: String,
    matches: Vec<usize>,
    selected: Option<usize>,
    loading: bool,
    dirty: bool,
    error: Option<&'static str>,
}

impl ProjectView {
    fn load(&mut self) {
        self.loading = true;
        self.error = None;
    }

    fn update(&mut self, result: Result<ProjectReport, &'static str>) {
        self.loading = false;
        self.error = result
            .map(|report| {
                self.selected = self
                    .report
                    .as_ref()
                    .filter(|previous| previous.range == report.range)
                    .zip(self.selected)
                    .and_then(|(previous, index)| previous.rows.get(index))
                    .and_then(|old| report.rows.iter().position(|row| row.key == old.key));
                self.report = Some(report);
                self.dirty = true;
            })
            .err();
    }

    fn results_ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        aliases: &Aliases,
    ) -> Option<(usize, [u128; 2])> {
        if let Some(error) = self.error {
            ui.label(error);
        } else if self.loading {
            ui.label("Reading project usage…");
        }
        let report = self
            .report
            .as_ref()
            .filter(|report| report.range == self.range && report.day == today)?;
        if self.error.is_some() {
            ui.label(RichText::new("Showing the last project results.").color(muted(ui)));
        }
        let search_label = ui.label("Search projects");
        let changed = ui
            .add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Find a project")
                    .desired_width(f32::INFINITY)
                    .char_limit(256),
            )
            .labelled_by(search_label.id)
            .changed();
        if changed || self.dirty {
            let query = self.search.to_lowercase();
            self.matches = report
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, project)| project.matches(&query).then_some(i))
                .collect();
            if self
                .selected
                .is_some_and(|selected| !self.matches.contains(&selected))
            {
                self.selected = None;
            }
        }
        let totals = report.totals;
        ui.label(
            RichText::new(format!(
                "{} of {} project groups · {} tokens in available logs",
                format_tokens(self.matches.len()),
                format_tokens(report.rows.len()),
                format_tokens(totals[0] + totals[1])
            ))
            .color(muted(ui)),
        );
        if self.matches.is_empty() {
            ui.label("No matching projects.");
        }
        if let Some(project) = self.selected.and_then(|index| report.rows.get(index)) {
            egui::Frame::new()
                .fill(Palette::workspace(ui).card)
                .inner_margin(10)
                .corner_radius(8)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if ui.small_button("Close details").clicked() {
                            self.selected = None;
                        }
                        ui.label(RichText::new(&project.name).strong());
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("project-details")
                        .max_height(170.0)
                        .show(ui, |ui| {
                            if let Some(key) = &project.key
                                && key != &project.name
                            {
                                ui.small(key);
                            }
                            ui.label(format!(
                                "{} tokens · {} sessions",
                                format_tokens(project.tokens.total()),
                                format_tokens(project.session_count())
                            ));
                            for (tool, tokens) in &project.tools {
                                ui.horizontal(|ui| {
                                    ui.strong(tool.name());
                                    ui.label(format!("{} tokens", format_tokens(tokens.total())));
                                });
                                for (model, tokens) in &project.models[tool] {
                                    usage_row(ui, model_label(aliases, model), tokens.total());
                                }
                            }
                        });
                });
        }
        let mut list = egui::ScrollArea::vertical()
            .id_salt("project-results")
            .auto_shrink([false, false]);
        if changed {
            list = list.vertical_scroll_offset(0.0);
        }
        list.show_rows(ui, 31.0, self.matches.len(), |ui, visible| {
            for position in visible {
                let index = self.matches[position];
                let project = &report.rows[index];
                ui.horizontal(|ui| {
                    let selected = self.selected == Some(index);
                    let width = (ui.available_width() - 118.0).max(100.0);
                    let row = ui.add_sized(
                        [width, 31.0],
                        egui::Button::new(&project.name)
                            .selected(selected)
                            .truncate(),
                    );
                    if row.clicked() {
                        self.selected = (!selected).then_some(index);
                    }
                    if let Some(key) = &project.key
                        && key != &project.name
                    {
                        row.on_hover_text(key);
                    }
                    ui.label(format!("{} tokens", format_tokens(project.tokens.total())));
                });
            }
        });
        std::mem::take(&mut self.dirty).then_some((report.rows.len(), totals))
    }
}

#[derive(Default)]
struct SessionView {
    index: Option<SessionIndex>,
    query: String,
    tool: Option<Tool>,
    range: SessionRange,
    matches: Vec<usize>,
    selected: Option<(Tool, String)>,
    filtered_day: Option<NaiveDate>,
    loading: bool,
    error: Option<&'static str>,
    focus_search: bool,
    focus_details: bool,
    focus_result: Option<(Tool, String)>,
    reset_scroll: bool,
    select_first: bool,
    show_turns: bool,
    turn_source: Option<Transcript>,
    turn_revision: u64,
    turns: Option<Result<Turns, &'static str>>,
}

impl SessionView {
    fn update(&mut self, result: Result<SessionIndex, &'static str>) {
        self.loading = false;
        self.error = result
            .map(|index| {
                self.index = Some(index);
                self.filtered_day = None;
            })
            .err();
    }

    fn reset(&mut self) {
        self.index = None;
        self.matches.clear();
        self.selected = None;
        self.filtered_day = None;
        self.error = None;
        self.turns = None;
    }

    fn load(&mut self) {
        self.loading = true;
        self.error = None;
    }

    fn watch_turns(&mut self, collector: &Collector, active: bool) {
        let source = if active && self.show_turns {
            self.selected.as_ref().and_then(|selected| {
                self.index
                    .as_ref()?
                    .rows
                    .iter()
                    .find(|row| row.session.tool == selected.0 && row.session.id == selected.1)?
                    .transcript
                    .clone()
            })
        } else {
            None
        };
        if source != self.turn_source {
            self.turn_revision = collector.watch_turns(source.clone());
            self.turn_source = source;
            self.turns = None;
        }
    }

    fn results_ui(&mut self, ui: &mut Ui, today: NaiveDate, aliases: &Aliases) -> Option<usize> {
        ui.add_space(8.0);
        let search_label = ui.label("Search sessions");
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 49.0).max(100.0);
            let search = ui
                .add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Search title, project, model, ID, or date")
                        .desired_width(width)
                        .char_limit(256),
                )
                .labelled_by(search_label.id);
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            let clear = ui
                .add_enabled(!self.query.is_empty(), egui::Button::new("Clear"))
                .clicked();
            if clear {
                self.query.clear();
            }
            if search.changed() || clear {
                self.filtered_day = None;
                self.reset_scroll = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let tool = self.tool;
            let range = self.range;
            egui::ComboBox::from_id_salt("session-tool")
                .selected_text(tool.map_or("All tools", Tool::name))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.tool, None, "All tools");
                    for tool in [Tool::Codex, Tool::Claude] {
                        ui.selectable_value(&mut self.tool, Some(tool), tool.name());
                    }
                });
            egui::ComboBox::from_id_salt("session-last-active")
                .selected_text(range.label())
                .show_ui(ui, |ui| {
                    for range in SessionRange::OPTIONS {
                        ui.selectable_value(&mut self.range, range, range.label());
                    }
                });
            if self.tool != tool || self.range != range {
                self.filtered_day = None;
                self.reset_scroll = true;
            }
        });
        if let Some(error) = self.error {
            ui.label(error);
            if self.index.is_some() {
                ui.label(RichText::new("Showing the last session results.").color(muted(ui)));
            }
        } else if self.loading {
            ui.label(if self.index.is_some() {
                "Refreshing session history…"
            } else {
                "Reading session history…"
            });
        }

        let index = self.index.as_ref()?;
        if index.more_titles && !self.loading {
            ui.label("Reading saved session titles…");
        }
        let changed = self.filtered_day != Some(today);
        if changed {
            self.matches = index.search(&self.query, self.tool, self.range, today, aliases);
            self.filtered_day = Some(today);
        }
        if std::mem::take(&mut self.select_first)
            && let Some(&position) = self.matches.first()
        {
            let session = &index.rows[position].session;
            self.selected = Some((session.tool, session.id.clone()));
            self.show_turns = true;
            self.focus_details = true;
        }
        ui.label(
            RichText::new(format!(
                "{} of {} sessions · Last active",
                format_tokens(self.matches.len()),
                format_tokens(index.rows.len())
            ))
            .color(muted(ui)),
        );
        if self.matches.is_empty() {
            ui.label("No matching sessions.");
        }

        // The details panel is still part of the frame that closes it. Restore
        // focus against the result layout rendered on the following frame.
        let mut focus_result = self.focus_result.take();
        if let Some(selected) = &self.selected {
            if let Some(row) = self
                .matches
                .iter()
                .map(|&i| &index.rows[i])
                .find(|row| row.session.tool == selected.0 && row.session.id == selected.1)
            {
                let mut close = false;
                let focus_details = std::mem::take(&mut self.focus_details);
                let mut return_focus = false;
                egui::Frame::new()
                    .fill(Palette::of(ui).card)
                    .inner_margin(10)
                    .corner_radius(8)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let button = ui.small_button("Close details");
                            if focus_details {
                                button.request_focus();
                            }
                            close = button.clicked();
                            return_focus =
                                close && !button.clicked_by(egui::PointerButton::Primary);
                            ui.strong(format!(
                                "{} tokens",
                                format_tokens(row.session.tokens.total())
                            ));
                        });
                        ui.label(RichText::new(&row.title).strong());
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.show_turns, false, "Summary");
                            ui.selectable_value(&mut self.show_turns, true, "Turns");
                        });
                        if self.show_turns {
                            if row.transcript.is_none() {
                                ui.label("Session transcript is unavailable.");
                            } else if self.turn_source.as_ref() != row.transcript.as_ref()
                                || self.turns.is_none()
                            {
                                ui.label("Reading turn usage…");
                            } else {
                                match self.turns.as_ref() {
                                    Some(Ok(turns)) => show_turns(ui, turns, &row.session, aliases),
                                    Some(Err(error)) => {
                                        ui.label(*error);
                                    }
                                    None => (),
                                }
                            }
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("session-details")
                                .max_height(145.0)
                                .show(ui, |ui| {
                                    ui.label(RichText::new(&row.session.id).monospace());
                                    if !row.session.projects.is_empty() {
                                        ui.label(
                                            row.session
                                                .projects
                                                .iter()
                                                .map(String::as_str)
                                                .collect::<Vec<_>>()
                                                .join(", "),
                                        );
                                    }
                                    session_usage(ui, &row.session, aliases);
                                });
                        }
                    });
                if close {
                    if return_focus {
                        self.focus_result = self.selected.clone();
                        ui.ctx().request_repaint();
                    }
                    self.selected = None;
                }
            } else {
                self.selected = None;
                self.focus_details = false;
            }
        }

        let mut list = egui::ScrollArea::vertical()
            .id_salt("session-results")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            list = list.vertical_scroll_offset(0.0);
        }
        let row_height = 35.0_f32
            .max(ui.text_style_height(&egui::TextStyle::Small) * 2.0 + ui.spacing().item_spacing.y);
        list.show_rows(ui, row_height, self.matches.len(), |ui, visible| {
            for position in visible {
                let row = &index.rows[self.matches[position]];
                ui.horizontal(|ui| {
                    let selected = self.selected.as_ref().is_some_and(|(tool, id)| {
                        *tool == row.session.tool && *id == row.session.id
                    });
                    let width = (ui.available_width() - 126.0).max(100.0);
                    let button = ui
                        .add_sized(
                            [width, row_height],
                            egui::Button::new(&row.title).selected(selected).truncate(),
                        )
                        .on_hover_text(&row.title);
                    if focus_result.as_ref().is_some_and(|(tool, id)| {
                        row.session.tool == *tool && row.session.id == *id
                    }) {
                        button.request_focus();
                        focus_result = None;
                    }
                    if button.clicked() {
                        self.selected =
                            (!selected).then(|| (row.session.tool, row.session.id.clone()));
                        self.show_turns = true;
                        self.focus_details =
                            !selected && !button.clicked_by(egui::PointerButton::Primary);
                        if self.focus_details {
                            ui.ctx().request_repaint();
                        }
                    }
                    ui.vertical(|ui| {
                        ui.small(&row.activity);
                        ui.small(format!(
                            "{} tokens",
                            format_tokens(row.session.tokens.total())
                        ));
                    });
                });
            }
        });
        if focus_result.is_some() {
            self.focus_search = true;
            ui.ctx().request_repaint();
        }
        changed.then_some(self.matches.len())
    }
}

struct TrayApp {
    tray: tray::Surface,
    edge_dock: edge_dock::Dock,
    bubble: bubble::Bubble,
    shortcuts: shortcuts::Settings,
    startup: startup::Settings,
    quota: Option<Observation>,
    codex_limits: codex_limits::Limits,
    collector: Collector,
    hub: Option<Hub>,
    android_sync: Option<AndroidSync>,
    home_settings: home::Settings,
    appearance: appearance::Settings,
    model_settings: model_settings::Settings,
    currency: currency::Settings,
    collection_settings: collection_settings::Settings,
    export: export::Settings,
    live_rate: live_rate::Tracker,
    reported_rate: Option<(bool, f64, f64)>,
    settings_tab: SettingsTab,
    page: Page,
    session_view: SessionView,
    dashboard_tab: DashboardTab,
    dashboard_period: Period,
    trend_breakdown: TrendBreakdown,
    model_trends: Option<ModelTrends>,
    model_trends_error: Option<&'static str>,
    reported_models: Option<Period>,
    activity_view: ActivityView,
    project_view: ProjectView,
    detail_view: Option<DetailView>,
    detail_revision: u64,
    reported_dashboard: Option<(usize, [u128; 2])>,
    hub_observed_at: Option<DateTime<Utc>>,
    hub_stale: bool,
    actions: Receiver<Action>,
    snapshot: Option<Snapshot>,
    snapshot_saved: bool,
    history: Option<History>,
    history_error: Option<&'static str>,
    history_reconciled: bool,
    recent_reconciled: bool,
    lifetime_reconciled: bool,
    lifetime: Option<ModelReport>,
    lifetime_error: Option<&'static str>,
    recent_models: Option<RecentModelReports>,
    recent_models_error: Option<&'static str>,
    refreshing_prices: bool,
    price_message: Option<&'static str>,
    period: Period,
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
    reported_history: Option<(NaiveDate, [u128; 3])>,
    reported_currency: Option<String>,
    reported_appearance: Option<(bool, TextSize, ToolRows, u128)>,
}

impl TrayApp {
    fn new(
        ctx: Context,
        options: Options,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (sender, actions) = mpsc::channel();
        let state_root = options.config.state_root();
        let appearance = appearance::Settings::open(&state_root, &ctx);
        let tray = tray::Surface::new(&ctx, &sender, &state_root)?;
        let edge_dock = edge_dock::Dock::open(&state_root, sender.clone(), options.benchmark);
        let bubble = bubble::Bubble::open(&state_root, sender.clone(), options.benchmark);
        let shortcuts =
            shortcuts::Settings::open(&state_root, sender.clone(), ctx.clone(), options.benchmark);
        let startup = startup::Settings::new(options.benchmark);
        if options.benchmark {
            listen_for_benchmark(sender, ctx.clone());
        }
        let wake = ctx.clone();
        let home_settings = home::Settings::open(&state_root);
        let model_settings = model_settings::Settings::open(&state_root, &options.config.cache);
        let currency = currency::Settings::open(&state_root);
        let export = export::Settings::new(options.config.home.clone(), &state_root);
        let codex_limits = codex_limits::Limits::new(options.config.codex_home.clone());
        let collection_settings = collection_settings::Settings::open(options.config);
        let default_range = home_settings.default_range();
        let (android_sync, hub) = if let Some(settings) = options.hub {
            (None, Some(Hub::start(settings)?))
        } else {
            let (settings, hub) = AndroidSync::open(&state_root);
            (Some(settings), hub)
        };
        let collector = Collector::start(
            collection_settings.config(),
            home_settings.show_live_rate(),
            move || wake.request_repaint(),
        );
        if tray.shows_quota() || edge_dock.enabled() {
            collector.set_tray_quota(true);
        }
        Ok(Self {
            tray,
            edge_dock,
            bubble,
            shortcuts,
            startup,
            quota: None,
            codex_limits,
            collector,
            hub,
            android_sync,
            home_settings,
            appearance,
            model_settings,
            currency,
            collection_settings,
            export,
            live_rate: live_rate::Tracker::default(),
            reported_rate: None,
            settings_tab: SettingsTab::Home,
            page: Page::Usage,
            session_view: SessionView::default(),
            dashboard_tab: DashboardTab::Trends,
            dashboard_period: Period::Last30,
            trend_breakdown: TrendBreakdown::Tool,
            model_trends: None,
            model_trends_error: None,
            reported_models: None,
            activity_view: ActivityView::default(),
            project_view: ProjectView::default(),
            detail_view: None,
            detail_revision: 0,
            reported_dashboard: None,
            hub_observed_at: None,
            hub_stale: false,
            actions,
            snapshot: None,
            snapshot_saved: false,
            history: None,
            history_error: None,
            history_reconciled: false,
            recent_reconciled: false,
            lifetime_reconciled: false,
            lifetime: None,
            lifetime_error: None,
            recent_models: None,
            recent_models_error: None,
            refreshing_prices: false,
            price_message: None,
            period: default_range,
            message: None,
            expanded: None,
            visible: !options.tray_start,
            quitting: false,
            benchmark: options.benchmark,
            tray_start: options.tray_start,
            hide_after_frame: false,
            report_hidden: false,
            drawn_total: None,
            reported_total: None,
            reported_history: None,
            reported_currency: None,
            reported_appearance: None,
        })
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        if !visible {
            self.shortcuts.stop_recording();
            self.codex_limits.close();
        } else if !self.visible && self.page == Page::CodexLimits {
            self.codex_limits.refresh(ctx);
        }
        if !visible && let Some(settings) = &mut self.android_sync {
            settings.conceal();
        }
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
        self.sync_detail_visibility(ctx);
        ctx.request_repaint();
    }

    fn refresh(&mut self) {
        self.message = Some("Refreshing usage…");
        self.collector.refresh();
    }

    fn open_home(&mut self, ctx: &Context) {
        self.period = self.home_settings.default_range();
        self.set_page(Page::Usage, ctx);
        self.set_visible(ctx, true);
    }

    fn set_page(&mut self, page: Page, ctx: &Context) {
        if self.page == page && page != Page::Settings {
            return;
        }
        if self.page == Page::CodexLimits {
            self.codex_limits.close();
        }
        self.page = page;
        if page == Page::CodexLimits {
            self.codex_limits.refresh(ctx);
        }
        if page == Page::Settings && self.settings_tab == SettingsTab::Shortcuts {
            self.startup.refresh();
        } else if page != Page::Settings {
            self.shortcuts.stop_recording();
        }
        if let Some(settings) = &mut self.android_sync {
            settings.conceal();
            if page == Page::Settings {
                settings.refresh_addresses();
            }
        }
        if page == Page::Sessions {
            self.session_view.focus_search = true;
        }
        if page == Page::Dashboard {
            self.reported_dashboard = None;
        }
        self.sync_detail_visibility(ctx);
        ctx.request_repaint();
    }

    fn sync_detail_visibility(&mut self, ctx: &Context) {
        let detail = if self.visible
            && !self.tray_start
            && !self.hide_after_frame
            && ctx.input(|input| input.viewport().minimized != Some(true))
        {
            match (self.page, self.dashboard_tab) {
                (Page::Sessions, _) => Some(DetailView::Sessions),
                (Page::Dashboard, DashboardTab::Projects) => {
                    Some(DetailView::Projects(self.project_view.range))
                }
                (Page::Dashboard, DashboardTab::Activity) => Some(DetailView::Activity),
                (Page::Dashboard, DashboardTab::Trends)
                    if self.trend_breakdown == TrendBreakdown::Model =>
                {
                    Some(DetailView::ModelTrends)
                }
                (Page::Usage, _)
                    if self
                        .home_settings
                        .sections()
                        .any(|s| s == home::Section::Activity) =>
                {
                    Some(DetailView::Activity)
                }
                _ => None,
            }
        } else {
            None
        };
        if detail != self.detail_view {
            self.detail_view = detail;
            self.refresh_detail();
        }
        if detail != Some(DetailView::Sessions) {
            self.session_view.watch_turns(&self.collector, false);
        }
    }

    fn refresh_detail(&mut self) {
        match self.detail_view {
            Some(DetailView::Sessions) => self.session_view.load(),
            Some(DetailView::Projects(_)) => self.project_view.load(),
            Some(DetailView::Activity) => self.activity_view.load(),
            Some(DetailView::ModelTrends) => {
                self.model_trends_error = None;
                self.reported_models = None;
            }
            None => (),
        }
        self.detail_revision = self.collector.watch_detail(self.detail_view);
    }

    fn session_history_ui(&mut self, ui: &mut Ui) {
        let [back, refresh] = page_header(ui, "Session history", ["Back to Home", "Refresh"]);
        if back {
            self.set_page(Page::Usage, ui.ctx());
        }
        if refresh {
            self.refresh_detail();
        }
        if let Some(matches) = self.session_view.results_ui(
            ui,
            Local::now().date_naive(),
            &self.model_settings.aliases,
        ) && self.benchmark
        {
            emit_benchmark(BenchmarkEvent::Sessions { matches });
        }
        self.session_view.watch_turns(
            &self.collector,
            self.detail_view == Some(DetailView::Sessions),
        );
    }

    fn dashboard_ui(&mut self, ui: &mut Ui) {
        let [back, refresh] = page_header(ui, "Dashboard", ["Back to Home", "Refresh"]);
        if back {
            self.set_page(Page::Usage, ui.ctx());
        }
        if refresh {
            if self.dashboard_tab != DashboardTab::Projects {
                self.refresh();
            }
            if self.dashboard_tab != DashboardTab::Trends
                || self.trend_breakdown == TrendBreakdown::Model
            {
                self.refresh_detail();
            }
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.dashboard_tab, DashboardTab::Trends, "Trends");
            ui.selectable_value(&mut self.dashboard_tab, DashboardTab::Activity, "Activity");
            ui.selectable_value(&mut self.dashboard_tab, DashboardTab::Projects, "Projects");
        });
        ui.add_space(8.0);
        let today = Local::now().date_naive();
        if self.dashboard_tab == DashboardTab::Projects {
            ui.horizontal(|ui| {
                let label = ui.label(RichText::new("Date range").color(muted(ui)));
                egui::ComboBox::from_id_salt("project-range")
                    .selected_text(self.project_view.range.label())
                    .show_ui(ui, |ui| {
                        for range in ProjectRange::ALL {
                            ui.selectable_value(&mut self.project_view.range, range, range.label());
                        }
                    })
                    .response
                    .labelled_by(label.id);
            });
            self.sync_detail_visibility(ui.ctx());
            if let Some((groups, [codex, claude])) =
                self.project_view
                    .results_ui(ui, today, &self.model_settings.aliases)
                && self.benchmark
            {
                emit_benchmark(BenchmarkEvent::Projects {
                    groups,
                    codex,
                    claude,
                });
            }
            return;
        }

        if self.dashboard_tab == DashboardTab::Trends {
            period_controls(
                ui,
                &mut self.dashboard_period,
                &[Period::Week, Period::Last7, Period::Last30],
            );
            ui.horizontal(|ui| {
                ui.label(RichText::new("Breakdown").color(muted(ui)));
                ui.selectable_value(&mut self.trend_breakdown, TrendBreakdown::Tool, "By tool");
                ui.selectable_value(&mut self.trend_breakdown, TrendBreakdown::Model, "By model");
            });
            ui.add_space(8.0);
        }
        self.sync_detail_visibility(ui.ctx());
        let history = self
            .history
            .as_ref()
            .filter(|history| history.through == today);
        if self.dashboard_tab == DashboardTab::Activity {
            egui::ScrollArea::vertical()
                .id_salt("activity-calendar")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.activity_view.ui(
                        ui,
                        today,
                        history,
                        self.snapshot.as_ref(),
                        self.appearance.text_size(),
                        self.benchmark,
                    );
                });
            return;
        }
        let days = chart_days(
            self.dashboard_period,
            today,
            history,
            self.snapshot.as_ref(),
        );
        let totals = range_totals(&days);
        let models = self
            .model_trends
            .as_ref()
            .filter(|report| report.through == today);
        egui::ScrollArea::vertical()
            .id_salt("dashboard-trends")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(error) = self.history_error.or(self.message) {
                    ui.label(error);
                }
                match self.trend_breakdown {
                    TrendBreakdown::Tool => {
                        show_history(ui, &days, totals.is_some(), BarMode::Tool)
                    }
                    TrendBreakdown::Model => {
                        if let Some(error) = self.model_trends_error {
                            ui.label(error);
                        }
                        if let Some(report) = models {
                            let chart = ModelChart::new(&days, report, Palette::workspace(ui));
                            show_history(
                                ui,
                                &days,
                                totals.is_some(),
                                BarMode::Model(&chart, &self.model_settings.aliases),
                            );
                            if self.benchmark
                                && totals.is_some()
                                && self.model_trends_error.is_none()
                                && self.reported_models != Some(self.dashboard_period)
                            {
                                self.reported_models = Some(self.dashboard_period);
                                emit_benchmark(BenchmarkEvent::ModelTrends {
                                    range: self.dashboard_period,
                                    days: days
                                        .iter()
                                        .enumerate()
                                        .map(|(index, day)| {
                                            (
                                                day.date,
                                                chart
                                                    .models(index)
                                                    .map(|(model, n)| (model.to_owned(), n))
                                                    .collect(),
                                            )
                                        })
                                        .collect(),
                                });
                            }
                        } else if self.model_trends_error.is_none() {
                            ui.label("Reading daily model usage…");
                        }
                    }
                }
                show_range_summary(ui, &days, totals, self.appearance.tool_rows());
            });
        let rendered = totals.map(|totals| (days.len(), totals));
        if self.benchmark && rendered != self.reported_dashboard {
            self.reported_dashboard = rendered;
            if let Some((days, [codex, claude])) = rendered {
                emit_benchmark(BenchmarkEvent::Dashboard {
                    days,
                    codex,
                    claude,
                });
            }
        }
    }

    fn publish_hub(&mut self) {
        if let Some(hub) = &mut self.hub
            && let Some((snapshot, observed)) = self.snapshot.as_ref().zip(self.hub_observed_at)
            && !self.snapshot_saved
        {
            hub.set_collection_interval(self.collection_settings.interval());
            hub.publish(
                snapshot,
                observed,
                self.history.as_ref(),
                self.lifetime.as_ref(),
                self.recent_models.as_ref(),
                self.hub_stale,
            );
        }
    }

    fn live_rate_ui(&mut self, ui: &mut Ui) {
        let now = Instant::now();
        let reading = self.live_rate.reading(now);
        if let Some(reading) = reading {
            ui.ctx()
                .request_repaint_after(reading.expires.saturating_duration_since(now));
        }
        data_card(ui, |ui| {
            ui.label(RichText::new("Live token rate").color(muted(ui)))
                .on_hover_text("Rates use the timing reported with new usage in the local logs.");
            if let Some(reading) = reading {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("{} tok/s", format_rate(reading.tokens_per_second)))
                            .strong()
                            .color(Palette::workspace(ui).accent),
                    )
                    .on_hover_text("Output tokens per second");
                    ui.label(
                        RichText::new(format!(
                            "{} tok/min",
                            format_rate(reading.tokens_per_minute)
                        ))
                        .strong(),
                    )
                    .on_hover_text("Total tokens per minute");
                });
            } else {
                ui.label("Idle");
            }
        });
        ui.add_space(6.0);
        if self.benchmark {
            let (active, speed, burn) = reading.map_or((false, 0.0, 0.0), |reading| {
                (true, reading.tokens_per_second, reading.tokens_per_minute)
            });
            if self.reported_rate != Some((active, speed, burn)) {
                self.reported_rate = Some((active, speed, burn));
                emit_benchmark(BenchmarkEvent::LiveRate {
                    active,
                    speed,
                    burn,
                });
            }
        }
    }

    fn home_ui(&mut self, ui: &mut Ui) {
        self.home_navigation(ui);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let regular = [Period::Today, Period::Month, Period::AllTime];
                let more = if regular.contains(&self.period) {
                    "More dates"
                } else {
                    self.period.label()
                };
                egui::ComboBox::from_id_salt("home-more-dates")
                    .selected_text(more)
                    .width(84.0)
                    .show_ui(ui, |ui| {
                        for period in [
                            Period::Yesterday,
                            Period::Week,
                            Period::Last7,
                            Period::Last30,
                        ] {
                            ui.selectable_value(&mut self.period, period, period.label());
                        }
                    })
                    .response
                    .on_hover_text("Date range");
                for period in regular.into_iter().rev() {
                    ui.selectable_value(&mut self.period, period, period.label());
                }
            });
        });
        ui.separator();
        if let Some(hub) = &self.hub {
            ui.label(RichText::new(format!("Hub address  {}", hub.address)).color(muted(ui)));
        }
        ui.add_space(6.0);
        if self.home_settings.show_live_rate() {
            self.live_rate_ui(ui);
        }

        let today = Local::now().date_naive();
        let data = UsageView::current(
            today,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let snapshot = data.snapshot;
        let sections = self.home_settings.sections();
        let trend_range = match self.period {
            Period::Today | Period::AllTime => Period::Last7,
            period => period,
        };
        let uses_history = trend_range == self.period
            || self
                .home_settings
                .sections()
                .any(|section| section == home::Section::Trends);
        let days = (uses_history && data.history.is_some()).then(|| data.days(trend_range));
        let range_totals = days.as_deref().and_then(range_totals);
        let RangeUsage {
            totals,
            pricing: report,
        } = data.range(self.period, range_totals);
        let currency = self.currency.display();

        if self.period != Period::Yesterday {
            if self.snapshot_saved && snapshot.is_some() {
                ui.label(RichText::new("Showing saved usage for today.").color(muted(ui)));
            }
            if let Some(message) = self.message {
                ui.label(RichText::new(message).color(muted(ui)));
            }
        }
        if uses_history && let Some(error) = self.history_error {
            ui.label(error);
        }

        let mut displayed_cost = None;
        egui::ScrollArea::vertical()
            .id_salt("home")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut recent_sessions = snapshot.filter(|_| self.period == Period::Today);
                for section in sections {
                    if matches!(section, home::Section::Trends | home::Section::Activity)
                        && let Some(snapshot) = recent_sessions.take()
                    {
                        show_home_sessions(
                            ui,
                            snapshot,
                            &mut self.expanded,
                            &self.model_settings.aliases,
                        );
                        ui.separator();
                    }
                    match section {
                        home::Section::Summary => {
                            let shows_cost = matches!(
                                self.period,
                                Period::Today | Period::Month | Period::AllTime
                            );
                            let cost = report
                                .filter(|_| shows_cost)
                                .map(|report| estimated_cost(report, currency));
                            let cost_metric = cost
                                .as_ref()
                                .map(|(label, unpriced)| (label.as_str(), *unpriced, currency));
                            if let Some(totals) = totals {
                                let tools = self.appearance.tool_rows();
                                home_summary(ui, totals, tools, cost_metric);
                                if self.benchmark && self.period == Period::Today {
                                    let dark = ui.visuals().dark_mode;
                                    let text_size = self.appearance.text_size();
                                    let total = totals.into_iter().sum();
                                    let state = (dark, text_size, tools, total);
                                    if self.reported_appearance != Some(state) {
                                        self.reported_appearance = Some(state);
                                        emit_benchmark(BenchmarkEvent::Appearance {
                                            dark,
                                            text_size,
                                            tools: tools.visible().collect(),
                                            total,
                                        });
                                    }
                                }
                            } else if self.period == Period::Today {
                                ui.label("Reading local usage…");
                            } else if self.period == Period::AllTime {
                                ui.label(self.lifetime_error.unwrap_or("Reading All Time usage…"));
                            } else if let Some(days) = &days {
                                show_range_summary(ui, days, None, self.appearance.tool_rows());
                            } else if self.history_error.is_none() {
                                ui.label("Reading daily history…");
                            }
                            if shows_cost {
                                if let Some(metric) = cost_metric {
                                    if totals.is_none() {
                                        show_cost_metric(ui, metric);
                                    }
                                    displayed_cost = cost.map(|(label, _)| label);
                                } else if self.period != Period::AllTime {
                                    let status = recent_model_status(
                                        self.recent_models.as_ref(),
                                        self.recent_models_error,
                                    );
                                    ui.label(RichText::new(status).color(muted(ui)));
                                }
                                price_refresh(
                                    ui,
                                    &self.collector,
                                    &mut self.refreshing_prices,
                                    &mut self.price_message,
                                );
                            }
                        }
                        home::Section::Models => {
                            if let Some(report) = report {
                                show_models(ui, report, &self.model_settings.aliases, currency);
                            } else {
                                ui.heading("Usage by model");
                                ui.label(match self.period {
                                    Period::Today | Period::Month => recent_model_status(
                                        self.recent_models.as_ref(),
                                        self.recent_models_error,
                                    ),
                                    Period::AllTime => {
                                        self.lifetime_error.unwrap_or("Reading model usage…")
                                    }
                                    _ => "Available for Today, This Month, and All Time.",
                                });
                            }
                        }
                        home::Section::Trends => {
                            if let Some(days) = &days {
                                show_history(ui, days, range_totals.is_some(), BarMode::Total);
                            } else {
                                ui.heading("Daily tokens");
                                if self.history_error.is_none() {
                                    ui.label("Reading daily history…");
                                }
                            }
                        }
                        home::Section::Activity => {
                            self.activity_view.ui(
                                ui,
                                today,
                                data.history,
                                snapshot,
                                self.appearance.text_size(),
                                self.benchmark,
                            );
                        }
                    }
                    ui.separator();
                }
                if let Some(snapshot) = recent_sessions {
                    show_home_sessions(
                        ui,
                        snapshot,
                        &mut self.expanded,
                        &self.model_settings.aliases,
                    );
                }
                if self.home_settings.sections().next().is_none() {
                    ui.label("Choose sections under Settings → Home.");
                }
            });
        if self.benchmark
            && self.period == Period::Today
            && let Some(snapshot) = snapshot
            && self.drawn_total != Some(snapshot.total)
        {
            self.drawn_total = Some(snapshot.total);
            ui.ctx().request_repaint();
        }
        if self.benchmark
            && currency.is_converted()
            && let Some(amount) = displayed_cost
            && self.reported_currency.as_ref() != Some(&amount)
        {
            self.reported_currency = Some(amount.clone());
            emit_benchmark(BenchmarkEvent::Currency { amount });
        }
    }

    fn home_navigation(&mut self, ui: &mut Ui) {
        let palette = Palette::workspace(ui);
        egui::Panel::bottom("home-navigation")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel)
                    .inner_margin(egui::Margin::symmetric(0, 6)),
            )
            .show(ui, |ui| {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.menu_button("Home", |ui| {
                        for (label, page) in [
                            ("Dashboard", Page::Dashboard),
                            ("Sessions", Page::Sessions),
                            ("Codex limits", Page::CodexLimits),
                        ] {
                            if ui.button(label).clicked() {
                                self.set_page(page, ui.ctx());
                                ui.close();
                            }
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Settings").clicked() {
                            self.set_page(Page::Settings, ui.ctx());
                        }
                        if ui.button("Refresh").clicked() {
                            self.refresh();
                            if self.detail_view == Some(DetailView::Activity) {
                                self.refresh_detail();
                            }
                        }
                    });
                });
            });
    }

    fn settings_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        if page_header(ui, "Settings", ["Back to Home"])[0] {
            self.set_page(Page::Usage, ui.ctx());
        }
        let previous_tab = self.settings_tab;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Home, "Home");
            ui.selectable_value(
                &mut self.settings_tab,
                SettingsTab::Appearance,
                "Appearance",
            );
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Tray, "Tray");
            ui.selectable_value(&mut self.settings_tab, SettingsTab::EdgeDock, "Edge Dock");
            ui.selectable_value(
                &mut self.settings_tab,
                SettingsTab::Bubble,
                "Floating bubble",
            );
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Models, "Models");
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Currency, "Currency");
            ui.selectable_value(
                &mut self.settings_tab,
                SettingsTab::Collection,
                "Collection",
            );
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Android, "Android Sync");
            ui.selectable_value(&mut self.settings_tab, SettingsTab::Shortcuts, "Shortcuts");
        });
        if self.settings_tab == SettingsTab::Shortcuts && previous_tab != SettingsTab::Shortcuts {
            self.startup.refresh();
        } else if self.settings_tab != SettingsTab::Shortcuts {
            self.shortcuts.stop_recording();
        }
        ui.separator();
        let mut started = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            if self.settings_tab != SettingsTab::Android
                && let Some(settings) = &mut self.android_sync
            {
                settings.conceal();
            }
            if self.settings_tab == SettingsTab::Home {
                let previous_live_rate = self.home_settings.show_live_rate();
                if let Some(range) = self.home_settings.ui(ui) {
                    self.period = range;
                }
                let show_live_rate = self.home_settings.show_live_rate();
                if show_live_rate != previous_live_rate {
                    self.live_rate = live_rate::Tracker::default();
                    self.reported_rate = None;
                    self.collector.set_live_rate(show_live_rate);
                }
            } else if self.settings_tab == SettingsTab::Appearance {
                self.appearance.ui(ui);
            } else if self.settings_tab == SettingsTab::Tray {
                if self.tray.settings_ui(ui) {
                    self.sync_quota_sources();
                }
            } else if self.settings_tab == SettingsTab::EdgeDock {
                if self.edge_dock.ui(ui, self.quota) {
                    self.sync_quota_sources();
                }
            } else if self.settings_tab == SettingsTab::Bubble {
                self.bubble.ui(ui);
            } else if self.settings_tab == SettingsTab::Shortcuts {
                self.shortcuts.ui(ui);
                ui.separator();
                self.startup.ui(ui);
            } else if self.settings_tab == SettingsTab::Models {
                let reports = self
                    .lifetime
                    .iter()
                    .chain(self.recent_models.iter().map(|r| &r.today));
                match self.model_settings.ui(ui, reports) {
                    model_settings::Change::None => {}
                    model_settings::Change::Alias => self.session_view.filtered_day = None,
                    model_settings::Change::Price => self.refresh_model_costs(),
                }
            } else if self.settings_tab == SettingsTab::Currency {
                self.currency.ui(ui);
            } else if self.settings_tab == SettingsTab::Collection {
                if self.collection_settings.ui(ui) {
                    let wake = ui.ctx().clone();
                    self.refreshing_prices = false;
                    self.price_message = None;
                    self.reset_collection();
                    self.collector.restart(
                        self.collection_settings.config(),
                        self.home_settings.show_live_rate(),
                        move || wake.request_repaint(),
                    );
                    self.quota = None;
                    self.sync_quota_sources();
                }
                ui.add_space(10.0);
                ui.separator();
                self.export.ui(
                    ui,
                    frame_window(frame).unwrap_or_default(),
                    self.period,
                    UsageView::current(
                        Local::now().date_naive(),
                        self.snapshot.as_ref(),
                        self.history.as_ref(),
                        self.recent_models.as_ref(),
                        self.lifetime.as_ref(),
                    ),
                );
            } else if let Some(settings) = &mut self.android_sync {
                started = settings.ui(ui, &mut self.hub);
            } else if let Some(hub) = &self.hub {
                ui.heading("Android Sync");
                ui.label("This Hub was started from the command line.");
                ui.monospace(format!("http://{}", hub.address));
            }
        });
        if started {
            self.publish_hub();
        }
    }

    fn refresh_model_costs(&mut self) {
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.collector.reprice();
        self.recent_reconciled = false;
        self.lifetime_reconciled = false;
        self.lifetime = None;
        self.recent_models = None;
        self.lifetime_error = None;
        self.recent_models_error = None;
        self.publish_hub();
    }

    fn reset_collection(&mut self) {
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.live_rate = live_rate::Tracker::default();
        self.hub_observed_at = None;
        self.hub_stale = false;
        if let Some(hub) = &self.hub {
            hub.reset();
        }
        self.snapshot = None;
        self.snapshot_saved = false;
        self.history = None;
        self.history_error = None;
        self.history_reconciled = false;
        self.recent_reconciled = false;
        self.lifetime_reconciled = false;
        self.lifetime = None;
        self.lifetime_error = None;
        self.recent_models = None;
        self.recent_models_error = None;
        self.message = None;
        self.expanded = None;
        self.drawn_total = None;
        self.reported_total = None;
        self.reported_history = None;
        self.reported_dashboard = None;
        self.reported_currency = None;
        self.model_trends = None;
        self.model_trends_error = None;
        self.reported_models = None;
        self.session_view.reset();
        self.activity_view = ActivityView::default();
        self.project_view.report = None;
        self.project_view.selected = None;
        self.project_view.error = None;
        match self.detail_view {
            Some(DetailView::Sessions) => self.session_view.load(),
            Some(DetailView::Projects(_)) => self.project_view.load(),
            Some(DetailView::Activity) => self.activity_view.load(),
            Some(DetailView::ModelTrends) | None => (),
        }
    }

    fn sync_quota_sources(&mut self) {
        let enabled = self.tray.shows_quota() || self.edge_dock.enabled();
        if !enabled {
            self.quota = None;
        }
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.collector.set_tray_quota(enabled);
    }

    fn report_history(&mut self, today: NaiveDate) {
        let Some(history) = self.history.as_ref().filter(|h| h.through == today) else {
            return;
        };
        let Some(snapshot) = self.snapshot.as_ref().filter(|s| s.day == today) else {
            return;
        };
        if self.history_error.is_some() {
            return;
        }
        let [Some(yesterday), Some(month), Some(last30)] =
            [Period::Yesterday, Period::Month, Period::Last30].map(|period| {
                range_totals(&chart_days(period, today, Some(history), Some(snapshot)))
                    .map(|[codex, claude]| codex + claude)
            })
        else {
            return;
        };
        let marker = (today, [yesterday, month, last30]);
        if self.reported_history != Some(marker) {
            self.reported_history = Some(marker);
            emit_benchmark(BenchmarkEvent::History {
                yesterday,
                month,
                last30,
            });
        }
    }
}

impl eframe::App for TrayApp {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if visuals.dark_mode {
            Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        } else {
            Palette::light_background()
        }
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.appearance.sync_caption(frame);
        self.currency.poll(ctx);
        if let Some(result) = self.export.poll()
            && self.benchmark
        {
            emit_benchmark(match result {
                export::Completed::Manual(saved) => BenchmarkEvent::Export { saved },
                export::Completed::Scheduled(outcome) => {
                    BenchmarkEvent::ScheduledExport { outcome }
                }
            });
        }
        if self.hide_after_frame {
            self.set_visible(ctx, false);
        }
        if self.page == Page::Settings
            && ctx.input(|input| input.viewport().focused == Some(false))
            && let Some(settings) = &mut self.android_sync
        {
            settings.conceal();
        }
        let mut updated = false;
        let mut publish_hub = false;
        while let Ok(update) = self.collector.updates.try_recv() {
            updated = true;
            match update {
                Update::SourceIdle => {
                    if self.hub_observed_at.is_some() && !self.hub_stale {
                        self.hub_observed_at = Some(Utc::now());
                        publish_hub = true;
                    }
                }
                Update::TrayQuota(reading) => self.quota = reading,
                Update::Reset => {
                    self.reset_collection();
                    publish_hub = false;
                }
                Update::Data(snapshot, archived, rate) => {
                    // Models and date ranges are scanned after the live snapshot.
                    self.history_reconciled = false;
                    self.recent_reconciled = false;
                    self.lifetime_reconciled = false;
                    if let Some(rate) = rate
                        && self.collector.is_current_rate(&rate)
                    {
                        self.live_rate.observe(rate.counters, rate.observed_at);
                        if self.benchmark {
                            emit_benchmark(BenchmarkEvent::RateScan {
                                active: self.live_rate.reading(Instant::now()).is_some(),
                            });
                        }
                    }
                    self.hub_observed_at = Some(Utc::now());
                    self.hub_stale = false;
                    publish_hub = true;
                    self.snapshot = Some(snapshot);
                    self.activity_view.update_today(archived);
                    self.snapshot_saved = false;
                    self.message = None;
                }
                Update::Cached(snapshot) => {
                    self.snapshot = Some(snapshot);
                    self.snapshot_saved = true;
                    self.message = Some("Refreshing usage…");
                }
                Update::History {
                    history,
                    reconciled,
                } => {
                    publish_hub = true;
                    self.history = Some(history);
                    self.history_error = None;
                    self.history_reconciled = reconciled;
                    self.reported_models = None;
                }
                Update::HistoryError(message) => self.history_error = Some(message),
                Update::Detail { revision, result } => {
                    if revision == self.detail_revision {
                        match result {
                            Ok(DetailReport::Sessions(index)) => {
                                self.session_view.update(Ok(index))
                            }
                            Ok(DetailReport::Projects(report)) => {
                                self.project_view.update(Ok(report))
                            }
                            Ok(DetailReport::Activity { history, warning }) => {
                                self.activity_view.update(history, warning);
                            }
                            Ok(DetailReport::ModelTrends(report)) => {
                                self.model_trends = Some(report);
                                self.model_trends_error = None;
                                self.reported_models = None;
                            }
                            Err(error) => match self.detail_view {
                                Some(DetailView::Sessions) => self.session_view.update(Err(error)),
                                Some(DetailView::Projects(_)) => {
                                    self.project_view.update(Err(error))
                                }
                                Some(DetailView::Activity) => {
                                    self.activity_view.fail(error);
                                }
                                Some(DetailView::ModelTrends) => {
                                    self.model_trends_error = Some(error)
                                }
                                None => (),
                            },
                        }
                    }
                }
                Update::Turns { revision, result } => {
                    if self.session_view.turn_revision == revision {
                        if self.benchmark
                            && let Ok(turns) = &result
                        {
                            emit_benchmark(BenchmarkEvent::Turns {
                                rows: turns.rows.clone(),
                                complete: turns.complete,
                            });
                        }
                        self.session_view.turns = Some(result);
                    }
                }
                Update::Lifetime(revision, result) if self.collector.is_current_price(revision) => {
                    publish_hub |= self.lifetime.is_some() || result.is_ok();
                    self.lifetime_reconciled = result.is_ok();
                    (self.lifetime, self.lifetime_error) = match result {
                        Ok(report) => (Some(report), None),
                        Err(message) => (None, Some(message)),
                    };
                }
                Update::RecentModels(revision, result)
                    if self.collector.is_current_price(revision) =>
                {
                    publish_hub |= self.recent_models.is_some() || result.is_ok();
                    self.recent_reconciled = result.is_ok();
                    (self.recent_models, self.recent_models_error) = match result {
                        Ok(report) => (Some(report), None),
                        Err(message) => (None, Some(message)),
                    };
                }
                Update::Lifetime(..) | Update::RecentModels(..) => {}
                Update::PriceRefresh(result) => {
                    self.refreshing_prices = false;
                    self.price_message = Some(match result {
                        Ok(()) => "Pricing catalogs refreshed.",
                        Err(message) => message,
                    });
                }
                Update::Error(message) => {
                    self.message = Some(message);
                    if !self.hub_stale && self.hub_observed_at.is_some() {
                        self.hub_stale = true;
                        publish_hub = true;
                    }
                }
            }
        }
        if publish_hub {
            self.publish_hub();
        }
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::Shortcut => {
                    let was_focused = frame_window(frame).is_some_and(|window| unsafe {
                        GetForegroundWindow() == window
                            && IsWindowVisible(window) != 0
                            && IsIconic(window) == 0
                    });
                    if self.benchmark {
                        emit_benchmark(BenchmarkEvent::Shortcut {
                            show: !was_focused,
                            was_focused,
                        });
                    }
                    self.set_visible(ctx, !was_focused);
                }
                Action::Toggle => {
                    let minimized = ctx.input(|input| input.viewport().minimized == Some(true));
                    if self.visible && !minimized {
                        self.set_visible(ctx, false);
                    } else {
                        self.open_home(ctx);
                    }
                }
                Action::Show => self.open_home(ctx),
                Action::MoveBubble(position) => self.bubble.move_to(position),
                Action::Settings => {
                    self.set_page(Page::Settings, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Sessions => {
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                }
                Action::CodexLimits => {
                    if self.page == Page::CodexLimits {
                        self.codex_limits.refresh(ctx);
                    }
                    self.set_page(Page::CodexLimits, ctx);
                    self.set_visible(ctx, true);
                }
                Action::SearchSessions(query) => {
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                    self.session_view.query = query;
                    self.session_view.filtered_day = None;
                    self.session_view.reset_scroll = true;
                }
                Action::OpenSession(query) => {
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                    self.session_view.query = query;
                    self.session_view.filtered_day = None;
                    self.session_view.reset_scroll = true;
                    self.session_view.select_first = true;
                }
                Action::Dashboard(period) => {
                    self.dashboard_tab = DashboardTab::Trends;
                    if let Some(period) = period {
                        self.dashboard_period = period;
                        self.trend_breakdown = TrendBreakdown::Tool;
                    }
                    self.reported_dashboard = None;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::ModelTrends(period) => {
                    self.dashboard_tab = DashboardTab::Trends;
                    self.dashboard_period = period;
                    self.trend_breakdown = TrendBreakdown::Model;
                    self.reported_models = None;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Activity => {
                    self.dashboard_tab = DashboardTab::Activity;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Projects(range) => {
                    self.dashboard_tab = DashboardTab::Projects;
                    self.project_view.range = range;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Hide => self.set_visible(ctx, false),
                Action::Export(request) => self.export.benchmark(
                    request,
                    UsageView::current(
                        Local::now().date_naive(),
                        self.snapshot.as_ref(),
                        self.history.as_ref(),
                        self.recent_models.as_ref(),
                        self.lifetime.as_ref(),
                    ),
                    ctx,
                ),
                Action::Refresh => self.refresh(),
                Action::Quit => {
                    self.codex_limits.close();
                    self.quitting = true;
                    if self.export.in_progress() {
                        self.message = Some("Finishing the export before quitting.");
                    }
                }
            }
        }
        if self.quitting && !self.export.in_progress() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !self.quitting {
                self.set_visible(ctx, false);
            }
        }
        if !self.quitting && self.export.schedule_enabled() {
            self.export.check_schedule(
                UsageView::current(
                    Local::now().date_naive(),
                    self.snapshot.as_ref(),
                    self.history.as_ref(),
                    self.recent_models.as_ref(),
                    self.lifetime.as_ref(),
                ),
                export::Freshness {
                    snapshot: !self.snapshot_saved && !self.hub_stale,
                    history: self.history_reconciled && self.history_error.is_none(),
                    recent: self.recent_reconciled,
                    lifetime: self.lifetime_reconciled,
                },
                ctx,
            );
        }
        self.sync_detail_visibility(ctx);
        if self.report_hidden {
            if is_window_visible(frame) == Some(false) {
                self.report_hidden = false;
                emit_benchmark(BenchmarkEvent::Hidden);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(35));
            }
        }
        if self.benchmark && self.visible && self.drawn_total != self.reported_total {
            self.reported_total = self.drawn_total;
            if let Some(tokens) = self.drawn_total {
                emit_benchmark(BenchmarkEvent::Render { tokens });
            }
        }
        if self.benchmark && updated {
            self.report_history(Local::now().date_naive());
        }
        if updated {
            self.tray.invalidate();
            self.edge_dock.invalidate();
        }
        let currency = self.currency.display();
        let snapshot = self
            .snapshot
            .as_ref()
            .filter(|_| !self.snapshot_saved && !self.hub_stale);
        self.bubble.update(ctx, snapshot);
        self.edge_dock
            .update(ctx, currency, self.appearance.text_size(), || {
                (
                    snapshot,
                    self.recent_models.as_ref().map(|reports| &reports.today),
                    self.quota,
                )
            });
        if self.tray.update(ctx, currency, self.quota, || {
            UsageView::current(
                Local::now().date_naive(),
                snapshot,
                self.history
                    .as_ref()
                    .filter(|_| self.history_reconciled && self.history_error.is_none()),
                self.recent_models.as_ref(),
                self.lifetime.as_ref().filter(|_| self.lifetime_reconciled),
            )
        }) && self.benchmark
        {
            emit_benchmark(BenchmarkEvent::TrayReadouts {
                rows: self.tray.rows.clone(),
            });
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if std::mem::take(&mut self.tray_start) {
            // eframe shows the root after its first paint. Hide it on the next pass.
            self.hide_after_frame = true;
            ui.ctx().request_repaint();
            return;
        }
        if !self.visible {
            return;
        }
        let workspace =
            matches!(self.page, Page::Usage | Page::Dashboard).then(|| Palette::workspace(ui));
        let mut panel = egui::Frame::new().inner_margin(22);
        if let Some(palette) = workspace {
            panel = panel.fill(palette.panel).inner_margin(16);
        }
        panel.show(ui, |ui| {
            if let Some(palette) = workspace {
                ui.set_min_size(ui.available_size());
                palette.workspace_style(ui);
            }
            match self.page {
                Page::Settings => {
                    self.settings_ui(ui, frame);
                    return;
                }
                Page::Sessions => {
                    self.session_history_ui(ui);
                    return;
                }
                Page::CodexLimits => {
                    if self.codex_limits.ui(ui, self.benchmark) {
                        self.set_page(Page::Usage, ui.ctx());
                    }
                    return;
                }
                Page::Dashboard => {
                    self.dashboard_ui(ui);
                    return;
                }
                Page::Usage => (),
            }
            self.home_ui(ui);
        });
    }
}

fn frame_window(frame: &eframe::Frame) -> Option<HWND> {
    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.hwnd.get() as HWND)
}

fn is_window_visible(frame: &eframe::Frame) -> Option<bool> {
    let handle = frame_window(frame)?;
    // The window handle is valid for the lifetime of this frame borrow.
    Some(unsafe { IsWindowVisible(handle) } != 0)
}

fn page_header<const N: usize>(ui: &mut Ui, title: &str, actions: [&str; N]) -> [bool; N] {
    let width = |text: &str, style: egui::TextStyle| {
        ui.painter()
            .layout_no_wrap(text.into(), style.resolve(ui.style()), Color32::PLACEHOLDER)
            .size()
            .x
    };
    let gap = ui.spacing().item_spacing.x;
    let padding = 2.0 * ui.spacing().button_padding.x;
    let min_button = ui.spacing().interact_size.x;
    let inline_width =
        actions
            .iter()
            .fold(width(title, egui::TextStyle::Heading), |total, action| {
                total + (width(action, egui::TextStyle::Button) + padding).max(min_button) + gap
            });
    let buttons = |ui: &mut Ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            actions.map(|label| ui.button(label).clicked())
        })
        .inner
    };
    if inline_width <= ui.available_width() {
        ui.horizontal(|ui| {
            ui.heading(title);
            buttons(ui)
        })
        .inner
    } else {
        ui.heading(title);
        ui.horizontal(buttons).inner
    }
}

fn format_rate(value: f64) -> String {
    if value > 0.0 && value < 0.1 {
        "<0.1".to_owned()
    } else if value < 100.0 {
        format!("{value:.1}")
    } else {
        format_tokens(value.round() as u128)
    }
}

fn period_controls(ui: &mut Ui, selected: &mut Period, periods: &[Period]) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Date range").color(muted(ui)));
        for &period in periods {
            ui.selectable_value(selected, period, period.label());
        }
    });
}

fn data_card(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let palette = Palette::workspace(ui);
    egui::Frame::new()
        .fill(palette.card)
        .stroke(egui::Stroke::new(
            1.0,
            palette.secondary.gamma_multiply(0.17),
        ))
        .corner_radius(9)
        .inner_margin(13)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui);
        });
}

fn home_summary(
    ui: &mut Ui,
    totals: [u128; 2],
    tools: ToolRows,
    cost: Option<(&str, u128, currency::Display)>,
) {
    let palette = Palette::workspace(ui);
    let size = ui.text_style_height(&egui::TextStyle::Body) * 3.2;
    ui.label(
        RichText::new("Total tokens")
            .small()
            .monospace()
            .color(palette.secondary),
    );
    ui.label(
        RichText::new(format_tokens(totals[0] + totals[1]))
            .size(size)
            .strong()
            .color(palette.text),
    );
    if let Some(cost) = cost {
        show_cost_metric(ui, cost);
    }
    tool_summary(ui, totals, tools);
}

fn tool_summary(ui: &mut Ui, totals: [u128; 2], tools: ToolRows) {
    let palette = Palette::workspace(ui);
    ui.horizontal_wrapped(|ui| {
        for tool in tools.visible() {
            let (total, color) = match tool {
                Tool::Codex => (totals[0], palette.accent),
                Tool::Claude => (totals[1], palette.claude),
            };
            ui.label(
                RichText::new(format!("{}  {}", tool.name(), format_tokens(total)))
                    .small()
                    .color(color),
            );
        }
    });
}

fn show_home_sessions(
    ui: &mut Ui,
    snapshot: &Snapshot,
    expanded: &mut Option<(Tool, String)>,
    aliases: &Aliases,
) {
    ui.heading("Recent sessions");
    if snapshot.sessions.is_empty() {
        ui.label("No sessions today.");
    }
    for session in snapshot.sessions.iter().take(40) {
        show_session(ui, session, expanded, aliases);
    }
}

fn usage_row(ui: &mut Ui, name: &str, tokens: impl std::fmt::Display) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(format_tokens(tokens)).strong());
        });
    });
}

fn estimated_cost(report: &ModelReport, currency: currency::Display) -> (String, u128) {
    let total = report.tool_totals().into_iter().sum();
    let (cost, unpriced) = report.pricing_totals();
    (currency.cost(cost, total, unpriced), unpriced)
}

fn show_cost_metric(ui: &mut Ui, (label, unpriced, currency): (&str, u128, currency::Display)) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(label).monospace())
            .on_hover_text(currency.source_label());
        ui.small(RichText::new("Estimated cost").color(Palette::workspace(ui).secondary));
        if unpriced > 0 {
            ui.small(format!("{} unpriced tokens", format_tokens(unpriced)));
        }
    });
}

fn recent_model_status(
    recent: Option<&RecentModelReports>,
    error: Option<&'static str>,
) -> &'static str {
    error.unwrap_or(if recent.is_some() {
        "Model details unavailable for these totals."
    } else {
        "Reading model usage…"
    })
}

fn price_refresh(
    ui: &mut Ui,
    collector: &Collector,
    refreshing: &mut bool,
    message: &mut Option<&'static str>,
) {
    ui.add_space(4.0);
    if ui
        .add_enabled(!*refreshing, egui::Button::new("Refresh prices"))
        .on_hover_text("Download current pricing catalogs for local cost estimates.")
        .clicked()
    {
        *refreshing = true;
        *message = Some("Downloading pricing catalogs…");
        collector.refresh_prices();
    }
    if let Some(text) = *message {
        ui.label(RichText::new(text).color(muted(ui)));
    }
}

fn show_models(
    ui: &mut Ui,
    lifetime: &ModelReport,
    aliases: &Aliases,
    currency: currency::Display,
) {
    ui.heading("Usage by model");
    if lifetime.models.values().all(|models| models.is_empty()) {
        ui.label("No model usage recorded.");
        return;
    }
    for (tool, models) in &lifetime.models {
        if models.is_empty() {
            continue;
        }
        ui.add_space(5.0);
        ui.label(RichText::new(tool.name()).color(muted(ui)));
        let mut rows: Vec<_> = models.iter().collect();
        rows.sort_by(|(name_a, a), (name_b, b)| {
            (name_a.as_str() == OTHER_MODELS)
                .cmp(&(name_b.as_str() == OTHER_MODELS))
                .then_with(|| b.tokens.total().cmp(&a.tokens.total()))
                .then_with(|| name_a.cmp(name_b))
        });
        for (model, usage) in rows {
            let tokens = usage.tokens.total();
            let missing = usage.unpriced_tokens;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(model_label(aliases, model)).strong())
                    .on_hover_text(model);
                let cost = currency.cost(usage.cost_usd, tokens.into(), missing.into());
                ui.label(format!("{} tokens · {cost}", format_tokens(tokens)));
                if missing > 0 {
                    ui.label(
                        RichText::new(format!("{} unpriced tokens", format_tokens(missing)))
                            .color(muted(ui)),
                    );
                }
            });
        }
    }
}

fn show_range_summary(ui: &mut Ui, days: &[ChartDay], totals: Option<[u128; 2]>, tools: ToolRows) {
    if let Some(totals) = totals {
        ui.label(
            RichText::new(format!(
                "{} total tokens",
                format_tokens(totals.into_iter().sum::<u128>())
            ))
            .strong(),
        );
        tool_summary(ui, totals, tools);
    } else {
        let count = days.iter().filter(|d| d.tokens.is_none()).count();
        ui.label(format!(
            "Range total unavailable. Missing daily totals: {count}."
        ));
    }
}

#[derive(Clone, Copy)]
enum BarMode<'a> {
    Total,
    Tool,
    Model(&'a ModelChart<'a>, &'a Aliases),
}

impl BarMode<'_> {
    fn day_label(self, index: usize, day: &ChartDay, expanded: bool) -> String {
        let mut label = day.label();
        if let Self::Model(chart, aliases) = self {
            let mut append = |model, tokens| {
                let model = model_label(aliases, model);
                let _ = write!(label, "\n{model} · {}", format_tokens(tokens));
            };
            if expanded {
                for (model, tokens) in chart.models(index) {
                    append(model, tokens);
                }
            } else {
                for (model, _, tokens) in chart.segments(index) {
                    append(model, tokens);
                }
            }
        }
        label
    }
}

fn show_history(ui: &mut Ui, days: &[ChartDay], complete: bool, mode: BarMode<'_>) {
    data_card(ui, |ui| show_history_card(ui, days, complete, mode));
}

fn show_history_card(ui: &mut Ui, days: &[ChartDay], complete: bool, mode: BarMode<'_>) {
    let palette = Palette::workspace(ui);
    ui.heading("Daily tokens");
    let date_label = |day: &ChartDay| day.date.format("%b %-d, %Y").to_string();
    let mut span = date_label(&days[0]);
    if days.len() > 1 {
        span.push_str(" – ");
        span.push_str(&date_label(&days[days.len() - 1]));
    }
    ui.label(RichText::new(span).color(muted(ui)));
    let peak = days.iter().filter_map(ChartDay::total).max().unwrap_or(0);
    if peak > 0 {
        ui.small(format!("Peak daily usage: {} tokens", format_tokens(peak)));
    } else if complete {
        ui.label("No tokens recorded in this period.");
    }
    if !matches!(mode, BarMode::Total) {
        let tools = [
            (Tool::Codex.name(), palette.accent),
            (Tool::Claude.name(), palette.claude),
        ];
        let (legend, aliases) = match mode {
            BarMode::Model(chart, aliases) => (chart.legend.as_slice(), Some(aliases)),
            _ => (tools.as_slice(), None),
        };
        if !legend.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for &(name, color) in legend {
                    let label = aliases.map_or(name, |aliases| model_label(aliases, name));
                    ui.label(RichText::new(label).color(color));
                }
            });
        }
    }
    daily_bars(ui, days, peak, mode);
    if days.iter().any(|day| day.total() == Some(0)) {
        ui.small("Dots mark days with zero tokens.");
    }
    if !complete {
        ui.small("Crosses mark unavailable days.");
    }
    egui::CollapsingHeader::new("Daily details").show(ui, |ui| {
        for (index, day) in days.iter().enumerate() {
            ui.label(mode.day_label(index, day, true));
        }
    });
}

fn daily_bars(ui: &mut Ui, days: &[ChartDay], peak: u128, mode: BarMode<'_>) {
    let palette = Palette::workspace(ui);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let axis_color = palette.secondary.gamma_multiply(0.26);
    let label_width = ui
        .painter()
        .layout_no_wrap(format_tokens(peak), font.clone(), palette.secondary)
        .size()
        .x;
    let chart_height = if matches!(mode, BarMode::Total) {
        113.0
    } else {
        209.0
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), chart_height),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + label_width + 8.0,
            rect.top() + font.size * 0.7,
        ),
        egui::pos2(rect.right() - 3.0, rect.bottom() - font.size - 7.0),
    );
    let axis_ticks = peak.min(3) as u8;
    for tick in 0..=axis_ticks {
        let fraction = f32::from(tick) / f32::from(axis_ticks.max(1));
        let value = peak * u128::from(tick) / u128::from(axis_ticks.max(1));
        let y = plot.bottom() - plot.height() * fraction;
        painter.hline(plot.x_range(), y, egui::Stroke::new(1.0, axis_color));
        painter.text(
            egui::pos2(plot.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            format_tokens(value),
            font.clone(),
            palette.secondary,
        );
    }
    let slot = plot.width() / days.len() as f32;
    let width = (slot * 0.7).min(34.0);
    let baseline = plot.bottom();
    for (i, day) in days.iter().enumerate() {
        let x = plot.left() + slot * (i as f32 + 0.5);
        match day.total() {
            Some(0) => {
                painter.circle_filled(egui::pos2(x, baseline), 1.6, palette.secondary);
            }
            Some(n) => {
                let height = ((n as f32 / peak as f32) * plot.height()).max(2.0);
                let bar = egui::Rect::from_min_max(
                    egui::pos2(x - width / 2.0, baseline - height),
                    egui::pos2(x + width / 2.0, baseline),
                );
                if let BarMode::Model(chart, _) = mode {
                    let mut bottom = bar.bottom();
                    for (_, color, tokens) in chart.segments(i) {
                        let top = (bottom - height * (tokens as f32 / n as f32)).max(bar.top());
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(bar.left(), top),
                                egui::pos2(bar.right(), bottom),
                            ),
                            0.0,
                            color,
                        );
                        bottom = top;
                    }
                } else if matches!(mode, BarMode::Tool)
                    && let Some([codex, _]) = day.tokens
                {
                    painter.rect_filled(bar, 2.0, palette.claude);
                    if codex > 0 {
                        let portion = height * (codex as f32 / n as f32);
                        let codex_bar = egui::Rect::from_min_max(
                            bar.min,
                            egui::pos2(bar.right(), bar.top() + portion),
                        );
                        painter.rect_filled(codex_bar, 2.0, palette.accent);
                    }
                } else {
                    painter.rect_filled(bar, 2.0, palette.accent);
                }
            }
            None => {
                let center = egui::pos2(x, baseline - 1.0);
                for slope in [-2.5, 2.5] {
                    let offset = egui::vec2(2.5, slope);
                    painter
                        .line_segment([center - offset, center + offset], (1.2, palette.secondary));
                }
            }
        }
    }
    let last = days.len() - 1;
    let intervals = (plot.width() / (font.size * 6.0)).floor().clamp(1.0, 7.0) as usize;
    let stride = last.div_ceil(intervals).max(1);
    for index in (0..last)
        .step_by(stride)
        .filter(|&i| i == 0 || last - i >= stride)
        .chain([last])
    {
        let label = painter.layout_no_wrap(
            days[index].date.format("%-m/%-d").to_string(),
            font.clone(),
            palette.secondary,
        );
        let min = plot.left();
        let max = (plot.right() - label.size().x).max(min);
        let center = plot.left() + slot * (index as f32 + 0.5);
        let x = (center - label.size().x / 2.0).clamp(min, max);
        painter.galley(egui::pos2(x, baseline + 4.0), label, palette.secondary);
    }
    if let Some(pos) = response.hover_pos().filter(|pos| plot.contains(*pos)) {
        let index = ((pos.x - plot.left()) / slot) as usize;
        if let Some(day) = days.get(index) {
            response.on_hover_text(mode.day_label(index, day, false));
        }
    }
}

fn show_session(
    ui: &mut Ui,
    session: &Session,
    expanded: &mut Option<(Tool, String)>,
    aliases: &Aliases,
) {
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
            .frame_when_inactive(false),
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
            .fill(Palette::workspace(ui).card)
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                session_usage(ui, session, aliases);
            });
    }
}

fn session_usage(ui: &mut Ui, session: &Session, aliases: &Aliases) {
    for (model, tokens) in &session.models {
        usage_row(ui, model_label(aliases, model), tokens.total());
    }
    ui.separator();
    usage_row(ui, "Input", session.tokens.input);
    usage_row(ui, "Output", session.tokens.output);
    usage_row(ui, "Cache read", session.tokens.cache_read);
    usage_row(ui, "Cache write", session.tokens.cache_write);
    if session.tokens.reasoning != 0 {
        usage_row(ui, "Reasoning", session.tokens.reasoning);
    }
}

fn show_turns(ui: &mut Ui, turns: &Turns, session: &Session, aliases: &Aliases) {
    if turns.rows.is_empty() {
        ui.label("No turn usage recorded.");
    }
    if !turns.complete {
        ui.label("Some turn records could not be read.");
    } else if turns.total != u128::from(session.tokens.total()) {
        ui.label("Recorded turns do not add up to the session total.");
    }
    let row_height = 70.0_f32.max(
        4.0 * ui.text_style_height(&egui::TextStyle::Small)
            + ui.text_style_height(&egui::TextStyle::Body)
            + 3.0 * ui.spacing().item_spacing.y,
    );
    egui::ScrollArea::vertical()
        .id_salt(("session-turns", session.tool.name(), &session.id))
        .max_height(220.0)
        .show_rows(ui, row_height, turns.rows.len(), |ui, visible| {
            for index in visible {
                let turn = &turns.rows[index];
                ui.allocate_ui(egui::vec2(ui.available_width(), row_height), |ui| {
                    ui.set_min_height(row_height);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.strong(format!("Turn {}", index + 1));
                        if let Some(time) = turn.time {
                            ui.small(
                                time.with_timezone(&Local)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string(),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.strong(format!("{} tokens", format_tokens(turn.total())));
                        });
                    });
                    if let Some(model) = &turn.model {
                        ui.small(model_label(aliases, model));
                    }
                    ui.horizontal_wrapped(|ui| {
                        for (label, count) in [
                            ("Input", turn.input),
                            ("Output", turn.output),
                            ("Cache read", turn.cache_read),
                            ("Cache write", turn.cache_write),
                            ("Reasoning (in output)", turn.reasoning),
                        ] {
                            if count != 0 {
                                ui.small(format!("{label} {}", format_tokens(count)));
                            }
                        }
                    });
                });
            }
        });
}

fn compact_tokens(tokens: u64) -> String {
    for (unit, size) in [("T", 1e12), ("B", 1e9), ("M", 1e6), ("K", 1e3)] {
        if tokens as f64 >= size {
            return format!("{:.1}{unit}", tokens as f64 / size);
        }
    }
    tokens.to_string()
}

fn format_tokens(tokens: impl std::fmt::Display) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::DailyTotal;
    use crate::usage::Tokens;
    use std::sync::Arc;

    #[test]
    fn largest_text_keeps_the_narrow_session_header_in_two_rows() {
        let ctx = Context::default();
        let mut heights = Vec::new();
        for width in [296.0, 430.0] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 390.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= 1.2;
                    }
                    let start = ui.next_widget_position().y;
                    page_header(ui, "Session history", ["Back to Home", "Refresh"]);
                    heights.push(ui.next_widget_position().y - start);
                },
            );
            output.textures_delta.clear();
        }
        assert!(heights[0] > heights[1] + 10.0);
        assert!(heights[0] < 70.0);
    }

    #[test]
    fn ranges_follow_local_calendar_dates() {
        let march = NaiveDate::from_ymd_opt(2024, 3, 1).unwrap();
        let leap_day = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        let february = NaiveDate::from_ymd_opt(2024, 2, 1).unwrap();
        assert_eq!(Period::Yesterday.dates(march), Some((leap_day, leap_day)));
        assert_eq!(Period::Month.dates(march), Some((march, march)));
        assert_eq!(
            Period::Last7.dates(march),
            Some((march - Days::new(6), march))
        );
        assert_eq!(Period::Last30.dates(march), Some((february, march)));
        let first = NaiveDate::from_ymd_opt(2024, 12, 1).unwrap();
        let last = first + Days::new(30);
        assert_eq!(Period::Month.dates(last), Some((first, last)));
        assert_eq!(
            Period::Last30.dates(last),
            Some((first + Days::new(1), last))
        );
        assert_eq!(Period::AllTime.dates(last), None);
    }

    #[test]
    fn this_week_rolls_over_on_sunday_without_resetting_last_seven_days() {
        let saturday: NaiveDate = "2023-12-30".parse().unwrap();
        let sunday = saturday.succ_opt().unwrap();
        let monday = sunday.succ_opt().unwrap();
        assert_eq!(
            Period::Week.dates(saturday),
            Some(("2023-12-24".parse().unwrap(), saturday))
        );
        assert_eq!(Period::Week.dates(sunday), Some((sunday, sunday)));
        assert_eq!(Period::Week.dates(monday), Some((sunday, monday)));
        let history = History {
            through: sunday,
            days: Arc::from([DailyTotal {
                day: saturday,
                codex: 140,
                claude: 0,
            }]),
        };
        let snapshot = Snapshot {
            day: sunday,
            total: 210,
            tools: [(
                Tool::Claude,
                Tokens {
                    output: 210,
                    ..Tokens::default()
                },
            )]
            .into(),
            sessions: Vec::new(),
        };
        let week = chart_days(Period::Week, sunday, Some(&history), Some(&snapshot));
        assert_eq!(range_totals(&week), Some([0, 210]));
        let last7 = chart_days(Period::Last7, sunday, Some(&history), Some(&snapshot));
        assert_eq!(last7.len(), 7);
        assert_eq!(last7[5].tokens, Some([140, 0]));
        assert_eq!(last7[6].tokens, Some([0, 210]));
    }

    #[test]
    fn current_snapshot_replaces_today_while_missing_days_stay_unavailable() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 3).unwrap();
        let history = History {
            through: today,
            days: Arc::from([
                DailyTotal {
                    day: today - Days::new(1),
                    codex: 0,
                    claude: 0,
                },
                DailyTotal {
                    day: today,
                    codex: 10,
                    claude: 25,
                },
            ]),
        };
        let mut snapshot = Snapshot {
            day: today,
            total: 32,
            tools: [(
                Tool::Claude,
                Tokens {
                    output: 32,
                    ..Default::default()
                },
            )]
            .into(),
            sessions: Vec::new(),
        };
        let days = chart_days(Period::Month, today, Some(&history), Some(&snapshot));
        assert_eq!(days.len(), 3);
        assert_eq!(days[0].tokens, None);
        assert_eq!(days[1].total(), Some(0));
        assert_eq!(days[2].tokens, Some([0, 32]));
        assert_eq!(range_totals(&days), None);
        assert_eq!(range_totals(&days[1..]), Some([0, 32]));
        snapshot.day = today - Days::new(1);
        let days = chart_days(Period::Month, today, Some(&history), Some(&snapshot));
        assert_eq!(days[1].total(), Some(0));
        assert_eq!(days[2].tokens, None);
    }
}
