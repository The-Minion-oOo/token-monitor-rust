mod activity;
mod activity_home;
mod activity_stage;
mod advanced_settings;
mod android_sync;
mod appearance;
mod background_image;
mod billing;
mod billing_calendar;
mod billing_history;
mod bubble;
pub(crate) mod child_job;
mod chrome;
mod codex_limits;
mod collection_settings;
mod color_picker;
mod currency;
mod dashboard;
mod dashboard_attribution;
mod dashboard_backdrop;
mod dashboard_dates;
mod dashboard_display_mode;
mod dashboard_flow;
mod dashboard_history_summary;
mod dashboard_limits;
mod dashboard_ribbon;
mod dashboard_trend_costs;
mod dashboard_trends;
mod dashboard_window;
mod dashboard_work;
mod detail_tokens;
mod edge_dock;
mod export;
pub(crate) mod file_picker;
mod home;
mod http;
mod hub_receiver;
mod launch;
mod limit_settings;
mod model_chart;
mod model_settings;
mod ordered_rows;
mod popover;
mod project_rows;
mod project_shares;
use crate::{atomic_file, profile_json};
pub(crate) mod proxy;
mod release_check;
mod search_field;
mod secret_clipboard;
mod sessions;
mod settings;
mod shortcuts;
mod startup;
mod subscriptions;
mod support_report;
mod surface;
mod sync_settings;
mod theme;
mod tool_limits;
mod tools_usage;
mod top_ups;
mod tray;
mod workspace_views;

use crate::desktop_import;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{Look, icons, paint};
use crate::desktop_plugins::{self, PageAction as PluginPageAction};
use crate::desktop_ui::{
    compact_tokens, format_tokens, icon_pixels, token_total, token_total_with_caption,
};
use crate::history::{History, SessionDay, SessionDayError};
use crate::hub::{self, Hub, HubSettings};
use crate::live_rate;
use crate::projects::{ProjectHeadline, ProjectRange, ProjectReport};
use crate::session_history::{SessionIndex, SessionPeriod, SessionRange};
use crate::transcripts::{Transcript, Turn, Turns, WSL_STOPPED};
use crate::tray_quota::Observation;
use crate::usage::{
    ByTool, ClaudeProcessSession, Collector, Config, DetailReport, DetailSurface, DetailView,
    FullScan, HOME_DEFAULT_ROWS, HomeSession, ModelReport, ModelTrends, ModelWatch,
    RecentModelReports, Snapshot, Tool, Update, snapshot_totals,
};
use activity::ActivityView;
use appearance::{Palette, TextSize, ToolRows, muted};
#[cfg(test)]
use chrono::Days;
use chrono::{DateTime, Local, NaiveDate, Utc};
use eframe::egui::{self, Context, RichText, Ui, ViewportCommand};
use model_chart::ModelChart;
use model_settings::{Aliases, label as model_label};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use search_field::SearchField;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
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
    PreviewBubble(surface::Rect),
    /// A second launch of this profile.
    Reveal,
    Settings,
    SettingsGeneral,
    SettingsTray,
    SettingsWindow(settings::WindowSection),
    SettingsSection(settings::Section),
    /// Opens the Status view's settings under Main.
    SettingsStatus,
    /// Opens the color groups, scrolled to Vendor Colors when true.
    SettingsColors(bool),
    CollectionChange(collection_settings::Change),
    SyncMethod(sync_settings::Method, Option<u16>),
    SupportReport,
    TrayDisplay(tray::Layout),
    TrayDock(edge_dock::Shortcut),
    TrayWindow(Option<chrome::WindowMode>),
    Sessions,
    Tools,
    Models,
    CodexLimits,
    CodexAccount(codex_limits::accounts::BenchmarkCommand),
    CodexProxy(proxy::Saved),
    ConnectHub(String, String),
    DisconnectHub,
    SavedHub(hub_receiver::Command),
    RemoveHubDevice(String),
    HubHistory(NaiveDate, NaiveDate),
    HubProjects(crate::hub_client::ProjectRange),
    HubSessions(hub_receiver::SessionSelection),
    HubSharedSettings(hub_receiver::SharedCommand),
    HubCodexLabel(String),
    ToolAccounts(String),
    HubToolLabel(usize, String),
    TopUps(Option<NaiveDate>, Option<(Option<usize>, top_ups::Draft)>),
    ClaudeLimits,
    ProviderStatus,
    CheckProviderStatus,
    DiscordSharing(bool),
    Plugins,
    PluginCommand(desktop_plugins::Command),
    Language(Language),
    Subscriptions(
        Option<NaiveDate>,
        Option<(Option<usize>, subscriptions::Draft)>,
    ),
    Dashboard(Option<Period>),
    OpenDashboardWindow,
    CloseDashboardWindow,
    MinimizeDashboardWindow,
    DashboardWindowRange(Period),
    DashboardDevice(usize),
    DashboardFollowMain(bool),
    DashboardToggleRange(Period),
    DashboardMainRangesFixture(dashboard_dates::MainFixture),
    DashboardWindowTab(dashboard_window::Pane),
    DashboardWindowSettings(Option<dashboard_window::SettingsPage>),
    DashboardActivityStage(activity_stage::Stage),
    DashboardActivityMetric(activity_stage::Metric),
    DashboardActivityDay(Option<NaiveDate>),
    DashboardSkyline(activity_stage::skyline::Control),
    DashboardCalendar(billing_calendar::Control),
    DashboardBillingChart(billing_history::Control),
    DashboardVelocity(bool),
    DashboardDisplayMode(dashboard_display_mode::Mode),
    DashboardBackground(dashboard_backdrop::Background),
    DashboardFlowAnimation(dashboard_flow::Animation),
    DashboardFlowHover(bool),
    DashboardLimitsVisible(bool),
    DashboardLimitsHighlight(bool),
    DashboardLimitsOrder(Option<dashboard_limits::Provider>),
    DashboardLimitsRestartCollector,
    DashboardRibbon(dashboard_ribbon::RibbonGrouping),
    DashboardWindowTrendControls(dashboard_trends::BenchmarkControls),
    DashboardWindowTrends(dashboard_trends::Query),
    ObserveDashboardWindow(dashboard_window::ViewportObservation),
    NavigateFromDashboardWindow(dashboard::Destination),
    Overview(Period),
    ModelTrends(Period, Option<dashboard_trends::ExtendedRange>),
    Activity,
    Projects(ProjectRange),
    SearchSessions(String),
    InspectSessionActivity,
    OpenSession(String),
    Export(export::BenchmarkRequest),
    Hide,
    Refresh,
    Quit,
}

struct Options {
    config: Config,
    benchmark: bool,
    claude_statusline: bool,
    claude_history_profile: Option<String>,
    tray_start: bool,
    hub: Option<HubSettings>,
    isolated_profile: bool,
    scanner_override: Option<PathBuf>,
}

fn path_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn options() -> io::Result<Options> {
    let mut args = env::args_os().skip(1);
    let mut scanner = None;
    let mut profile = None;
    let mut benchmark = false;
    let mut claude_statusline = false;
    let mut claude_history_profile = None;
    let mut start_in_tray = false;
    let mut enable_hub = false;
    let mut share_session_titles = false;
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
            Some("--profile") => {
                let folder = args
                    .next()
                    .filter(|path| !path.is_empty() && !path.as_encoded_bytes().starts_with(b"-"))
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "--profile needs a folder path")
                    })?;
                profile = Some(std::path::absolute(folder)?);
            }
            Some("--benchmark") => benchmark = true,
            Some("--claude-statusline") => claude_statusline = true,
            Some("--claude-history-profile") => {
                claude_history_profile = Some(args.next()
                    .and_then(|name| name.into_string().ok())
                    .filter(|name| codex_limits::history::valid_slot(name))
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Use an account profile label with 1–32 letters, digits, hyphens, or underscores."))?);
            }
            Some("--start-in-tray") => start_in_tray = true,
            Some("--hub") => enable_hub = true,
            Some("--hub-session-titles") => share_session_titles = true,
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
    if claude_history_profile.is_some() && !claude_statusline {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--claude-history-profile requires --claude-statusline",
        ));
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
    let scanner_override = scanner.map(std::path::absolute).transpose()?;
    let scanner = match &scanner_override {
        Some(path) => path.clone(),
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
    let scanner_config = env::var("TOKSCALE_CONFIG_DIR")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let cache_override = profile
        .as_ref()
        .map(|root| root.join("tokscale"))
        .or_else(|| scanner_config.clone().filter(|_| benchmark));
    let cache = std::path::absolute(
        cache_override.unwrap_or_else(|| app_data.join(r"TokenMonitorRust\tokscale")),
    )?;
    let codex_home =
        std::path::absolute(path_env("CODEX_HOME").unwrap_or_else(|| home.join(".codex")))?;
    let claude_home =
        std::path::absolute(path_env("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")))?;
    let scanner_home = env::var("HOME")
        .ok()
        .map(|path| PathBuf::from(path.trim()))
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.clone());
    let cursor_cache = std::path::absolute(
        scanner_config
            .clone()
            .unwrap_or_else(|| scanner_home.join(".config/tokscale"))
            .join("cursor-cache"),
    )?;
    let provider_cache = std::path::absolute(scanner_config.unwrap_or_else(|| {
        if benchmark {
            path_env("APPDATA")
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("tokscale")
        } else {
            Config::default_tokscale_config(&home)
        }
    }))?;
    let antigravity_cache = provider_cache.join("antigravity-cache/sessions");
    let amp_exports = provider_cache.join("amp-cache/threads");
    if share_session_titles && !enable_hub {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--hub-session-titles requires --hub",
        ));
    }
    let hub = if enable_hub {
        let secret = env::var(hub::SECRET_ENV).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Set {} to enable the Hub.", hub::SECRET_ENV),
            )
        })?;
        Some(
            HubSettings::new(hub_address.as_deref().unwrap_or(hub::DEFAULT_BIND), secret)?
                .with_session_titles(share_session_titles),
        )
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
            scanner_home,
            codex_home,
            claude_home,
            cursor_cache,
            cursor_error: None,
            antigravity_cache,
            antigravity_cache_ready: false,
            amp_exports,
            amp_mirror: Default::default(),
            catpaw: false,
            scan_wsl: false,
            wsl_sources: Default::default(),
            extra_roots: BTreeMap::new(),
            cadence: Default::default(),
            trend_interval: std::time::Duration::from_secs(
                crate::collection::DEFAULT_TREND_MINUTES * 60,
            ),
            preserve_deleted: true,
        },
        benchmark,
        claude_statusline,
        claude_history_profile,
        tray_start: (!benchmark && profile.is_none()) || start_in_tray,
        hub,
        isolated_profile: profile.is_some(),
        scanner_override,
    })
}

pub fn run() -> eframe::Result {
    let mut options = options().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    if options.claude_statusline {
        return codex_limits::claude::record(
            &options.config.claude_home,
            options.claude_history_profile,
            io::stdin().lock(),
            io::stdout().lock(),
        )
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)));
    }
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
    let launches = launch::Signal::open(&state_dir);
    // Keep a single scan and archive writer for this app profile until quit.
    match instance.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => {
            if let Some(running) = launches {
                running.notify();
            }
            return Ok(());
        }
        Err(error) => return Err(eframe::Error::AppCreation(Box::new(error))),
    }
    options.config.cursor_error = collection_settings::configure_cursor(&options.config)
        .err()
        .map(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                "Cursor collection found more than one export folder."
            } else {
                "The scanner settings could not be saved for the Cursor export folder."
            }
        });
    options.config.antigravity_cache_ready =
        collection_settings::configure_antigravity(&options.config).is_ok();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_transparent(true)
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
        Box::new(move |cc| {
            Ok(Box::new(TrayApp::new(
                cc.egui_ctx.clone(),
                options,
                launches,
            )?))
        }),
    )
}

/// The app icon at any size, like [`icon_pixels`].
fn paint_app_icon(painter: &egui::Painter, rect: egui::Rect) {
    let unit = rect.width() / 26.0;
    let green = egui::Color32::from_rgb(132, 227, 175);
    painter.rect_filled(rect, 5.0 * unit, egui::Color32::from_rgb(27, 35, 40));
    for (left, top) in [(5.0, 14.0), (11.0, 10.0), (17.0, 5.0)] {
        let min = rect.min + egui::vec2(left, top) * unit;
        let size = egui::vec2(4.0, 21.0 - top) * unit;
        painter.rect_filled(egui::Rect::from_min_size(min, size), unit, green);
    }
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
}

/// Saves the next frame of the main window as a PNG. It reads the app's own frame, so
/// the window needs neither focus nor a place on the active desktop.
fn capture(ctx: &Context, path: PathBuf) {
    let save = egui::ScreenshotCallback::new(move |frame| {
        let size = [frame.width() as u32, frame.height() as u32];
        let color = image::ExtendedColorType::Rgba8;
        let saved = image::save_buffer(&path, frame.as_raw(), size[0], size[1], color);
        emit_benchmark(BenchmarkEvent::Captured {
            size: saved.is_ok().then_some(size),
        });
    });
    let root = egui::ViewportId::ROOT;
    ctx.send_viewport_cmd_to(root, egui::ViewportCommand::Screenshot(save));
    ctx.request_repaint_of(root);
}

fn listen_for_benchmark(sender: Sender<Action>, ctx: Context) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let action = match line.as_str() {
                "show" => Action::Show,
                "settings" => Action::Settings,
                "settings-general" => Action::SettingsGeneral,
                "settings-plugins" => Action::SettingsSection(settings::Section::Plugins),
                "settings-sync" => Action::SettingsSection(settings::Section::Sync),
                "sync-local" => Action::SyncMethod(sync_settings::Method::Local, None),
                "sync-client" => Action::SyncMethod(sync_settings::Method::Client, None),
                // Hosts on this PC only, so a test can't open a network port.
                line if line.starts_with("sync-host ") => {
                    let Ok(port) = line["sync-host ".len()..].parse() else {
                        continue;
                    };
                    Action::SyncMethod(sync_settings::Method::Host, Some(port))
                }
                "settings-tray" => Action::SettingsTray,
                "settings-window" => Action::SettingsWindow(settings::WindowSection::Main),
                "settings-edge-dock" => Action::SettingsWindow(settings::WindowSection::EdgeDock),
                "settings-bubble" => Action::SettingsWindow(settings::WindowSection::Bubble),
                "settings-main" => Action::SettingsSection(settings::Section::Main),
                "settings-status" => Action::SettingsStatus,
                "settings-import" => Action::SettingsSection(settings::Section::Import),
                "settings-appearance" => Action::SettingsSection(settings::Section::Appearance),
                "settings-appearance-colors" => Action::SettingsColors(false),
                "settings-appearance-vendors" => Action::SettingsColors(true),
                "settings-collection" => Action::SettingsSection(settings::Section::Collection),
                "full-scan" => Action::CollectionChange(collection_settings::Change::FullScan),
                "clear-archive" => {
                    Action::CollectionChange(collection_settings::Change::ClearArchive)
                }
                "settings-limits" => Action::SettingsSection(settings::Section::Limits),
                "settings-subscriptions" => {
                    Action::SettingsSection(settings::Section::Subscriptions)
                }
                "support-report" => Action::SupportReport,
                "sessions" => Action::Sessions,
                "inspect-session-activity" => Action::InspectSessionActivity,
                "tools" => Action::Tools,
                "models" => Action::Models,
                "codex-limits" => Action::CodexLimits,
                "confirm-codex-profile" => {
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Confirm)
                }
                "cancel-codex-profile" => {
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Cancel)
                }
                "claude-limits" => Action::ClaudeLimits,
                "provider-status" => Action::ProviderStatus,
                "provider-status-check" => Action::CheckProviderStatus,
                "discord-on" => Action::DiscordSharing(true),
                "discord-off" => Action::DiscordSharing(false),
                "plugins" => Action::Plugins,
                line if line.starts_with("language ") => {
                    let Some(choice) = Language::choice(&line["language ".len()..]) else {
                        continue;
                    };
                    Action::Language(choice)
                }
                line if line.starts_with("plugin-") => {
                    let Some(command) = desktop_plugins::Command::parse(line) else {
                        continue;
                    };
                    Action::PluginCommand(command)
                }
                "subscriptions" => Action::Subscriptions(None, None),
                "top-ups" => Action::TopUps(None, None),
                "overview" => Action::Dashboard(None),
                line if line.starts_with("overview ") => {
                    let Ok(period) = serde_json::from_str(&line["overview ".len()..]) else {
                        continue;
                    };
                    Action::Overview(period)
                }
                "dashboard" => Action::Dashboard(Some(Period::Last30)),
                "dashboard-window" => Action::OpenDashboardWindow,
                "dashboard-window-close" => Action::CloseDashboardWindow,
                "dashboard-window-velocity-on" => Action::DashboardVelocity(true),
                "dashboard-window-velocity-off" => Action::DashboardVelocity(false),
                line if line.starts_with("dashboard-display-mode ") => {
                    let Ok(mode) = serde_json::from_str(&line["dashboard-display-mode ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardDisplayMode(mode)
                }
                line if line.starts_with("dashboard-background ") => {
                    let Ok(background) =
                        serde_json::from_str(&line["dashboard-background ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardBackground(background)
                }
                "dashboard-flow-synchronized" => {
                    Action::DashboardFlowAnimation(dashboard_flow::Animation::Sync)
                }
                "dashboard-flow-staggered" => {
                    Action::DashboardFlowAnimation(dashboard_flow::Animation::Stagger)
                }
                "dashboard-flow-details-on" => Action::DashboardFlowHover(true),
                "dashboard-flow-details-off" => Action::DashboardFlowHover(false),
                "dashboard-settings-open" => {
                    Action::DashboardWindowSettings(Some(dashboard_window::SettingsPage::Main))
                }
                "dashboard-settings-provider-order" => Action::DashboardWindowSettings(Some(
                    dashboard_window::SettingsPage::ProviderOrder,
                )),
                "dashboard-settings-close" => Action::DashboardWindowSettings(None),
                "dashboard-window-ribbon-tools" => {
                    Action::DashboardRibbon(dashboard_ribbon::RibbonGrouping::Tools)
                }
                "dashboard-window-ribbon-tokens" => {
                    Action::DashboardRibbon(dashboard_ribbon::RibbonGrouping::Tokens)
                }
                "dashboard-window-minimize" => Action::MinimizeDashboardWindow,
                "dashboard-window-limits-show" => Action::DashboardLimitsVisible(true),
                "dashboard-window-limits-hide" => Action::DashboardLimitsVisible(false),
                "dashboard-window-limits-highlight" => Action::DashboardLimitsHighlight(true),
                "dashboard-window-limits-normal" => Action::DashboardLimitsHighlight(false),
                "dashboard-window-limits-order-codex" => {
                    Action::DashboardLimitsOrder(Some(dashboard_limits::Provider::Codex))
                }
                "dashboard-window-limits-order-claude" => {
                    Action::DashboardLimitsOrder(Some(dashboard_limits::Provider::Claude))
                }
                "dashboard-window-limits-order-auto" => Action::DashboardLimitsOrder(None),
                "dashboard-window-limits-restart-collector" => {
                    Action::DashboardLimitsRestartCollector
                }
                "dashboard-window-follow-main" => Action::DashboardFollowMain(true),
                "dashboard-window-independent-ranges" => Action::DashboardFollowMain(false),
                line if line.starts_with("dashboard-window-toggle-range ") => {
                    let Ok(period) =
                        serde_json::from_str(&line["dashboard-window-toggle-range ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardToggleRange(period)
                }
                line if line.starts_with("dashboard-main-ranges-fixture ") => {
                    let Ok(fixture) =
                        serde_json::from_str(&line["dashboard-main-ranges-fixture ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardMainRangesFixture(fixture)
                }
                "dashboard-window-day" => Action::DashboardWindowRange(Period::Today),
                line if line.starts_with("dashboard-device ") => {
                    let Ok(index) = line["dashboard-device ".len()..].parse() else {
                        continue;
                    };
                    Action::DashboardDevice(index)
                }
                line if line.starts_with("dashboard-window-range ") => {
                    let Ok(period) = serde_json::from_str(&line["dashboard-window-range ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardWindowRange(period)
                }
                "dashboard-window-subscriptions" => {
                    Action::DashboardWindowTab(dashboard_window::Pane::Subscriptions)
                }
                "dashboard-window-overview" => {
                    Action::DashboardWindowTab(dashboard_window::Pane::Overview)
                }
                "dashboard-stage-flow" => {
                    Action::DashboardActivityStage(activity_stage::Stage::Flow)
                }
                "dashboard-stage-2d" => {
                    Action::DashboardActivityStage(activity_stage::Stage::Activity2d)
                }
                "dashboard-stage-3d" => {
                    Action::DashboardActivityStage(activity_stage::Stage::Activity3d)
                }
                command if command.starts_with("dashboard-skyline-") => {
                    use activity_stage::skyline::Control;
                    Action::DashboardSkyline(match &command["dashboard-skyline-".len()..] {
                        "heat" => Control::Heat,
                        "tool" => Control::TopTool,
                        "orbit" => Control::Orbit(32.0, 20.0),
                        "pan" => Control::Pan(18.0, 0.0),
                        "zoom" => Control::Zoom(0.15),
                        "reset" => Control::Reset,
                        _ => continue,
                    })
                }
                "dashboard-activity-tokens" => {
                    Action::DashboardActivityMetric(activity_stage::Metric::Tokens)
                }
                "dashboard-activity-cost" => {
                    Action::DashboardActivityMetric(activity_stage::Metric::Cost)
                }
                "dashboard-activity-close-day" => Action::DashboardActivityDay(None),
                command if command.starts_with("dashboard-activity-day ") => {
                    let Some(day) =
                        subscriptions::date(&command["dashboard-activity-day ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardActivityDay(Some(day))
                }
                "dashboard-window-trends" => {
                    Action::DashboardWindowTab(dashboard_window::Pane::Trends)
                }
                "dashboard-calendar-prev" => {
                    Action::DashboardCalendar(billing_calendar::Control::Earlier)
                }
                "dashboard-calendar-next" => {
                    Action::DashboardCalendar(billing_calendar::Control::Later)
                }
                "dashboard-billing-cashflow" => Action::DashboardBillingChart(
                    billing_history::Control::Mode(billing_history::Mode::Cashflow),
                ),
                "dashboard-billing-amortized" => Action::DashboardBillingChart(
                    billing_history::Control::Mode(billing_history::Mode::Amortized),
                ),
                "dashboard-billing-6" => Action::DashboardBillingChart(
                    billing_history::Control::Range(billing_history::Range::Six),
                ),
                "dashboard-billing-12" => Action::DashboardBillingChart(
                    billing_history::Control::Range(billing_history::Range::Twelve),
                ),
                "dashboard-billing-all" => Action::DashboardBillingChart(
                    billing_history::Control::Range(billing_history::Range::All),
                ),
                command if command.starts_with("dashboard-calendar-date ") => {
                    let Some(day) =
                        subscriptions::date(&command["dashboard-calendar-date ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardCalendar(billing_calendar::Control::Pick(day))
                }
                line if line.starts_with("dashboard-window-controls ") => {
                    let Ok(controls) =
                        serde_json::from_str(&line["dashboard-window-controls ".len()..])
                    else {
                        continue;
                    };
                    Action::DashboardWindowTrendControls(controls)
                }
                "dashboard-window-week" => Action::DashboardWindowRange(Period::Week),
                "dashboard-last7" => Action::Dashboard(Some(Period::Last7)),
                "models-last30" => Action::ModelTrends(Period::Last30, None),
                "models-last7" => Action::ModelTrends(Period::Last7, None),
                "models-week" => Action::ModelTrends(Period::Week, None),
                "models-last90" => Action::ModelTrends(
                    Period::Last30,
                    Some(dashboard_trends::ExtendedRange::Last90),
                ),
                "models-last365" => Action::ModelTrends(
                    Period::Last30,
                    Some(dashboard_trends::ExtendedRange::Last365),
                ),
                "models-all" => {
                    Action::ModelTrends(Period::Last30, Some(dashboard_trends::ExtendedRange::All))
                }
                "activity" => Action::Activity,
                "projects-today" => Action::Projects(ProjectRange::Today),
                "projects-last7" => Action::Projects(ProjectRange::Last7),
                "projects-month" => Action::Projects(ProjectRange::Month),
                "projects-last30" => Action::Projects(ProjectRange::Last30),
                "projects-all" => Action::Projects(ProjectRange::AllTime),
                "hide" => Action::Hide,
                "disconnect-hub" => Action::DisconnectHub,
                "hub-projects-today" => Action::HubProjects(crate::hub_client::ProjectRange::Today),
                "hub-projects-month" => Action::HubProjects(crate::hub_client::ProjectRange::Month),
                "hub-projects-all" => Action::HubProjects(crate::hub_client::ProjectRange::AllTime),
                "refresh" => Action::Refresh,
                "quit" => Action::Quit,
                line if line.starts_with("connect-hub ") => {
                    let Some((address, secret)) = line["connect-hub ".len()..].split_once(' ')
                    else {
                        continue;
                    };
                    Action::ConnectHub(address.to_owned(), secret.to_owned())
                }
                line if line.starts_with("saved-hub ") => {
                    let Ok(command) = serde_json::from_str(&line["saved-hub ".len()..]) else {
                        continue;
                    };
                    Action::SavedHub(command)
                }
                line if line.starts_with("remove-hub-device ") => {
                    Action::RemoveHubDevice(line["remove-hub-device ".len()..].to_owned())
                }
                line if line.starts_with("hub-history ") => {
                    let Some((first, through)) = line["hub-history ".len()..].split_once(' ')
                    else {
                        continue;
                    };
                    let (Some(first), Some(through)) = (
                        crate::hub::history::parse_date(first),
                        crate::hub::history::parse_date(through),
                    ) else {
                        continue;
                    };
                    Action::HubHistory(first, through)
                }
                line if line.starts_with("hub-codex-label ") => {
                    let Ok(label) = serde_json::from_str(&line["hub-codex-label ".len()..]) else {
                        continue;
                    };
                    Action::HubCodexLabel(label)
                }
                line if line.starts_with("tool-accounts ") => {
                    let fixture = &line["tool-accounts ".len()..];
                    if fixture.len() > 8 * 1024 {
                        continue;
                    }
                    Action::ToolAccounts(fixture.to_owned())
                }
                line if line.starts_with("hub-tool-label ") => {
                    let Ok((row, label)) = serde_json::from_str(&line["hub-tool-label ".len()..])
                    else {
                        continue;
                    };
                    Action::HubToolLabel(row, label)
                }
                line if line.starts_with("hub-sessions ") => {
                    let Ok(selection) = serde_json::from_str(&line["hub-sessions ".len()..]) else {
                        continue;
                    };
                    Action::HubSessions(selection)
                }
                line if line.starts_with("hub-shared-settings ") => {
                    let Ok(command) = serde_json::from_str(&line["hub-shared-settings ".len()..])
                    else {
                        continue;
                    };
                    Action::HubSharedSettings(command)
                }
                line if line.starts_with("save-codex-proxy ") => {
                    let Ok(saved) = serde_json::from_str(&line["save-codex-proxy ".len()..]) else {
                        continue;
                    };
                    Action::CodexProxy(saved)
                }
                line if line.starts_with("top-ups ") => {
                    let Ok(day) = line["top-ups ".len()..].parse() else {
                        continue;
                    };
                    Action::TopUps(Some(day), None)
                }
                line if line.starts_with("save-top-up ") => {
                    let Some((index, payload)) = line["save-top-up ".len()..].split_once(' ')
                    else {
                        continue;
                    };
                    let Ok(record) = serde_json::from_str(payload) else {
                        continue;
                    };
                    let index = if index == "new" {
                        None
                    } else if let Ok(index) = index.parse() {
                        Some(index)
                    } else {
                        continue;
                    };
                    Action::TopUps(None, Some((index, record)))
                }
                line if line.starts_with("subscriptions ") => {
                    let Ok(day) = line["subscriptions ".len()..].parse() else {
                        continue;
                    };
                    Action::Subscriptions(Some(day), None)
                }
                line if line.starts_with("save-subscription ") => {
                    let Some((index, payload)) = line["save-subscription ".len()..].split_once(' ')
                    else {
                        continue;
                    };
                    let Ok(draft) = serde_json::from_str(payload) else {
                        continue;
                    };
                    let index = if index == "new" {
                        None
                    } else if let Ok(index) = index.parse() {
                        Some(index)
                    } else {
                        continue;
                    };
                    Action::Subscriptions(None, Some((index, draft)))
                }
                line if line.starts_with("register-codex-profile ") => {
                    let Ok(profile) =
                        serde_json::from_str(&line["register-codex-profile ".len()..])
                    else {
                        continue;
                    };
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Register(
                        profile,
                    ))
                }
                line if line.starts_with("check-codex-profile ") => {
                    let Ok(choice) = serde_json::from_str(&line["check-codex-profile ".len()..])
                    else {
                        continue;
                    };
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Check(choice))
                }
                line if line.starts_with("open-session ") => {
                    Action::OpenSession(line["open-session ".len()..].to_owned())
                }
                line if line.starts_with("export ") => {
                    let Ok(request) = serde_json::from_str(&line["export ".len()..]) else {
                        continue;
                    };
                    Action::Export(request)
                }
                line if line.starts_with("capture ") => {
                    capture(&ctx, line["capture ".len()..].into());
                    continue;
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
    /// The size of a saved frame, or nothing when it could not be written.
    Captured {
        size: Option<[u32; 2]>,
    },
    FullScan {
        outcome: FullScan,
    },
    ArchiveCleared {
        cleared: bool,
    },
    SeparateDashboard {
        open: bool,
        minimized: bool,
        native: bool,
    },
    DashboardVelocity {
        visible: bool,
        running_in_hero: usize,
        has_rate: bool,
    },
    DashboardDisplayMode {
        presentation: dashboard_display_mode::Presentation,
    },
    MainWindowBackground {
        presentation: dashboard_backdrop::Presentation,
        alpha: u8,
    },
    DashboardBackground {
        presentation: dashboard_backdrop::Presentation,
        alpha: u8,
    },
    DashboardFlow {
        period: Period,
        evidence: dashboard_flow::Evidence,
    },
    DashboardLimits {
        presentation: dashboard_limits::Presentation,
    },
    DashboardLimitsDemand {
        active: bool,
    },
    DashboardPeriodButtons {
        pane: dashboard_window::Pane,
        order: Vec<Period>,
        active: Period,
        follow_main: bool,
    },
    DashboardStageSelection {
        stage: activity_stage::Stage,
        metric: activity_stage::Metric,
    },
    DashboardActivityGrid {
        presentation: activity_stage::Presentation,
    },
    DashboardHistorySummary {
        summary: dashboard_history_summary::Summary,
    },
    DashboardLowerBand {
        period: Period,
        layout: dashboard::LowerBandLayout,
    },
    DashboardSettingsLayout {
        layout: dashboard_window::SettingsLayout,
    },
    DashboardHeaderLayout {
        pane: dashboard_window::Pane,
        layout: dashboard_window::HeaderLayout,
    },
    DashboardDeviceScope {
        #[serde(flatten)]
        evidence: dashboard_window::DeviceEvidence,
    },
    DashboardAttribution {
        period: Period,
        attribution: dashboard_attribution::Frame,
    },
    DashboardWork {
        period: Period,
        work: dashboard_work::Evidence,
    },
    DashboardSkyline {
        presentation: activity_stage::skyline::Presentation,
    },
    DashboardSkylineMotion {
        sample: activity_stage::skyline::MotionSample,
    },
    DashboardRibbon {
        period: Period,
        grouping: dashboard_ribbon::RibbonGrouping,
        slices: Vec<dashboard_ribbon::RibbonSlice>,
    },
    OverviewMetrics {
        period: Period,
        tokens: Option<u128>,
        messages: Option<u64>,
        active_ms: Option<u64>,
    },
    HubClient {
        status: &'static str,
        today: Option<u64>,
        devices: Option<usize>,
        device_ids: Option<Vec<String>>,
        profile: Option<u64>,
        settings_revisions: Option<[Option<u64>; 3]>,
    },
    HubProfiles {
        selected: Option<u64>,
        active: Option<u64>,
        ids: Vec<u64>,
        status: &'static str,
        error: bool,
    },
    HubHistory {
        from: NaiveDate,
        through: NaiveDate,
        total: Option<crate::hub::history::RangeTotal>,
    },
    HubProjects {
        range: crate::hub_client::ProjectRange,
        result: Option<serde_json::Value>,
    },
    HubSessions {
        range: crate::hub_client::NamedRange,
        status: &'static str,
        count: Option<usize>,
        total: Option<u64>,
        titles: Option<usize>,
        dates: Option<[String; 2]>,
    },
    HubAccountLabel {
        status: &'static str,
    },
    ToolAccountCards {
        cards: Vec<String>,
    },
    DesktopLanguage {
        status: serde_json::Value,
    },
    SupportReport {
        report: String,
    },
    HubSharedSettings {
        kind: crate::hub::shared_settings::Kind,
        status: &'static str,
        document: Option<crate::hub::shared_settings::Document>,
    },
    CodexLimits {
        status: &'static str,
        rows: Vec<String>,
        history_samples: Option<usize>,
    },
    CodexProfile {
        status: &'static str,
        selected: codex_limits::accounts::Choice,
    },
    CodexProxy {
        status: &'static str,
    },
    ClaudeLimits {
        status: &'static str,
        rows: Vec<String>,
        history_samples: Option<usize>,
    },
    ProviderStatus {
        status: serde_json::Value,
    },
    Discord {
        status: &'static str,
    },
    Plugins {
        status: serde_json::Value,
    },
    TopUps {
        accounts: Vec<top_ups::LedgerRow>,
        expenses: [top_ups::Expense; 2],
        error: Option<&'static str>,
    },
    Subscriptions {
        rows: Vec<subscriptions::Row>,
        monthly_usd: Option<f64>,
        error: Option<&'static str>,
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
        order: [&'static str; 3],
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
        show_cost: bool,
        period: Option<Period>,
        tokens: Option<u128>,
        cost: Option<String>,
        label: String,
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
        zoom: u8,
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
    SessionActivity {
        idle: usize,
        running: usize,
        waiting: usize,
        tokens: u128,
        unmeasured: usize,
        unmeasured_running: usize,
        unmeasured_waiting: usize,
    },
    Turns {
        rows: Vec<Turn>,
        groups: Vec<usize>,
        reply_counts: Vec<usize>,
        complete: bool,
    },
    TurnsStopped,
    Dashboard {
        days: usize,
        codex: u128,
        claude: u128,
    },
    DashboardBilling {
        summary: billing::Summary,
    },
    DashboardCalendar {
        presentation: billing_calendar::Presentation,
    },
    DashboardBillingHistory {
        range: billing_history::Range,
        mode: billing_history::Mode,
        months: Vec<billing_history::Month>,
    },
    SeparateTrends {
        presentation: dashboard_trends::Presentation,
    },
    ScopedTrends {
        evidence: dashboard_trends::scoped::Evidence,
    },
    DashboardTrendsToolbar {
        width: f32,
        groups: [[f32; 4]; 5],
    },
    ModelTrends {
        range: Period,
        #[serde(skip_serializing_if = "Option::is_none")]
        extended_days: Option<u64>,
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
        estimates: Vec<(u64, f64, u64)>,
        headline: ProjectHeadline,
    },
    ToolUsage {
        period: Period,
        rows: Vec<tools_usage::BenchmarkRow>,
    },
    ModelUsage {
        period: Period,
        middle: Period,
        tokens: u128,
        rows: usize,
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

    const MIDDLE: [Self; 5] = [
        Self::Month,
        Self::Yesterday,
        Self::Week,
        Self::Last7,
        Self::Last30,
    ];

    fn label(self) -> &'static str {
        Language::English.text(self.title())
    }

    fn title(self) -> Text {
        match self {
            Self::Today => Text::Today,
            Self::Yesterday => Text::Yesterday,
            Self::Month => Text::ThisMonth,
            Self::Last30 => Text::Last30Days,
            Self::AllTime => Text::AllTime,
            Self::Last7 => Text::Last7Days,
            Self::Week => Text::ThisWeek,
        }
    }

    fn session_range(self) -> SessionRange {
        match self {
            Self::Today => SessionRange::Today,
            Self::Yesterday => SessionRange::Yesterday,
            Self::Week => SessionRange::ThisWeek,
            Self::Last7 => SessionRange::Last7Days,
            Self::Month => SessionRange::ThisMonth,
            Self::Last30 => SessionRange::Last30Days,
            Self::AllTime => SessionRange::AllDates,
        }
    }

    fn dates(self, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        self.session_range().bounds(today)
    }

    fn recent_detail_range(self) -> Option<SessionRange> {
        match self {
            Self::Yesterday | Self::Week | Self::Last7 | Self::Last30 => Some(self.session_range()),
            _ => None,
        }
    }
}

fn saved_tokens(history: Option<&History>, date: NaiveDate) -> Option<ByTool<u64>> {
    history?.daily(date).map(|row| row.tokens)
}

#[derive(Clone)]
struct ChartDay {
    date: NaiveDate,
    tokens: Option<ByTool<u64>>,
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

    fn for_period(self, period: Period) -> RangeUsage<'a> {
        match period {
            Period::Today | Period::AllTime => self.range(period, None),
            period => {
                let totals = self.history.and_then(|history| {
                    sum_day_counts(
                        chart_rows(period, self.today, Some(history), self.snapshot)
                            .map(|day| day.tokens),
                    )
                });
                self.range(period, totals)
            }
        }
    }

    fn gated_pricing(
        self,
        report: Option<&'a ModelReport>,
        days: impl IntoIterator<Item = ChartDay>,
        totals: Option<ByTool<u128>>,
        fresh: export::Freshness,
        retained_days: &[NaiveDate],
    ) -> Option<&'a ModelReport> {
        let report = report?;
        let recent = self.recent?;
        (fresh.snapshot
            && fresh.history
            && fresh.recent
            && totals.is_some_and(|totals| report.matches_totals(self.today, totals))
            && days.into_iter().all(|day| {
                !retained_days.contains(&day.date)
                    && match (recent.overview.get(&day.date), day.tokens) {
                        (Some(row), Some(tokens)) => row.tokens == tokens,
                        (None, Some(tokens)) => tokens.iter().all(|&count| count == 0),
                        (_, None) => false,
                    }
            }))
        .then_some(report)
    }

    fn detail_for_period(
        self,
        period: Period,
        fresh: export::Freshness,
        retained_days: &[NaiveDate],
    ) -> RangeUsage<'a> {
        let mut usage = self.for_period(period);
        let Some(range) = period.recent_detail_range() else {
            return usage;
        };
        usage.pricing = self.gated_pricing(
            self.recent.and_then(|recent| recent.range(range)),
            chart_rows(period, self.today, self.history, self.snapshot),
            usage.totals,
            fresh,
            retained_days,
        );
        usage
    }

    fn selected_range(self, period: Period) -> (Vec<ChartDay>, RangeUsage<'a>) {
        let days = self.days(period);
        let range = self.range(period, range_totals(&days));
        (days, range)
    }

    fn range(self, period: Period, daily_totals: Option<ByTool<u128>>) -> RangeUsage<'a> {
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
    totals: Option<ByTool<u128>>,
    pricing: Option<&'a ModelReport>,
}

impl ChartDay {
    fn total(&self) -> Option<u128> {
        self.tokens
            .map(|counts| counts.into_iter().map(u128::from).sum())
    }

    fn label(&self, language: Language) -> String {
        let date = history_date(language, self.date);
        let Some(total) = self.total() else {
            return format!("{date} · {}", language.text(Text::UsageUnavailable));
        };
        let mut label = format!(
            "{date} · {} {}",
            language.count(total),
            language.text(Text::Tokens)
        );
        for (tool, count) in Tool::ALL
            .into_iter()
            .zip(self.tokens.unwrap_or_else(crate::usage::empty_tool_counts))
        {
            if tool.is_core() || count > 0 {
                let _ = write!(label, " · {} {}", tool.name(), language.count(count));
            }
        }
        label
    }
}

fn chart_days(
    period: Period,
    today: NaiveDate,
    history: Option<&History>,
    snapshot: Option<&Snapshot>,
) -> Vec<ChartDay> {
    chart_rows(period, today, history, snapshot).collect()
}

fn chart_rows<'a>(
    period: Period,
    today: NaiveDate,
    history: Option<&'a History>,
    snapshot: Option<&'a Snapshot>,
) -> impl Iterator<Item = ChartDay> + 'a {
    chart_rows_between(period.dates(today), today, history, snapshot)
}

fn chart_rows_between<'a>(
    dates: Option<(NaiveDate, NaiveDate)>,
    today: NaiveDate,
    history: Option<&'a History>,
    snapshot: Option<&'a Snapshot>,
) -> impl Iterator<Item = ChartDay> + 'a {
    dates
        .into_iter()
        .flat_map(|(first, last)| first.iter_days().take_while(move |&day| day <= last))
        .map(move |date| {
            let tokens = if date == today {
                snapshot.filter(|s| s.day == today).map(snapshot_totals)
            } else {
                saved_tokens(history, date)
            };
            ChartDay { date, tokens }
        })
}

fn range_totals(days: &[ChartDay]) -> Option<ByTool<u128>> {
    sum_day_counts(days.iter().map(|day| day.tokens))
}

fn sum_day_counts(mut counts: impl Iterator<Item = Option<ByTool<u64>>>) -> Option<ByTool<u128>> {
    counts.try_fold(
        crate::usage::empty_tool_counts::<u128>(),
        |mut totals, counts| {
            for (total, count) in totals.iter_mut().zip(counts?) {
                *total += u128::from(count);
            }
            Some(totals)
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum Page {
    #[serde(rename = "home")]
    Usage,
    Tools,
    Models,
    Projects,
    Sessions,
    CodexLimits,
    ClaudeLimits,
    ToolLimits,
    ProviderStatus,
    Plugins,
    Subscriptions,
    TopUps,
    Dashboard,
    #[serde(other)]
    Settings,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum DashboardTab {
    #[default]
    Overview,
    Trends,
    Activity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum TrendBreakdown {
    #[default]
    Tool,
    Model,
}

#[derive(Default)]
struct ProjectView {
    range: ProjectRange,
    middle_range: ProjectRange,
    report: Option<Arc<ProjectReport>>,
    search: SearchField,
    reset_scroll: bool,
    matches: Vec<usize>,
    selected: Option<(ProjectRange, Option<String>)>,
    selected_row: Option<usize>,
    pending_project_focus: Option<Option<String>>,
    focused_project: Option<(egui::Id, Option<String>)>,
    breakdown: project_shares::Preference,
    loading: bool,
    dirty: bool,
    error: Option<&'static str>,
}

impl From<ProjectRange> for Period {
    fn from(range: ProjectRange) -> Self {
        match range {
            ProjectRange::Today => Self::Today,
            ProjectRange::Yesterday => Self::Yesterday,
            ProjectRange::Week => Self::Week,
            ProjectRange::Last7 => Self::Last7,
            ProjectRange::Month => Self::Month,
            ProjectRange::Last30 => Self::Last30,
            ProjectRange::AllTime => Self::AllTime,
        }
    }
}

impl From<Period> for ProjectRange {
    fn from(period: Period) -> Self {
        match period {
            Period::Today => Self::Today,
            Period::Yesterday => Self::Yesterday,
            Period::Week => Self::Week,
            Period::Last7 => Self::Last7,
            Period::Month => Self::Month,
            Period::Last30 => Self::Last30,
            Period::AllTime => Self::AllTime,
        }
    }
}

impl ProjectView {
    fn open(state_root: &std::path::Path) -> Self {
        Self {
            breakdown: project_shares::Preference::open(state_root),
            ..Default::default()
        }
    }

    fn show_breakdown(&self, today: NaiveDate) -> bool {
        self.report
            .as_ref()
            .filter(|report| report.day == today && report.range == self.range)
            .and_then(|report| {
                self.selected_index(report)
                    .and_then(|index| report.rows.get(index))
            })
            .is_some_and(|project| project.matches(&self.search.query.to_lowercase()))
    }

    fn date_header(&mut self, ui: &mut Ui, chrome: &mut chrome::Chrome) {
        let mut selected = Period::from(self.range);
        let remembered = Period::from(self.middle_range);
        let middle = usage_middle(selected, remembered);
        let width = usage_dates_width(ui, middle);
        let scope = ui.scope_id().with("projects-date-controls");
        chrome.projects_header(ui, width, |ui| {
            ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
                usage_dates(ui, &mut selected, remembered);
            });
        });
        self.range = selected.into();
        if Period::MIDDLE.contains(&selected) {
            self.middle_range = self.range;
        }
    }

    fn search_controls(&mut self, ui: &mut Ui) -> bool {
        let scope = ui.scope_id().with("projects-search-controls");
        ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
            let (button, toggle_changed) = ui
                .horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.search.button(ui, "Search projects")
                    })
                    .inner
                })
                .inner;
            self.search
                .input(ui, button, "Search projects", "project-search-input")
                || toggle_changed
        })
        .inner
    }

    fn load(&mut self) {
        self.loading = true;
        self.error = None;
    }

    fn update(&mut self, result: Result<Box<ProjectReport>, &'static str>) {
        self.loading = false;
        self.error = result
            .map(|report| {
                self.report = Some(Arc::from(report));
                self.dirty = true;
            })
            .err();
    }

    fn selected_index(&self, report: &ProjectReport) -> Option<usize> {
        self.selected
            .as_ref()
            .filter(|(range, _)| *range == report.range)
            .and_then(|(_, key)| {
                self.selected_row
                    .filter(|&index| {
                        report
                            .rows
                            .get(index)
                            .is_some_and(|project| &project.key == key)
                    })
                    .or_else(|| report.rows.iter().position(|project| &project.key == key))
            })
    }

    fn cost_text(
        project: &crate::projects::Project,
        currency: currency::Display,
        language: Language,
    ) -> String {
        let tokens = project.tokens.total();
        let unpriced = project.cost.unpriced;
        let mut text = currency.localized_cost(
            language,
            project.cost.usd,
            u128::from(tokens),
            u128::from(unpriced),
        );
        if unpriced > 0 && unpriced < tokens {
            text.push_str(" (partial)");
        }
        text
    }

    fn results_ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        aliases: &Aliases,
        currency: currency::Display,
    ) -> Option<&ProjectReport> {
        if let Some(error) = self.error {
            ui.label(error);
        } else if self.loading {
            ui.label("Reading project usage…");
        }
        let palette = Palette::workspace(ui);
        if let Some(report) = self
            .report
            .as_ref()
            .filter(|report| report.range == self.range && report.day == today)
        {
            if self.error.is_some() {
                ui.label(RichText::new("Showing the last project results.").color(muted(ui)));
            }
            let headline = report.headline;
            let language = desktop_locale::language(ui);
            token_total(ui, headline.tokens, palette.text, palette.secondary);
            let cost = headline.cost_usd.map_or_else(
                || language.text(Text::CostUnavailable).to_owned(),
                |usd| {
                    currency.localized_cost(
                        language,
                        usd,
                        headline.tokens,
                        headline.unpriced_tokens,
                    )
                },
            );
            let usd = headline.cost_usd.unwrap_or_default();
            show_cost_metric(ui, (&cost, usd, headline.unpriced_tokens, currency));
        }
        let changed = self.search_controls(ui);
        self.reset_scroll |= changed;
        let report = self
            .report
            .as_ref()
            .filter(|report| report.range == self.range && report.day == today)?;
        let language = desktop_locale::language(ui);
        let selected_index = self.selected_index(report);
        self.selected_row = selected_index;
        if self.reset_scroll || self.dirty {
            let query = self.search.query.to_lowercase();
            self.matches = report
                .rows
                .iter()
                .enumerate()
                .filter_map(|(i, project)| project.matches(&query).then_some(i))
                .collect();
            if self
                .selected
                .as_ref()
                .is_some_and(|(range, _)| *range == self.range)
                && selected_index.is_none_or(|index| !self.matches.contains(&index))
            {
                self.selected = None;
                ui.ctx().request_repaint();
            }
        }
        if report.rows.is_empty() {
            ui.label("No project usage in this date range.");
        } else if self.matches.is_empty() {
            ui.label("No matching projects.");
        } else if !self.search.query.trim().is_empty() {
            ui.small(format!(
                "{} of {} project groups",
                format_tokens(self.matches.len()),
                format_tokens(report.rows.len())
            ));
        }
        let scroll_salt = "project-results";
        let mut list = egui::ScrollArea::vertical()
            .id_salt(scroll_salt)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            self.pending_project_focus = None;
            list = list.vertical_scroll_offset(0.0);
        } else if self.dirty
            && let Some((id, key)) = &self.focused_project
            && ui.memory(|memory| memory.has_focus(*id))
        {
            self.pending_project_focus = Some(key.clone());
        }
        let height = project_rows::row_height(ui);
        let step = height + ui.spacing().item_spacing.y;
        let detail_step = project_rows::detail_step(ui);
        let peak = report
            .rows
            .first()
            .map_or(1, |project| project.tokens.total().max(1));
        let mode = self.breakdown.mode;
        let expanded = selected_index
            .filter(|_| self.selected.is_some())
            .and_then(|index| {
                let position = self.matches.binary_search(&index).ok()?;
                let project = &report.rows[index];
                Some((position, project, mode.shares(project, aliases, palette)))
            });
        let viewport = project_rows::Viewport::new(
            step,
            detail_step,
            self.matches.len(),
            expanded
                .as_ref()
                .map(|(position, _, shares)| (*position, shares.len().max(1))),
        );
        if let Some(key) = &self.pending_project_focus {
            if let Some(position) = self
                .matches
                .iter()
                .position(|&index| &report.rows[index].key == key)
            {
                if let Some(offset) =
                    scroll_offset_for_row(ui, scroll_salt, viewport.row_top(position), height)
                {
                    list = list.vertical_scroll_offset(offset);
                }
            } else {
                self.pending_project_focus = None;
            }
        }
        list.show_viewport(ui, |ui, visible| {
            ui.set_height(viewport.height());
            let origin = ui.max_rect().min;
            let width = ui.available_width();
            let scope = ui.scope_id();
            let visible_y = visible.top()..visible.bottom();
            let row_rect = |position| {
                egui::Rect::from_min_size(
                    origin + egui::vec2(0.0, viewport.row_top(position)),
                    egui::vec2(width, height),
                )
            };
            let summaries = viewport.visible_rows(visible_y.clone());
            let row_in_view =
                |position| visible_y.contains(&(viewport.row_top(position) + height * 0.5));

            let mut focus_after_layout = None;
            let mut draw_summaries = |ui: &mut Ui, positions: std::ops::Range<usize>| {
                for position in positions {
                    let index = self.matches[position];
                    let project = &report.rows[index];
                    let selected = expanded
                        .as_ref()
                        .is_some_and(|(open, _, _)| *open == position);
                    let path = project.key.as_deref().filter(|key| *key != project.name);
                    let parent = path
                        .map(std::path::Path::new)
                        .and_then(std::path::Path::parent)
                        .and_then(std::path::Path::file_name)
                        .map(|name| name.to_string_lossy());
                    let title = parent.map_or_else(
                        || std::borrow::Cow::Borrowed(project.name.as_str()),
                        |parent| std::borrow::Cow::Owned(format!("{} · {parent}", project.name)),
                    );
                    let estimate = Self::cost_text(project, currency, language);
                    let generated;
                    let shares = if let Some((open, _, shares)) = &expanded
                        && *open == position
                    {
                        shares
                    } else {
                        generated = mode.shares(project, aliases, palette);
                        &generated
                    };
                    let rect = row_rect(position);
                    let mut row_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .scope_id(scope.with(("project", &project.key)))
                            .max_rect(rect),
                    );
                    row_ui.set_clip_rect(ui.clip_rect().intersect(rect));
                    let row = project_rows::show(
                        &mut row_ui,
                        project,
                        &title,
                        &estimate,
                        selected,
                        peak,
                        shares,
                    );
                    if row.clicked() {
                        row.request_focus();
                        self.selected = (!selected).then(|| (self.range, project.key.clone()));
                        self.selected_row = (!selected).then_some(index);
                        if expanded
                            .as_ref()
                            .is_some_and(|(open, _, _)| *open < position)
                        {
                            focus_after_layout = Some(project.key.clone());
                        }
                        ui.ctx().request_repaint();
                    }
                    if self.pending_project_focus.as_ref() == Some(&project.key)
                        && row_in_view(position)
                    {
                        row.request_focus();
                        self.pending_project_focus = None;
                    }
                    if row.has_focus() {
                        if self
                            .focused_project
                            .as_ref()
                            .is_none_or(|(id, _)| *id != row.id)
                        {
                            self.focused_project = Some((row.id, project.key.clone()));
                        }
                        let (down, up) = ui.input_mut(|input| {
                            use egui::{Key, Modifiers};
                            (
                                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                            )
                        });
                        if down || up {
                            ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                        }
                        if down != up
                            && let Some(destination) =
                                position.checked_add_signed(if down { 1 } else { -1 })
                            && let Some(&destination_index) = self.matches.get(destination)
                        {
                            self.pending_project_focus =
                                Some(report.rows[destination_index].key.clone());
                            ui.ctx().request_repaint();
                        }
                    }
                    row.on_hover_text(path.unwrap_or(&project.name));
                }
            };
            let split = expanded.as_ref().map_or(summaries.end, |(position, _, _)| {
                (position + 1).clamp(summaries.start, summaries.end)
            });
            draw_summaries(ui, summaries.start..split);

            if let Some((position, project, shares)) = &expanded {
                for index in viewport.visible_details(visible_y.clone()) {
                    let share = shares.get(index);
                    let rect = egui::Rect::from_min_size(
                        origin + egui::vec2(0.0, viewport.detail_row_top(*position, index)),
                        egui::vec2(width, detail_step),
                    );
                    let mut detail = ui.new_child(
                        egui::UiBuilder::new()
                            .scope_id(scope.with((
                                "project-share",
                                &project.key,
                                mode,
                                share.map(|s| s.source),
                            )))
                            .max_rect(rect),
                    );
                    detail.set_clip_rect(ui.clip_rect().intersect(rect));
                    if let Some(share) = share {
                        project_rows::show_share(&mut detail, share, project.tokens.total());
                    } else {
                        detail.small("No usage breakdown available");
                    }
                }
            }
            if let Some((position, _, _)) = &expanded {
                project_rows::draw_rule(
                    ui,
                    egui::Rangef::new(origin.x, origin.x + width),
                    origin.y + viewport.detail_bottom(*position),
                );
            }
            draw_summaries(ui, split..summaries.end);
            if focus_after_layout.is_some() {
                self.pending_project_focus = focus_after_layout;
            }
        });
        std::mem::take(&mut self.dirty).then_some(report)
    }
}

fn scroll_offset_for_row(ui: &Ui, salt: &str, top: f32, height: f32) -> Option<f32> {
    let id = ui.make_persistent_id(egui::IdSalt::new(salt));
    let offset =
        egui::scroll_area::State::load(ui.ctx(), id).map_or(0.0, |state| state.clamped_offset().y);
    let room = (ui.available_height() - height).max(0.0);
    let visible = offset.clamp((top - room).max(0.0), top);
    (visible != offset).then_some(visible)
}

#[derive(Default)]
struct SessionView {
    index: Option<SessionIndex>,
    search: SearchField,
    tool: Option<Tool>,
    range: SessionRange,
    matches: Vec<usize>,
    selected: Option<usize>,
    by_tokens: bool,
    period: Option<(NaiveDate, SessionRange, SessionPeriod)>,
    max_tokens: u64,
    filtered_day: Option<NaiveDate>,
    loading: bool,
    error: Option<&'static str>,
    focus_details: bool,
    focus_result: Option<(Tool, String)>,
    focused_result: Option<(egui::Id, Tool, String)>,
    report_activity: bool,
    claude_processes: BTreeMap<String, ClaudeProcessSession>,
    claude_positions: BTreeMap<String, usize>,
    presented_count: Option<usize>,
    pending_layout: Vec<(usize, String)>,
    selected_claude_process: Option<String>,
    reset_scroll: bool,
    select_first: bool,
    home_target: Option<(Tool, String)>,
    home_target_missing: bool,
    prompts: sessions::PromptRows,
    prompts_by_tokens: bool,
    turn_source: Option<Transcript>,
    turn_revision: u64,
    turns: Option<Result<Turns, &'static str>>,
}

impl SessionView {
    fn update(&mut self, result: Result<SessionIndex, &'static str>) {
        self.loading = false;
        self.error = result
            .map(|index| {
                self.selected = self.selected.and_then(|position| {
                    let session = &self.index.as_ref()?.rows.get(position)?.session;
                    index.rows.iter().position(|row| {
                        row.session.tool == session.tool && row.session.id == session.id
                    })
                });
                if let Some((tool, id)) = self.home_target.take() {
                    self.selected = index
                        .rows
                        .iter()
                        .position(|row| row.session.tool == tool && row.session.id == id);
                    self.home_target_missing = self.selected.is_none();
                    self.focus_details = self.selected.is_some();
                    self.search.focus = self.selected.is_none();
                    self.prompts.open_on_load = self.selected.is_some();
                }
                self.index = Some(index);
                self.match_claude_processes();
                self.filtered_day = None;
                self.period = None;
            })
            .err();
    }

    fn open_from_home(&mut self, target: Option<(Tool, String)>) {
        self.selected = None;
        self.selected_claude_process = None;
        self.pending_layout.clear();
        self.search.query.clear();
        self.search.open = false;
        self.search.focus = false;
        self.tool = None;
        self.range = SessionRange::AllDates;
        self.filtered_day = None;
        self.reset_scroll = true;
        self.select_first = false;
        self.focus_result = None;
        self.focused_result = None;
        self.prompts = sessions::PromptRows::default();
        self.turns = None;
        self.home_target = target;
        self.home_target_missing = false;
    }

    fn reset(&mut self) {
        self.home_target = None;
        self.home_target_missing = false;
        self.index = None;
        self.claude_processes.clear();
        self.claude_positions.clear();
        self.presented_count = None;
        self.pending_layout.clear();
        self.matches.clear();
        self.selected = None;
        self.selected_claude_process = None;
        self.filtered_day = None;
        self.period = None;
        self.error = None;
        self.focus_result = None;
        self.focused_result = None;
        self.prompts = sessions::PromptRows::default();
        self.turns = None;
    }

    fn load(&mut self) {
        self.loading = true;
        self.error = None;
    }

    fn watch_turns(&mut self, collector: &Collector, active: bool) {
        let source = if active {
            self.selected
                .and_then(|position| self.index.as_ref()?.rows.get(position)?.transcript.clone())
                .or_else(|| {
                    self.live_claude_detail(Utc::now().timestamp_millis())?
                        .source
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
            self.prompts.invalidate();
        }
    }
}

struct TrayApp {
    tray: tray::Surface,
    edge_dock: edge_dock::Dock,
    bubble: bubble::Bubble,
    popover: popover::Popover,
    /// The main window closed without a tray icon while the Dashboard was open.
    quit_after_dashboard: bool,
    shortcuts: shortcuts::Settings,
    startup: startup::Settings,
    quota: Option<Observation>,
    quota_enabled: bool,
    limit_settings: limit_settings::Settings,
    codex_limits: codex_limits::Limits,
    claude_limits: codex_limits::Limits,
    tool_limits: tool_limits::Limits,
    provider_status: crate::desktop_status::Status,
    discord: crate::discord_presence::Presence,
    plugins: desktop_plugins::Plugins,
    language: desktop_locale::Settings,
    import: desktop_import::Wizard,
    import_scanner: Option<PathBuf>,
    report_plugins_after_draw: bool,
    collector: Collector,
    hub: Option<Hub>,
    android_sync: Option<android_sync::AndroidSync>,
    hub_receiver: hub_receiver::Receiver,
    home_settings: home::Settings,
    appearance: appearance::Settings,
    model_settings: model_settings::Settings,
    currency: currency::Settings,
    collection_settings: collection_settings::Settings,
    export: export::Settings,
    live_rate: live_rate::Tracker,
    live_rate_enabled: bool,
    reported_rate: Option<(bool, f64, f64)>,
    settings: settings::Navigation,
    advanced_settings: advanced_settings::Settings,
    release_check: release_check::Settings,
    support_report: support_report::Panel,
    workspace_views: workspace_views::Settings,
    billing: Arc<std::sync::Mutex<billing::Billing>>,
    page: Page,
    session_view: SessionView,
    dashboard_tab: DashboardTab,
    dashboard_overview_period: Period,
    overview: dashboard::Overview,
    dashboard_window: dashboard_window::Window,
    chrome: chrome::Chrome,
    trends: dashboard_trends::View,
    model_trends: Option<Arc<ModelTrends>>,
    model_trends_error: Option<&'static str>,
    activity_view: ActivityView,
    project_view: ProjectView,
    detail_view: Option<DetailView>,
    detail_revision: u64,
    hub_observed_at: Option<DateTime<Utc>>,
    hub_stale: bool,
    collection_error: Option<&'static str>,
    hub_usage_version: u64,
    hub_session_days: Option<(NaiveDate, Result<Vec<SessionDay>, SessionDayError>)>,
    hub_title_owner: Option<Arc<str>>,
    hub_title_epoch: u64,
    hub_title_names: Option<crate::transcripts::SharedCodexTitles>,
    actions: Receiver<Action>,
    snapshot: Option<Snapshot>,
    live_models: Option<Box<ModelReport>>,
    snapshot_saved: bool,
    history: Option<History>,
    history_error: Option<&'static str>,
    collection_notice: Option<String>,
    history_reconciled: bool,
    retained_history_days: Vec<NaiveDate>,
    recent_reconciled: bool,
    lifetime_reconciled: bool,
    lifetime: Option<ModelReport>,
    lifetime_today: Option<ModelReport>,
    lifetime_overview: Option<Box<crate::usage::LifetimeOverview>>,
    lifetime_error: Option<&'static str>,
    recent_models: Option<RecentModelReports>,
    recent_models_error: Option<&'static str>,
    refreshing_prices: bool,
    price_message: Option<&'static str>,
    period: Period,
    message: Option<&'static str>,
    home_sessions: Arc<[HomeSession]>,
    model_query: String,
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
    reported_appearance: Option<(bool, TextSize, u8, ToolRows, u128)>,
}

impl TrayApp {
    fn new(
        ctx: Context,
        options: Options,
        launches: Option<launch::Signal>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (sender, actions) = mpsc::channel();
        if let Some(launches) = launches {
            let (sender, ctx) = (sender.clone(), ctx.clone());
            thread::spawn(move || {
                while launches.wait() {
                    dispatch(&sender, &ctx, Action::Reveal);
                }
            });
        }
        let state_root = options.config.state_root();
        let advanced_settings =
            advanced_settings::Settings::new(options.config.scanner.clone(), state_root.clone());
        let appearance = appearance::Settings::open(&state_root, &ctx);
        let chrome = chrome::Chrome::open(&state_root, &ctx);
        let tray = tray::Surface::new(&ctx, &sender, &state_root)?;
        tray.sync_window_mode(chrome.window_mode());
        // Without a tray icon the window has to open, or nothing could.
        let presence = tray.presence();
        let tray_start = presence.show_icon && (options.tray_start || presence.tray_only);
        let edge_dock = edge_dock::Dock::open(&state_root, sender.clone(), options.benchmark);
        tray.sync_dock(&edge_dock);
        let bubble = bubble::Bubble::open(&state_root, sender.clone(), options.benchmark);
        let shortcuts =
            shortcuts::Settings::open(&state_root, sender.clone(), ctx.clone(), options.benchmark);
        let startup = startup::Settings::new(options.benchmark, options.isolated_profile);
        if options.benchmark {
            listen_for_benchmark(sender.clone(), ctx.clone());
        }
        let wake = ctx.clone();
        let home_settings = home::Settings::open(&state_root);
        let model_settings = model_settings::Settings::open(&state_root, &options.config.cache);
        let currency = currency::Settings::open(&state_root);
        let export = export::Settings::new(&state_root);
        let limit_settings = limit_settings::Settings::open(&state_root);
        let limits = limit_settings.saved();
        limit_settings::share(&ctx, limits);
        let codex_limits = codex_limits::Limits::new(
            codex_limits::Source::Codex,
            options.config.codex_home.clone(),
            options.config.state_root().join("codex-quota-history.json"),
            limits,
        );
        let claude_limits = codex_limits::Limits::new(
            codex_limits::Source::Claude,
            options.config.claude_home.clone(),
            options
                .config
                .state_root()
                .join("claude-quota-history.json"),
            limits,
        );
        let claude_home = options.config.claude_home.clone();
        let collection_settings = collection_settings::Settings::open(options.config);
        let default_range = home_settings.default_range();
        let (android_sync, hub) = if let Some(settings) = options.hub {
            (None, Some(Hub::start(settings.in_profile(&state_root))?))
        } else {
            let (settings, hub) = android_sync::AndroidSync::open(&state_root);
            (Some(settings), hub)
        };
        let live_rate_enabled = home_settings.show_live_rate();
        let collector =
            Collector::start(collection_settings.config(), live_rate_enabled, move || {
                wake.request_repaint_of(eframe::egui::ViewportId::ROOT)
            });
        let quota_enabled = limits.codex
            && (home_settings.show_limits() || tray.shows_quota() || edge_dock.enabled());
        if quota_enabled {
            collector.set_tray_quota(true);
        }
        let billing = Arc::new(std::sync::Mutex::new(billing::Billing::open(&state_root)));
        let mut app = Self {
            tray,
            edge_dock,
            bubble,
            popover: popover::Popover::default(),
            quit_after_dashboard: false,
            shortcuts,
            startup,
            quota: None,
            quota_enabled,
            limit_settings,
            codex_limits,
            claude_limits,
            tool_limits: tool_limits::Limits::default(),
            provider_status: crate::desktop_status::Status::open(&state_root, options.benchmark),
            discord: crate::discord_presence::Presence::open(&state_root, options.benchmark),
            plugins: desktop_plugins::Plugins::open(&state_root, options.benchmark),
            language: desktop_locale::Settings::open(&state_root, &ctx, options.benchmark),
            import: desktop_import::Wizard::open(&state_root),
            import_scanner: options.scanner_override,
            report_plugins_after_draw: false,
            collector,
            hub,
            android_sync,
            hub_receiver: hub_receiver::Receiver::open(&state_root, &ctx),
            home_settings,
            appearance,
            model_settings,
            currency,
            collection_settings,
            export,
            live_rate: live_rate::Tracker::default(),
            live_rate_enabled,
            reported_rate: None,
            settings: settings::Navigation::default(),
            advanced_settings,
            release_check: release_check::Settings::open(&state_root, options.benchmark),
            support_report: support_report::Panel::default(),
            workspace_views: workspace_views::Settings::open(&state_root),
            billing: Arc::clone(&billing),
            page: Page::Usage,
            session_view: SessionView::default(),
            dashboard_tab: DashboardTab::Overview,
            dashboard_overview_period: Period::Today,
            overview: dashboard::Overview::default(),
            dashboard_window: dashboard_window::Window::load(
                &state_root,
                &claude_home,
                sender.clone(),
                billing,
            ),
            chrome,
            trends: dashboard_trends::View::default(),
            model_trends: None,
            model_trends_error: None,
            activity_view: ActivityView::default(),
            project_view: ProjectView::open(&state_root),
            detail_view: None,
            detail_revision: 0,
            hub_observed_at: None,
            hub_stale: false,
            collection_error: None,
            hub_usage_version: 0,
            hub_session_days: None,
            hub_title_owner: None,
            hub_title_epoch: 0,
            hub_title_names: None,
            actions,
            snapshot: None,
            live_models: None,
            snapshot_saved: false,
            history: None,
            history_error: None,
            collection_notice: None,
            history_reconciled: false,
            retained_history_days: Vec::new(),
            recent_reconciled: false,
            lifetime_reconciled: false,
            lifetime: None,
            lifetime_today: None,
            lifetime_overview: None,
            lifetime_error: None,
            recent_models: None,
            recent_models_error: None,
            refreshing_prices: false,
            price_message: None,
            period: default_range,
            message: None,
            home_sessions: Arc::default(),
            model_query: String::new(),
            visible: !tray_start,
            quitting: false,
            benchmark: options.benchmark,
            tray_start,
            hide_after_frame: false,
            report_hidden: false,
            drawn_total: None,
            reported_total: None,
            reported_history: None,
            reported_currency: None,
            reported_appearance: None,
        };
        app.set_page(app.workspace_views.first(), &ctx);
        Ok(app)
    }

    fn limits(&mut self, page: Page) -> Option<&mut codex_limits::Limits> {
        match page {
            Page::CodexLimits => Some(&mut self.codex_limits),
            Page::ClaudeLimits => Some(&mut self.claude_limits),
            _ => None,
        }
    }

    fn top_up_usage_costs(&self, today: NaiveDate) -> [Option<f64>; 2] {
        if today != Local::now().date_naive() || !self.usage_freshness().covers(Period::Month) {
            return [None; 2];
        }
        let usage = UsageView::current(
            today,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let (_, range) = usage.selected_range(Period::Month);
        [Tool::Codex, Tool::Claude].map(|tool| {
            let row = range.pricing?.tools.get(&tool).copied().unwrap_or_default();
            (row.unpriced_tokens == 0 && row.cost_usd.is_finite() && row.cost_usd >= 0.0)
                .then_some(row.cost_usd)
        })
    }

    fn open_plugin_settings(&mut self, ctx: &Context) {
        self.settings.open(settings::Section::Plugins);
        self.set_page(Page::Settings, ctx);
    }

    fn report_plugins(&self) {
        if self.benchmark {
            emit_benchmark(BenchmarkEvent::Plugins {
                status: self.plugins.evidence(
                    self.visible && self.page == Page::Settings && self.settings.is_plugins(),
                ),
            });
        }
    }

    fn discord_today(&self) -> Option<crate::discord_presence::Today> {
        let snapshot = self.snapshot.as_ref().filter(|snapshot| {
            !self.snapshot_saved && !self.hub_stale && snapshot.day == Local::now().date_naive()
        })?;
        let estimate = self
            .recent_models
            .as_ref()
            .filter(|_| self.recent_reconciled)
            .map(|reports| &reports.today)
            .filter(|report| report.matches_today(snapshot))
            .and_then(|report| {
                let (cost, unpriced) = report.pricing_totals();
                (unpriced == 0 && cost.is_finite() && cost >= 0.0)
                    .then(|| self.currency.display().cost(cost, snapshot.total.into(), 0))
            });
        crate::discord_presence::Today::new(
            snapshot.day,
            snapshot.total.into(),
            snapshot
                .tools
                .iter()
                .map(|(&tool, tokens)| (tool, u128::from(tokens.total()))),
            estimate,
        )
    }

    fn recent_follows(&mut self) -> Option<bool> {
        self.recent_models
            .as_mut()?
            .follow(self.live_models.as_deref()?)
    }

    fn lifetime_follows(&mut self) -> Option<bool> {
        crate::usage::follow_lifetime(
            self.lifetime.as_mut()?,
            self.lifetime_today.as_mut()?,
            self.lifetime_overview.as_deref_mut(),
            self.live_models.as_deref()?,
        )
    }

    /// Moves the verified reports to the latest Today and requests a full scan
    /// for any that cannot follow it.
    fn follow_today(&mut self) {
        self.recent_reconciled = self.recent_follows() == Some(true);
        self.lifetime_reconciled = self.lifetime_follows() == Some(true);
        let missing = ModelWatch::Off
            .with_recent(!self.recent_reconciled)
            .with_lifetime(!self.lifetime_reconciled);
        if !matches!(missing, ModelWatch::Off) {
            self.collector.request_models(missing);
        }
    }

    fn usage_freshness(&self) -> export::Freshness {
        export::Freshness {
            snapshot: !self.snapshot_saved && !self.hub_stale,
            history: self.history_reconciled && self.history_error.is_none(),
            recent: self.recent_reconciled,
            lifetime: self.lifetime_reconciled,
        }
    }

    fn set_visible(&mut self, ctx: &Context, visible: bool) {
        let tray_only = self.tray.presence().tray_only;
        if !visible {
            // The tray window closes whenever it loses the focus, so it keeps
            // unfinished subscription and top-up entries.
            if self.visible
                && !tray_only
                && !self.settings.keeps_subscription_form(self.page, self.page)
            {
                self.billing
                    .lock()
                    .expect("Billing")
                    .close_dialogs(ctx, egui::ViewportId::ROOT);
            }
            self.shortcuts.stop_recording();
            self.tool_limits.close();
            self.plugins.close_quota_alert();
            if let Some(limits) = self.limits(self.page) {
                limits.close();
            }
        } else if !self.visible {
            self.chrome.refresh_native_on_show();
            if let Some(limits) = self.limits(self.page) {
                limits.refresh(ctx);
            }
        }
        if !visible && let Some(settings) = &mut self.android_sync {
            settings.conceal();
        }
        if let Some(window) = self.chrome.window() {
            self.popover.end_preview(window, visible);
            if visible && !self.visible && tray_only {
                self.popover.open_at_tray(window, self.tray.icon_bounds());
            }
        }
        self.tray_start = false;
        self.hide_after_frame = false;
        self.quit_after_dashboard = false;
        self.visible = visible;
        self.report_hidden = self.benchmark && !visible;
        self.drawn_total = None;
        self.reported_total = None;
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
        if visible {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            if !tray_only
                && self.popover.take_maximized()
                && self.chrome.window_mode().can_maximize()
            {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
        self.sync_detail_visibility(ctx);
        ctx.request_repaint();
    }

    fn preview_from_bubble(&mut self, ctx: &Context, bubble: surface::Rect) {
        let floating = self.chrome.window_mode() == chrome::WindowMode::Floating;
        if let Some(window) = self.chrome.window()
            && (!self.visible || unsafe { IsIconic(window) } != 0)
            && self.popover.preview(window, bubble, floating)
        {
            self.chrome.refresh_native_on_show();
            self.visible = true;
            self.drawn_total = None;
            self.reported_total = None;
            self.sync_detail_visibility(ctx);
            ctx.request_repaint();
        }
    }

    /// Closes a bubble preview or tray window that is no longer in use.
    fn sync_popover(&mut self, ctx: &Context) {
        let Some(window) = self.chrome.window().filter(|_| self.visible) else {
            return;
        };
        match self.popover.poll_preview(window) {
            Some(popover::Preview::Focused) => {
                self.popover.end_preview(window, true);
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            }
            Some(popover::Preview::Idle) => {
                if !self.popover.end_preview(window, false) {
                    self.set_visible(ctx, false);
                }
            }
            Some(popover::Preview::Open) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            None if self.tray.presence().tray_only => {
                // The focus event wakes the app, so nothing has to poll here.
                let foreground = popover::foreground(window);
                match self.popover.closes_in(foreground, Instant::now()) {
                    Some(wait) if wait.is_zero() => {
                        let icon = self.tray.icon_bounds();
                        self.popover.focus_lost(icon, surface::cursor());
                        self.set_visible(ctx, false);
                    }
                    Some(wait) => ctx.request_repaint_after(wait),
                    None => (),
                }
            }
            None => (),
        }
    }

    fn sync_tray_presence(&mut self, ctx: &Context, previous: tray::Presence) {
        let presence = self.tray.presence();
        self.tray.sync_window_mode(self.chrome.window_mode());
        if presence.tray_only == previous.tray_only {
            return;
        }
        if presence.tray_only {
            if let Some(window) = self.chrome.window() {
                self.popover.enter_tray(window);
            }
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
            self.set_visible(ctx, false);
        } else {
            if let Some(window) = self.chrome.window() {
                self.popover.leave_tray(window);
            }
            self.set_visible(ctx, true);
        }
    }

    fn quit(&mut self, ctx: &Context) {
        self.dashboard_window.close(ctx, self.benchmark);
        self.codex_limits.close();
        self.claude_limits.close();
        self.tool_limits.close();
        self.plugins.close_quota_alert();
        self.quitting = true;
        if self.export.in_progress() {
            self.message = Some("Finishing the export before quitting.");
        }
        ctx.request_repaint();
    }

    fn refresh(&mut self) {
        self.message = Some("Refreshing usage…");
        self.collector.refresh();
        if matches!(
            self.detail_view,
            Some(DetailView::ModelTrends { pricing: true, .. })
        ) {
            self.refresh_detail();
        }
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
        if matches!(
            self.page,
            Page::Subscriptions | Page::TopUps | Page::Settings
        ) && !self.settings.keeps_subscription_form(self.page, page)
        {
            self.billing
                .lock()
                .expect("Billing")
                .close_dialogs(ctx, egui::ViewportId::ROOT);
        }
        if let Some(limits) = self.limits(self.page) {
            limits.close();
        }
        if self.page == Page::CodexLimits {
            self.plugins.close_quota_alert();
        }
        if self.page == Page::ToolLimits {
            self.tool_limits.close();
        }
        if self.page == Page::Settings && page != Page::Settings {
            self.plugins.leave_settings();
        }
        if page == Page::Settings && self.page != Page::Settings {
            self.settings.return_to = match self.page {
                Page::CodexLimits
                | Page::ClaudeLimits
                | Page::ToolLimits
                | Page::ProviderStatus
                | Page::Plugins
                | Page::Dashboard
                | Page::Models
                | Page::Tools
                | Page::Projects
                | Page::Sessions
                | Page::Subscriptions
                | Page::TopUps => self.page,
                _ => Page::Usage,
            };
        }
        let returning_to_sessions =
            self.page == Page::Settings && self.settings.return_to == Page::Sessions;
        if page == Page::Sessions
            && !returning_to_sessions
            && self.session_view.home_target.is_none()
        {
            self.session_view.open_from_home(None);
            self.session_view.range = self.period.session_range();
        }
        self.page = page;
        if let Some(limits) = self.limits(page) {
            limits.refresh(ctx);
        }
        self.sync_settings_navigation();
        if let Some(settings) = &mut self.android_sync {
            settings.conceal();
            if page == Page::Settings {
                settings.refresh_addresses();
            }
        }
        if page != Page::Sessions {
            self.session_view.home_target = None;
            self.session_view.home_target_missing = false;
        }
        if page == Page::Dashboard {
            self.trends.reported_dashboard = None;
        }
        self.sync_detail_visibility(ctx);
        ctx.request_repaint();
    }

    fn view_visible(&self, ctx: &Context) -> bool {
        self.visible
            && !self.tray_start
            && !self.hide_after_frame
            && ctx.input(|input| input.viewport().minimized != Some(true))
    }

    fn sync_dashboard_settings(&mut self, ctx: &Context) {
        self.dashboard_window.sync_main_ranges(
            ctx,
            self.home_settings.date_tabs(),
            self.home_settings.middle_range(),
            self.home_settings.saved_default_range(),
        );
        self.dashboard_window
            .sync_home_activity_metric(ctx, self.home_settings.heatmap_metric());
    }

    fn open_dashboard_window(&mut self, ctx: &Context) {
        self.sync_dashboard_settings(ctx);
        self.dashboard_window.open(ctx);
        self.sync_detail_visibility(ctx);
    }

    fn sync_detail_visibility(&mut self, ctx: &Context) {
        self.sync_dashboard_settings(ctx);
        self.sync_quota_demand();
        let visible = self.view_visible(ctx);
        let overview = self.page == Page::Dashboard && self.dashboard_tab == DashboardTab::Overview;
        let local_session_list = self.page == Page::Sessions
            && self.session_view.selected.is_none()
            && self.session_view.range != SessionRange::Yesterday
            && !self.hub_receiver.remote_sessions();
        let separate_dashboard = self.dashboard_window.overview_period().is_some();
        let preview_rows = if visible && self.page == Page::Usage {
            self.home_settings
                .session_row_count()
                .max(HOME_DEFAULT_ROWS)
        } else if separate_dashboard || (visible && (overview || local_session_list)) {
            HOME_DEFAULT_ROWS
        } else {
            0
        };
        self.collector.watch_home_sessions(preview_rows);
        let live_rate = self.home_settings.show_live_rate()
            || self.dashboard_window.show_velocity()
            || self.dashboard_window.needs_flow_rate()
            || (visible && overview);
        if live_rate != self.live_rate_enabled {
            self.live_rate_enabled = live_rate;
            self.live_rate = live_rate::Tracker::default();
            self.reported_rate = None;
            self.collector.set_live_rate(live_rate);
        }
        let detail = if visible {
            match (self.page, self.dashboard_tab) {
                (Page::Sessions, _) if !self.hub_receiver.remote_sessions() => {
                    Some(DetailView::Sessions)
                }
                (Page::Projects, _) => Some(DetailView::Projects(self.project_view.range)),
                (Page::Dashboard, DashboardTab::Overview) => Some(
                    dashboard::project_range(self.dashboard_overview_period)
                        .map(DetailView::Projects)
                        .unwrap_or(DetailView::ModelTrends {
                            pricing: false,
                            extended: false,
                        }),
                ),
                (Page::Dashboard, DashboardTab::Activity) => Some(DetailView::Activity),
                (Page::Dashboard, DashboardTab::Trends) => self.trends.query().detail(false),
                (Page::Usage, _)
                    if self
                        .home_settings
                        .sections()
                        .any(home::Section::uses_activity) =>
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
        self.dashboard_window
            .watch(&self.collector, self.detail_view);
    }

    fn refresh_detail(&mut self) {
        match self.detail_view {
            Some(DetailView::Sessions) => self.session_view.load(),
            Some(DetailView::Projects(_)) => self.project_view.load(),
            Some(DetailView::Activity) => self.activity_view.load(),
            Some(DetailView::ModelTrends { pricing, extended }) => {
                self.model_trends_error = None;
                self.trends.reported_models = None;
                if self.page == Page::Dashboard && self.dashboard_tab == DashboardTab::Overview {
                    self.model_trends = None;
                }
                if extended {
                    self.activity_view.load();
                }
                if pricing && let Some(report) = &mut self.model_trends {
                    Arc::make_mut(report).clear_pricing();
                }
            }
            Some(DetailView::DashboardWork(_)) | None => (),
        }
        self.detail_revision = self
            .collector
            .watch_detail(DetailSurface::Main, self.detail_view);
    }

    fn model_usage_ui(&mut self, ui: &mut Ui) {
        self.workspace_navigation(ui, Page::Models);
        if self.page != Page::Models {
            return;
        }
        let today = Local::now().date_naive();
        let data = UsageView::current(
            today,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let usage = data.detail_for_period(
            self.period,
            self.usage_freshness(),
            &self.retained_history_days,
        );
        self.show_period_total(ui, &usage, true);
        if !matches!(self.period, Period::Yesterday | Period::AllTime)
            && self.snapshot_saved
            && self.snapshot.is_some()
        {
            ui.small("Showing saved usage for today.");
        }
        let range_error = match self.period {
            Period::Today => None,
            Period::AllTime => self.lifetime_error,
            _ => self.history_error,
        };
        for message in [self.message, self.price_message, range_error]
            .into_iter()
            .flatten()
        {
            ui.small(message);
        }
        if let Some(report) = usage.pricing {
            if self.benchmark {
                report_models_period(ui, self.period, self.home_settings.middle_range(), report);
            }
            show_models(
                ui,
                report,
                self.currency.display(),
                &mut self.model_query,
                &mut self.model_settings,
            );
        } else if range_error.is_none() {
            let message = match self.period {
                Period::AllTime if self.lifetime_reconciled => {
                    "Model details unavailable for these totals."
                }
                Period::AllTime => "Reading all-time model usage…",
                _ => recent_model_status(self.recent_models.as_ref(), self.recent_models_error),
            };
            ui.small(message);
        }
    }

    fn session_history_ui(&mut self, ui: &mut Ui) {
        self.workspace_navigation(ui, Page::Sessions);
        if self.page != Page::Sessions {
            return;
        }
        self.hub_receiver.session_source(ui);
        self.sync_detail_visibility(ui.ctx());
        if self.hub_receiver.remote_sessions() {
            self.session_view.watch_turns(&self.collector, false);
            self.hub_receiver.sessions_ui(ui);
            return;
        }
        if self.session_view.in_details() {
            self.period_total(ui, self.session_view.selected_period());
            if self.session_view.selected.is_some() && self.session_view.turns.is_some() {
                self.model_settings.prepare_reply_prices();
            }
        }
        if let Some(matches) = self.session_view.results_ui(
            ui,
            Local::now().date_naive(),
            &self.model_settings,
            self.currency.display(),
            &self.home_sessions,
        ) && self.benchmark
        {
            emit_benchmark(BenchmarkEvent::Sessions { matches });
        }
        self.session_view.watch_turns(
            &self.collector,
            self.detail_view == Some(DetailView::Sessions),
        );
    }

    fn projects_ui(&mut self, ui: &mut Ui) {
        self.workspace_navigation(ui, Page::Projects);
        if self.page != Page::Projects {
            return;
        }

        self.sync_detail_visibility(ui.ctx());
        if let Some(report) = self.project_view.results_ui(
            ui,
            Local::now().date_naive(),
            &self.model_settings.aliases,
            self.currency.display(),
        ) && self.benchmark
        {
            let [codex, claude, ..] = report.totals;
            emit_benchmark(BenchmarkEvent::Projects {
                groups: report.rows.len(),
                codex,
                claude,
                estimates: report
                    .rows
                    .iter()
                    .map(|project| {
                        (
                            project.tokens.total(),
                            project.cost.usd,
                            project.cost.unpriced,
                        )
                    })
                    .collect(),
                headline: report.headline,
            });
        }
    }

    fn publish_dashboard_window(&mut self, ctx: &Context) {
        let shares_detail = self.dashboard_window.shares_detail(self.detail_view);
        if let Some(period) = self.dashboard_window.overview_period() {
            if let Some(scope) = self.dashboard_window.device_scope() {
                let derived = match period {
                    Period::Yesterday => Some(hub::history::dashboard::DerivedRange::Yesterday),
                    Period::Week => Some(hub::history::dashboard::DerivedRange::Week),
                    Period::Last7 => Some(hub::history::dashboard::DerivedRange::Last7),
                    Period::Last30 => Some(hub::history::dashboard::DerivedRange::Last30),
                    _ => None,
                };
                let external = self
                    .hub_receiver
                    .dashboard_history(derived.is_some() && !scope.uses_hosted_hub(), ctx);
                let local = if scope.local_usage() {
                    self.dashboard_device_accounting(period, derived)
                } else {
                    dashboard_window::DeviceUsage::default()
                };
                let usage = if let Some(range) = derived {
                    let history = if scope.uses_hosted_hub() {
                        self.dashboard_window.dashboard_hosted_history()
                    } else {
                        external
                    };
                    history
                        .as_deref()
                        .and_then(|history| {
                            let now = Utc::now();
                            if let Some(wait) = scope
                                .next_history_day(history, now)
                                .and_then(|end| (end - now).to_std().ok())
                            {
                                ctx.request_repaint_after(wait);
                            }
                            scope.retained_usage(range, history, local, now)
                        })
                        .unwrap_or_default()
                } else {
                    scope.usage(period, local, Utc::now())
                };
                self.dashboard_window.publish_device_usage(
                    ctx,
                    &scope,
                    period,
                    usage,
                    self.currency.display(),
                    self.benchmark,
                );
                return;
            }
            let today = Local::now().date_naive();
            if self.dashboard_window.activity_frame_needed(today) {
                let (activity, report) = if shares_detail {
                    (&self.activity_view, self.model_trends.as_deref())
                } else {
                    let (report, _) = self.dashboard_window.trend_details();
                    (&self.dashboard_window.activity, report.map(Arc::as_ref))
                };
                let days =
                    activity.dashboard_days(today, self.history.as_ref(), self.snapshot.as_ref());
                let status = activity.trend_status(today);
                let peak = self
                    .lifetime_overview
                    .as_deref()
                    .filter(|overview| {
                        let fresh = self.usage_freshness();
                        fresh.snapshot
                            && fresh.lifetime
                            && self.snapshot.as_ref().is_some_and(|snapshot| {
                                snapshot.day == today && overview.today == snapshot_totals(snapshot)
                            })
                    })
                    .map(|overview| overview.peak_tokens);
                self.dashboard_window
                    .set_activity_frame(activity_stage::Frame::new(
                        today, days, report, peak, status,
                    ));
            }
            let details = if shares_detail {
                self.primary_overview_details()
            } else {
                self.dashboard_window.overview_details()
            };
            let mut frame = self.prepare_dashboard_overview(period, details, true);
            frame.activity = self.dashboard_window.activity_frame();
            let (work, error) = self.dashboard_window.work();
            frame.work = work.filter(|report| report.projects.day == today);
            frame.work_error = error.is_some();
            self.dashboard_window.publish_overview(ctx, frame);
        } else if let Some(query) = self.dashboard_window.trend_query() {
            if let Some(scope) = self.dashboard_window.device_scope() {
                let today = Local::now().date_naive();
                let external = self
                    .hub_receiver
                    .dashboard_history(!scope.uses_hosted_hub(), ctx);
                let source = if scope.uses_hosted_hub() {
                    self.dashboard_window.dashboard_hosted_history()
                } else {
                    external
                };
                let report = self
                    .dashboard_window
                    .prepare_scoped_trends(&scope, source, today);
                let frame = dashboard_trends::scoped::Frame {
                    scope: scope.mode(),
                    today,
                    report,
                    aliases: self.model_settings.aliases.clone(),
                    currency: self.currency.display(),
                };
                self.dashboard_window
                    .publish_scoped_trends(ctx, &scope, frame);
                return;
            }
            let (activity, model, error) = if shares_detail {
                (
                    &self.activity_view,
                    self.model_trends.as_ref(),
                    self.model_trends_error,
                )
            } else {
                let (model, error) = self.dashboard_window.trend_details();
                (&self.dashboard_window.activity, model, error)
            };
            let frame = self.prepare_trends(query, activity, model, error);
            self.dashboard_window.publish_trends(ctx, frame);
        } else if self.dashboard_window.showing_subscriptions() {
            let day = Local::now().date_naive();
            let frame = billing::Frame {
                day,
                rates: self.currency.billing_rates(),
                costs: self.top_up_usage_costs(day),
            };
            self.dashboard_window.publish_subscriptions(ctx, frame);
        }
    }

    fn dashboard_ui(&mut self, ui: &mut Ui) {
        self.workspace_navigation(ui, Page::Dashboard);
        if self.page != Page::Dashboard {
            return;
        }
        if !dashboard::inline_header(ui) {
            dashboard::tabs(ui, &mut self.dashboard_tab);
        }
        ui.add_space(8.0);
        if self.dashboard_tab == DashboardTab::Overview {
            self.sync_detail_visibility(ui.ctx());
            self.dashboard_overview(ui);
            return;
        }
        let today = Local::now().date_naive();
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
        if ui
            .button(desktop_locale::text(ui, Text::OpenDashboardWindow))
            .clicked()
        {
            self.open_dashboard_window(ui.ctx());
        }
        let query = self.trends.query();
        let frame = self.prepare_trends(
            query,
            &self.activity_view,
            self.model_trends.as_ref(),
            self.model_trends_error,
        );
        self.trends.draw(ui, Some(&frame), self.benchmark, false);
        if query != self.trends.query() {
            self.sync_detail_visibility(ui.ctx());
            ui.ctx().request_repaint();
        }
    }

    fn publish_hub(&mut self) {
        self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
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

    fn share_hub_usage(&mut self) {
        use crate::hub::fixed_ranges::outbound::{BuildError, SessionUploads};
        use crate::hub_client::{SessionPages, TitleOffer};

        let own_hub = self.hub.as_ref().map(|hub| hub.address);
        let sharing_sessions = !self.quitting && self.hub_receiver.shares_sessions(own_hub);
        self.collector.watch_hub_session_days(sharing_sessions);
        if !sharing_sessions {
            self.hub_session_days = None;
        }
        let owner = sharing_sessions
            .then(|| self.hub_receiver.title_owner(own_hub))
            .flatten();
        if owner != self.hub_title_owner.as_deref() {
            self.hub_title_owner = owner.map(Arc::from);
            self.hub_title_epoch = self.hub_title_epoch.wrapping_add(1).max(1);
            self.hub_title_names = None;
            self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
        }
        let epoch = self
            .hub_title_owner
            .as_ref()
            .map_or(0, |_| self.hub_title_epoch);
        self.collector.watch_hub_title_index(epoch);
        let freshness = self.usage_freshness();
        let observed = self
            .snapshot
            .as_ref()
            .zip(self.hub_observed_at)
            .filter(|_| freshness.snapshot && !self.quitting);
        let upload_interval = self.hub_receiver.upload_interval();
        let sessions_ready = !sharing_sessions
            || observed.zip(self.hub_session_days.as_ref()).is_some_and(
                |((snapshot, _), (day, rows))| {
                    *day == snapshot.day && !matches!(rows, Err(SessionDayError::Unavailable))
                },
            );
        let titles_ready = self.hub_title_owner.is_none() || self.hub_title_names.is_some();
        let complete = freshness.history
            && freshness.recent
            && freshness.lifetime
            && sessions_ready
            && titles_ready;
        self.hub_receiver.offer_usage(
            observed.map(|_| self.hub_usage_version),
            complete,
            own_hub,
            |id, share_sessions, connection| {
                let (snapshot, stamp) = observed?;
                if snapshot.day != Local::now().date_naive() {
                    return None;
                }
                let interval = self.collection_settings.interval().max(upload_interval);
                let mut summary = crate::hub_wire::sender_device(
                    id,
                    snapshot,
                    // The report builder checks these against Today. All Time can lag
                    // behind it until a full scan when the two cannot be reconciled.
                    self.history.as_ref().filter(|_| self.history_reconciled),
                    self.lifetime.as_ref(),
                    self.recent_models.as_ref(),
                    stamp,
                    interval,
                );
                let day_end = summary["periodWindows"]["today"]["endsAt"]
                    .as_str()?
                    .parse::<DateTime<Utc>>()
                    .ok()?;
                let expiration = chrono::TimeDelta::from_std(interval * 3).ok()?;
                let expires = day_end.min(stamp.checked_add_signed(expiration)?);
                let mut session_pages = SessionPages::Disabled;
                let mut titles = None;
                if share_sessions {
                    session_pages = SessionPages::Preparing;
                    if let Some((_, prior)) = self
                        .hub_session_days
                        .as_ref()
                        .filter(|(day, _)| freshness.history && *day == snapshot.day)
                        && let Some(observed_at) = summary["updatedAt"].as_str()
                    {
                        session_pages = match prior {
                            Ok(prior) => {
                                let mut room = crate::history::MAX_SHARED_SESSIONS;
                                match SessionDay::today(snapshot, &mut room)
                                    .ok_or(BuildError::TooLarge)
                                    .and_then(|today| {
                                        let plain = SessionUploads::prepare(
                                            id,
                                            observed_at,
                                            &today,
                                            prior,
                                            connection,
                                            None,
                                        )?;
                                        if let Some((owner, names)) =
                                            self.hub_title_owner.as_ref().zip(
                                                self.hub_title_names
                                                    .as_ref()
                                                    .filter(|names| !names.is_empty()),
                                            )
                                            && let Ok(plans) = SessionUploads::prepare(
                                                id,
                                                observed_at,
                                                &today,
                                                prior,
                                                connection,
                                                Some(names),
                                            )
                                        {
                                            titles = Some(TitleOffer {
                                                owner: owner.clone(),
                                                plans,
                                            });
                                        }
                                        Ok(plain)
                                    }) {
                                    Ok(ranges) => SessionPages::Ready(ranges),
                                    Err(BuildError::Unavailable) => SessionPages::Preparing,
                                    Err(BuildError::TooLarge) => SessionPages::TooLarge,
                                }
                            }
                            Err(SessionDayError::TooLarge) => SessionPages::TooLarge,
                            Err(SessionDayError::Unavailable) => SessionPages::Preparing,
                        };
                    }
                }
                let bytes = serde_json::to_vec(&summary).ok()?;
                let mut daily_bytes = None;
                if let SessionPages::Ready(ranges) = &mut session_pages
                    && ranges.daily.is_some()
                {
                    for (period, count) in ["today", "month"].into_iter().zip(ranges.omitted) {
                        if count > 0 && summary["periods"][period].is_object() {
                            summary["sessionDetailsOmitted"][period] = count.into();
                        }
                    }
                    if summary.get("sessionDetailsOmitted").is_some() {
                        let annotated = serde_json::to_vec(&summary).ok()?;
                        if annotated.len() <= crate::hub_client::MAX_UPLOAD_BYTES {
                            daily_bytes = Some(annotated.into());
                        } else {
                            ranges.daily = None;
                            if let Some(offer) = &mut titles {
                                offer.plans.daily = None;
                                if offer.plans.named.is_none() {
                                    titles = None;
                                }
                            }
                            if ranges.named.is_none() {
                                session_pages = SessionPages::TooLarge;
                            }
                        }
                    }
                }
                (bytes.len() <= crate::hub_client::MAX_UPLOAD_BYTES).then(|| {
                    crate::hub_client::Upload {
                        device: id.into(),
                        bytes: bytes.into(),
                        daily_bytes,
                        expires,
                        session_pages,
                        titles,
                    }
                })
            },
        );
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
        self.report_live_rate(reading);
    }

    fn report_live_rate(&mut self, reading: Option<live_rate::Reading>) {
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
        self.workspace_navigation(ui, Page::Usage);
        let language = desktop_locale::language(ui);
        if let Some(hub) = &self.hub {
            ui.label(RichText::new(format!("Hub address  {}", hub.address)).color(muted(ui)));
        }
        if let Some(message) = self.price_message {
            ui.label(RichText::new(message).color(muted(ui)));
        }
        if matches!(
            self.period,
            Period::Yesterday | Period::Week | Period::Last7 | Period::Last30
        ) {
            ui.small(RichText::new(language.text(self.period.title())).color(muted(ui)));
        }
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
        let session_limit = usize::from(self.home_settings.session_row_count());
        let saved_sessions: Vec<_> = snapshot
            .filter(|_| self.snapshot_saved && self.home_sessions.is_empty())
            .into_iter()
            .flat_map(|snapshot| {
                snapshot
                    .sessions
                    .iter()
                    .take(session_limit)
                    .map(HomeSession::new)
            })
            .collect();
        let home_sessions: &[HomeSession] = if saved_sessions.is_empty() {
            &self.home_sessions
        } else {
            &saved_sessions
        };
        let mut sections = self.home_settings.sections().peekable();
        let limits = self.home_settings.show_limits();
        let limit_display = self.home_settings.limit_display();
        let has_summary = self
            .home_settings
            .sections()
            .any(|section| section == home::Section::Summary);
        let trend_range = match self.period {
            Period::Today | Period::AllTime => Period::Last7,
            period => period,
        };
        let uses_history = trend_range == self.period;
        let active_days_range = self.home_settings.active_days_range();
        let lifetime = dashboard::verified_lifetime_overview(
            data,
            self.usage_freshness(),
            self.lifetime_overview.as_deref(),
        );
        let lifetime_dates = (active_days_range == home::ActiveDaysRange::AllTime)
            .then_some(lifetime)
            .flatten()
            .map(|report| report.active_dates.as_ref());
        let calendar_metric = match self.home_settings.heatmap_metric() {
            activity_stage::Metric::Tokens => activity_home::CalendarMetric::Tokens,
            activity_stage::Metric::Cost => {
                activity_home::CalendarMetric::Cost(lifetime.map(|report| &report.activity_prices))
            }
        };
        let activity = self
            .home_settings
            .sections()
            .any(home::Section::uses_activity)
            .then(|| {
                self.activity_view
                    .home(today, data.history, snapshot, lifetime_dates)
            });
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
        if let Some(notice) = &self.collection_notice {
            ui.label(RichText::new(notice).color(muted(ui)));
        }

        let mut displayed_cost = None;
        let mut destination = None;
        let mut sessions_destination = None;
        let mut home_dashboard_tab = DashboardTab::Activity;
        egui::ScrollArea::vertical()
            .id_salt("home")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut show_sessions = true;
                if limits && !has_summary && home::limits(ui, self.quota, limit_display) {
                    destination = Some(Page::CodexLimits);
                }
                while let Some(section) = sections.next() {
                    if section.uses_activity() && std::mem::take(&mut show_sessions) {
                        sessions_destination = home::session_rows::show(
                            ui,
                            home_sessions,
                            &self.session_view.claude_processes,
                            &self.model_settings.aliases,
                            session_limit,
                        );
                        home::rule(ui);
                    }
                    match section {
                        home::Section::Summary => {
                            let shows_cost = matches!(
                                self.period,
                                Period::Today | Period::Month | Period::AllTime
                            );
                            let cost = report
                                .filter(|_| shows_cost)
                                .map(|report| estimated_cost(report, currency, language));
                            let cost_metric = cost.as_ref().map(|(label, usd, unpriced)| {
                                (label.as_str(), *usd, *unpriced, currency)
                            });
                            if let Some(totals) = totals {
                                home_summary(ui, totals, &self.appearance, cost_metric);
                                if self.benchmark && self.period == Period::Today {
                                    let dark = ui.visuals().dark_mode;
                                    let text_size = self.appearance.text_size();
                                    let zoom = (ui.ctx().zoom_factor() * 100.0).round() as u8;
                                    let total = totals.into_iter().sum();
                                    let tools = self.appearance.tool_rows();
                                    let state = (dark, text_size, zoom, tools, total);
                                    if self.reported_appearance != Some(state) {
                                        self.reported_appearance = Some(state);
                                        emit_benchmark(BenchmarkEvent::Appearance {
                                            dark,
                                            text_size,
                                            zoom,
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
                                    displayed_cost = cost.map(|(label, ..)| label);
                                } else if self.period != Period::AllTime {
                                    let status = recent_model_status(
                                        self.recent_models.as_ref(),
                                        self.recent_models_error,
                                    );
                                    ui.label(RichText::new(status).color(muted(ui)));
                                }
                            }
                            if limits && home::limits(ui, self.quota, limit_display) {
                                destination = Some(Page::CodexLimits);
                            }
                        }
                        home::Section::Models => {
                            let unavailable = match self.period {
                                Period::Today | Period::Month => recent_model_status(
                                    self.recent_models.as_ref(),
                                    self.recent_models_error,
                                ),
                                Period::AllTime => {
                                    self.lifetime_error.unwrap_or("Reading model usage…")
                                }
                                _ => "Available for Today, This Month, and All Time.",
                            };
                            if home::model_rows::show(
                                ui,
                                report,
                                &self.model_settings.aliases,
                                unavailable,
                                self.home_settings.model_row_count(),
                            ) {
                                destination = Some(Page::Models);
                            }
                        }
                        home::Section::Trends => {
                            if let Some(activity) = &activity
                                && activity.trend(ui, self.home_settings.show_exact_trend_tokens())
                            {
                                home_dashboard_tab = DashboardTab::Trends;
                                destination = Some(Page::Dashboard);
                            }
                        }
                        home::Section::Activity => {
                            if let Some(activity) = &activity
                                && activity.grid(
                                    ui,
                                    today,
                                    &mut self.activity_view.selected,
                                    active_days_range,
                                    calendar_metric,
                                )
                            {
                                home_dashboard_tab = DashboardTab::Activity;
                                destination = Some(Page::Dashboard);
                            }
                        }
                    }
                    if !(section == home::Section::Activity
                        && sections.peek() == Some(&home::Section::Trends))
                    {
                        home::rule(ui);
                    }
                }
                if show_sessions {
                    sessions_destination = home::session_rows::show(
                        ui,
                        home_sessions,
                        &self.session_view.claude_processes,
                        &self.model_settings.aliases,
                        session_limit,
                    );
                }
                if !limits && self.home_settings.sections().next().is_none() {
                    ui.label("Choose sections under Settings → Main.");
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
        if let Some(target) = sessions_destination {
            let mut process = None;
            let chosen = match target {
                home::session_rows::Open::List => None,
                home::session_rows::Open::Session(tool, id) => Some((tool, id)),
                home::session_rows::Open::ClaudeProcess(id) => {
                    process = Some(id);
                    None
                }
            };
            self.hub_receiver.local_sessions();
            self.session_view.open_from_home(chosen);
            self.set_page(Page::Sessions, ui.ctx());
            self.session_view.selected_claude_process = process;
            self.session_view.focus_details |= self.session_view.selected_claude_process.is_some();
        } else if let Some(page) = destination {
            if page == Page::Dashboard {
                self.dashboard_tab = home_dashboard_tab;
            }
            self.set_page(page, ui.ctx());
        }
    }

    fn workspace_navigation(&mut self, ui: &mut Ui, current: Page) {
        let palette = Palette::workspace(ui);
        let is_settings = self.page == Page::Settings;
        let is_home = self.page == Page::Usage;
        let show_usage_actions = is_home || matches!(self.page, Page::Tools | Page::Models);
        let usage_period = self.period;
        let local_sessions = current == Page::Sessions && !self.hub_receiver.remote_sessions();
        let codex_limits = current == Page::CodexLimits;
        let projects = current == Page::Projects && !is_settings;
        let project_breakdown =
            projects && self.project_view.show_breakdown(Local::now().date_naive());
        let compact =
            !is_settings && (show_usage_actions || local_sessions || codex_limits || projects);
        egui::Panel::bottom("workspace-navigation")
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin {
                top: 6,
                bottom: 14,
                ..Default::default()
            }))
            .show(ui, |ui| {
                let share_picker_width = if project_breakdown {
                    project_shares::picker_width(ui)
                } else {
                    0.0
                };
                let stacked_project_breakdown = project_breakdown
                    && !project_shares::fits_workspace_footer(ui, share_picker_width);
                if stacked_project_breakdown {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.project_view.breakdown.show(ui, share_picker_width);
                    });
                }
                if local_sessions && !is_settings {
                    self.session_view.tool_filters(ui, palette);
                }
                ui.horizontal(|ui| {
                    let label = match current {
                        Page::CodexLimits | Page::ClaudeLimits | Page::ToolLimits => Text::Limits,
                        Page::Dashboard => Text::Dashboard,
                        Page::Projects => Text::Projects,
                        Page::Sessions => Text::Sessions,
                        Page::Tools => Text::Tools,
                        Page::Models => Text::Models,
                        Page::ProviderStatus => Text::Status,
                        Page::Plugins => Text::Plugins,
                        Page::Subscriptions => Text::Subscriptions,
                        Page::TopUps => Text::TopUps,
                        _ => Text::Home,
                    };
                    let name = desktop_locale::text(ui, label);
                    let accessible = if is_settings {
                        format!("{name} view menu")
                    } else if compact {
                        format!("{name} view and refresh menu")
                    } else {
                        name.to_owned()
                    };
                    let icon = workspace_views::icon(current);
                    let switcher = view_switcher(ui, icon, name);
                    switcher.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &accessible)
                    });
                    egui::Popup::menu(&switcher).show(|ui| {
                        let selected = self.workspace_views.visible().find_map(|(page, label)| {
                            (page != current
                                && ui.button(desktop_locale::text(ui, label)).clicked())
                            .then_some(page)
                        });
                        if let Some(page) = selected {
                            if page == Page::Dashboard {
                                self.dashboard_tab = DashboardTab::Overview;
                            }
                            self.set_page(page, ui.ctx());
                            ui.close();
                        }
                        if ui
                            .button(desktop_locale::text(ui, Text::OpenDashboardWindow))
                            .clicked()
                        {
                            self.open_dashboard_window(ui.ctx());
                            ui.close();
                        }
                        if show_usage_actions {
                            ui.separator();
                            if ui
                                .button(desktop_locale::text(ui, Text::RefreshUsage))
                                .clicked()
                            {
                                self.refresh();
                                if self.detail_view == Some(DetailView::Activity) {
                                    self.refresh_detail();
                                }
                                ui.close();
                            }
                            if matches!(
                                usage_period,
                                Period::Today | Period::Month | Period::AllTime
                            ) && ui
                                .add_enabled(
                                    !self.refreshing_prices,
                                    egui::Button::new("Refresh prices"),
                                )
                                .on_hover_text(
                                    "Download current pricing catalogs for local cost estimates.",
                                )
                                .clicked()
                            {
                                self.refreshing_prices = true;
                                self.price_message = Some("Downloading pricing catalogs…");
                                self.collector.refresh_prices();
                                ui.close();
                            }
                        } else if compact {
                            ui.separator();
                            if ui.button(desktop_locale::text(ui, Text::Refresh)).clicked() {
                                self.refresh_page(current, ui.ctx());
                                ui.close();
                            }
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let settings = chrome::settings_button(ui, is_settings);
                        if settings.clicked() {
                            let page = if is_settings { current } else { Page::Settings };
                            self.set_page(page, ui.ctx());
                        }
                        if !matches!(
                            current,
                            Page::Subscriptions
                                | Page::TopUps
                                | Page::ProviderStatus
                                | Page::Plugins
                        ) {
                            // Shown from the settings button, as on the desktop it follows.
                            let near = settings.rect.expand2(egui::vec2(40.0, 4.0));
                            let visible = is_settings
                                || settings.has_focus()
                                || ui.rect_contains_pointer(near);
                            if chrome::refresh_button(ui, visible).clicked() {
                                self.refresh_page(current, ui.ctx());
                            }
                        }
                        if project_breakdown && !stacked_project_breakdown {
                            self.project_view.breakdown.show(ui, share_picker_width);
                        }
                    });
                });
            });
    }

    fn refresh_page(&mut self, page: Page, ctx: &Context) {
        if let Some(limits) = self.limits(page) {
            limits.refresh(ctx);
        } else if page == Page::Sessions && self.hub_receiver.remote_sessions() {
            self.hub_receiver.refresh_sessions();
        } else if matches!(page, Page::Sessions | Page::Projects) {
            self.refresh_detail();
        } else {
            self.refresh();
            let detail = match self.detail_view {
                Some(DetailView::ModelTrends { pricing, .. }) => {
                    page == Page::Dashboard && !pricing
                }
                Some(DetailView::Activity) => true,
                _ => page == Page::Dashboard,
            };
            if detail {
                self.refresh_detail();
            }
        }
    }

    fn workspace_total(&self, ui: &mut Ui) {
        let period = if self.page == Page::Settings
            && self.settings.return_to == Page::Sessions
            && !self.hub_receiver.remote_sessions()
        {
            self.session_view.selected_period()
        } else {
            self.period
        };
        self.period_total(ui, period);
    }

    fn period_total(&self, ui: &mut Ui, period: Period) {
        self.show_period_total(ui, &self.current_usage().for_period(period), false);
    }

    fn current_usage(&self) -> UsageView<'_> {
        UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        )
    }

    fn show_period_total(&self, ui: &mut Ui, usage: &RangeUsage<'_>, include_cost_breakdown: bool) {
        let palette = Palette::workspace(ui);
        let language = desktop_locale::language(ui);
        let total = usage.totals.map(|totals| totals.into_iter().sum::<u128>());
        let compact =
            total.and_then(|tokens| self.appearance.compact_token_total(tokens, language));
        token_total_with_caption(
            ui,
            total,
            ui.visuals().strong_text_color(),
            palette.secondary,
            compact.as_deref(),
        );
        if let Some(report) = usage.pricing {
            let currency = self.currency.display();
            let (price, usd, unpriced) = estimated_cost(report, currency, language);
            if include_cost_breakdown {
                show_cost_metric(ui, (&price, usd, unpriced, currency));
            } else {
                ui.label(
                    RichText::new(price)
                        .size(cost_size(ui))
                        .color(palette.secondary),
                );
            }
        }
    }

    fn refresh_model_costs(&mut self) {
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.collector.reprice();
        self.live_models = None;
        self.recent_reconciled = false;
        self.lifetime_reconciled = false;
        self.lifetime = None;
        self.lifetime_today = None;
        self.lifetime_overview = None;
        self.recent_models = None;
        self.lifetime_error = None;
        self.recent_models_error = None;
        self.invalidate_detail_pricing();
        self.publish_hub();
    }

    fn invalidate_detail_pricing(&mut self) {
        self.dashboard_window.refresh_detail(&self.collector);
        self.project_view.report = None;
        let active_trends = matches!(
            self.detail_view,
            Some(DetailView::ModelTrends { pricing: true, .. })
        );
        if !active_trends && let Some(report) = &mut self.model_trends {
            Arc::make_mut(report).clear_pricing();
        }
        if active_trends || matches!(self.detail_view, Some(DetailView::Projects(_))) {
            self.refresh_detail();
        }
    }

    fn reset_collection(&mut self) {
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.live_rate = live_rate::Tracker::default();
        self.hub_observed_at = None;
        self.hub_stale = false;
        self.collection_error = None;
        self.hub_session_days = None;
        self.hub_title_epoch = self.hub_title_epoch.wrapping_add(1).max(1);
        self.hub_title_names = None;
        if let Some(hub) = &self.hub {
            hub.reset();
        }
        self.snapshot = None;
        self.live_models = None;
        self.snapshot_saved = false;
        self.history = None;
        self.history_error = None;
        self.collection_notice = None;
        self.history_reconciled = false;
        self.recent_reconciled = false;
        self.lifetime_reconciled = false;
        self.lifetime = None;
        self.lifetime_today = None;
        self.lifetime_overview = None;
        self.lifetime_error = None;
        self.recent_models = None;
        self.recent_models_error = None;
        self.message = None;
        self.home_sessions = Arc::default();
        self.drawn_total = None;
        self.reported_total = None;
        self.reported_history = None;
        self.trends.reported_dashboard = None;
        self.dashboard_window.clear_detail();
        self.reported_currency = None;
        self.model_trends = None;
        self.model_trends_error = None;
        self.trends.reported_models = None;
        self.trends.reset_collection();
        self.session_view.reset();
        self.activity_view = ActivityView::default();
        self.project_view.report = None;
        self.project_view.selected = None;
        self.project_view.error = None;
        match self.detail_view {
            Some(DetailView::Sessions) => self.session_view.load(),
            Some(DetailView::Projects(_)) => self.project_view.load(),
            Some(DetailView::Activity) => self.activity_view.load(),
            Some(DetailView::ModelTrends { .. } | DetailView::DashboardWork(_)) | None => (),
        }
    }

    fn sync_quota_sources(&mut self) {
        self.sync_quota_demand();
        self.tray.invalidate();
        self.edge_dock.invalidate();
    }

    fn sync_limit_settings(&mut self, ctx: &Context) {
        let saved = self.limit_settings.saved();
        limit_settings::share(ctx, saved);
        self.codex_limits.configure(saved);
        self.claude_limits.configure(saved);
        self.sync_quota_sources();
        self.dashboard_window.repaint(ctx);
    }

    fn sync_quota_demand(&mut self) {
        let enabled = self.limit_settings.saved().codex
            && (self.home_settings.show_limits()
                || self.tray.shows_quota()
                || self.edge_dock.enabled()
                || self.dashboard_window.show_limits());
        if enabled != self.quota_enabled {
            self.quota_enabled = enabled;
            if !enabled {
                self.quota = None;
            }
            self.collector.set_tray_quota(enabled);
            if self.benchmark {
                emit_benchmark(BenchmarkEvent::DashboardLimitsDemand { active: enabled });
            }
        }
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
                    .map(|totals| totals.into_iter().sum())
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
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.chrome.clear()
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.appearance.poll(ctx);
        self.dashboard_window.sync_native_state(ctx, self.benchmark);
        self.dashboard_window.save_if_due(ctx);
        self.chrome.connected = self.snapshot.is_some()
            && !self.snapshot_saved
            && !self.hub_stale
            && self.collection_error.is_none();
        if let Some(presentation) = self.chrome.sync(
            ctx,
            frame,
            &self.tray,
            self.appearance.background(),
            self.appearance.glass_tint_alpha(),
        ) && self.benchmark
        {
            emit_benchmark(BenchmarkEvent::MainWindowBackground {
                presentation,
                alpha: self.chrome.background_alpha(),
            });
        }
        self.currency.poll(ctx);
        self.release_check.poll();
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
        self.sync_popover(ctx);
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
                Update::TrayQuota(reading) if self.quota_enabled => self.quota = reading,
                Update::TrayQuota(_) => (),
                Update::HomeSessions(day, preview) => {
                    if day == Local::now().date_naive() {
                        self.home_sessions = preview.recorded.into();
                        self.session_view.set_claude_processes(preview.claude);
                    }
                }
                Update::Reset => {
                    self.reset_collection();
                    publish_hub = false;
                }
                Update::Data {
                    snapshot,
                    models,
                    archived,
                    rate,
                } => {
                    self.live_models = models
                        .filter(|(prices, _)| self.collector.is_current_price(*prices))
                        .map(|(_, models)| models);
                    self.follow_today();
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
                    self.collection_error = None;
                    publish_hub = true;
                    let archived = archived.map(|day| *day);
                    self.snapshot = Some(snapshot);
                    self.activity_view.update_today(archived);
                    self.dashboard_window.activity.update_today(archived);
                    self.dashboard_window.invalidate_activity_frame();
                    self.snapshot_saved = false;
                    self.message = None;
                }
                Update::Cached(snapshot) => {
                    self.dashboard_window.invalidate_activity_frame();
                    self.snapshot = Some(snapshot);
                    self.snapshot_saved = true;
                    self.message = Some("Refreshing usage…");
                }
                Update::History {
                    history,
                    reconciled,
                    retained_days,
                } => {
                    self.dashboard_window.invalidate_activity_frame();
                    publish_hub = true;
                    self.history = Some(history);
                    self.history_error = None;
                    self.history_reconciled = reconciled;
                    self.retained_history_days = retained_days;
                    self.hub_session_days = None;
                    self.trends.reported_models = None;
                }
                Update::HistoryError(message) => {
                    self.history_error = Some(message);
                    publish_hub |= self.hub_session_days.take().is_some();
                }
                Update::Notice(notice) => self.collection_notice = notice,
                Update::FullScan(outcome) => {
                    self.collection_settings.scan_finished(outcome);
                    if self.benchmark {
                        emit_benchmark(BenchmarkEvent::FullScan { outcome });
                    }
                }
                Update::ArchiveCleared(cleared) => {
                    self.collection_settings.archive_cleared(cleared);
                    if self.benchmark {
                        emit_benchmark(BenchmarkEvent::ArchiveCleared { cleared });
                    }
                }
                Update::HubSessionDays(day, rows) => {
                    self.hub_session_days = Some((day, rows));
                    publish_hub = true;
                }
                Update::HubTitles(epoch, names) => {
                    if self.hub_title_owner.is_some()
                        && epoch == self.hub_title_epoch
                        && self.hub_title_names != names
                    {
                        self.hub_title_names = names;
                        self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
                    }
                }
                Update::Detail {
                    surface: DetailSurface::Main,
                    revision,
                    result,
                } => {
                    if revision == self.detail_revision {
                        if self.dashboard_window.shows_activity()
                            && self.dashboard_window.shares_detail(self.detail_view)
                        {
                            self.dashboard_window.invalidate_activity_frame();
                        }
                        match result {
                            Ok(DetailReport::Sessions(index)) => {
                                let retained = index.rows.iter().filter(|row| row.is_retained());
                                self.collection_settings.count_retained(retained.count());
                                self.session_view.update(Ok(index))
                            }
                            Ok(DetailReport::Projects(report)) => {
                                self.project_view.update(Ok(report))
                            }
                            Ok(DetailReport::DashboardWork(_)) => (),
                            Ok(DetailReport::Activity(report)) => {
                                self.activity_view.update(report);
                            }
                            Ok(DetailReport::ModelTrends { report, activity }) => {
                                if let Some(activity) = activity {
                                    self.activity_view.update(activity);
                                }
                                self.model_trends = Some(Arc::new(report));
                                self.model_trends_error = None;
                                self.trends.reported_models = None;
                            }
                            Err(error) => match self.detail_view {
                                Some(DetailView::Sessions) => self.session_view.update(Err(error)),
                                Some(DetailView::Projects(_)) => {
                                    self.project_view.update(Err(error))
                                }
                                Some(DetailView::Activity) => {
                                    self.activity_view.fail(error);
                                }
                                Some(DetailView::ModelTrends { extended, .. }) => {
                                    self.model_trends_error = Some(error);
                                    if self.page == Page::Dashboard
                                        && self.dashboard_tab == DashboardTab::Overview
                                    {
                                        self.model_trends = None;
                                    }
                                    if extended {
                                        self.activity_view.fail(error);
                                    }
                                    if let Some(report) = &mut self.model_trends {
                                        Arc::make_mut(report).clear_pricing();
                                    }
                                }
                                Some(DetailView::DashboardWork(_)) | None => (),
                            },
                        }
                    }
                }
                Update::Detail {
                    surface: DetailSurface::Dashboard,
                    revision,
                    result,
                } => {
                    self.dashboard_window.accept(revision, result);
                }
                Update::Detail {
                    surface: DetailSurface::DashboardWork,
                    revision,
                    result,
                } => {
                    self.dashboard_window.accept_work(revision, result);
                }
                Update::Turns { revision, result } => {
                    if self.session_view.turn_revision == revision {
                        if self.benchmark {
                            match &result {
                                Ok(turns) => emit_benchmark(BenchmarkEvent::Turns {
                                    rows: turns.rows.clone(),
                                    groups: turns
                                        .groups
                                        .iter()
                                        .map(|group| group.replies.len())
                                        .collect(),
                                    reply_counts: turns
                                        .groups
                                        .iter()
                                        .map(|group| group.reply_count)
                                        .collect(),
                                    complete: turns.complete,
                                }),
                                Err(WSL_STOPPED) => emit_benchmark(BenchmarkEvent::TurnsStopped),
                                Err(_) => (),
                            }
                        }
                        self.session_view
                            .prompts
                            .keep_expanded_after(result.as_ref().ok());
                        self.session_view.turns = Some(result);
                    }
                }
                Update::Lifetime(revision, result) if self.collector.is_current_price(revision) => {
                    // A scan interrupted by new usage cannot follow Today. The report
                    // already shown can, so it stays until a clean scan or a new day.
                    if result.as_ref().is_ok_and(|report| report.today.is_none())
                        && self.lifetime_follows().is_some()
                    {
                        continue;
                    }
                    self.dashboard_window.invalidate_activity_frame();
                    publish_hub |= self.lifetime.is_some() || result.is_ok();
                    self.lifetime_reconciled = result.is_ok();
                    self.lifetime_error = result.as_ref().err().copied();
                    (self.lifetime, self.lifetime_today, self.lifetime_overview) = result
                        .map_or((None, None, None), |report| {
                            (Some(report.models), report.today, report.overview)
                        });
                    // Usage may have changed since the displayed Today was read.
                    if let Some(known) = self.lifetime_follows() {
                        self.lifetime_reconciled = known;
                    }
                }
                Update::RecentModels(revision, result)
                    if self.collector.is_current_price(revision) =>
                {
                    let interrupted = result.as_ref().is_ok_and(|scan| {
                        self.recent_models
                            .as_ref()
                            .is_some_and(|current| current.outprices(scan))
                    });
                    if interrupted && self.recent_follows().is_some() {
                        continue;
                    }
                    publish_hub |= self.recent_models.is_some() || result.is_ok();
                    self.recent_reconciled = result.is_ok();
                    (self.recent_models, self.recent_models_error) = match result {
                        Ok(report) => (Some(report), None),
                        Err(message) => (None, Some(message)),
                    };
                    if let Some(known) = self.recent_follows() {
                        self.recent_reconciled = known;
                    }
                }
                Update::Lifetime(..) | Update::RecentModels(..) => {}
                Update::PriceRefresh(result) => {
                    self.refreshing_prices = false;
                    if result.is_ok() {
                        self.live_models = None;
                        self.invalidate_detail_pricing();
                    }
                    self.price_message = Some(match result {
                        Ok(()) => "Pricing catalogs refreshed.",
                        Err(message) => message,
                    });
                }
                Update::Error(message) => {
                    self.message = Some(message);
                    self.collection_error = Some(message);
                    if !self.hub_stale && self.hub_observed_at.is_some() {
                        self.dashboard_window.invalidate_activity_frame();
                        self.hub_stale = true;
                        publish_hub = true;
                    }
                }
            }
        }
        self.poll_support_report();
        if let Some(settings) = &mut self.android_sync {
            publish_hub |= settings.poll(ctx, &mut self.hub);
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
                    if self.popover.hidden_by_this_click() {
                        continue;
                    }
                    let minimized = ctx.input(|input| input.viewport().minimized == Some(true));
                    if self.visible && !minimized {
                        self.set_visible(ctx, false);
                    } else if self.settings.keeps_subscription_form(self.page, self.page)
                        && self.billing.lock().expect("Billing").plan_form_open()
                    {
                        self.set_visible(ctx, true);
                    } else {
                        self.open_home(ctx);
                    }
                }
                Action::Show => self.open_home(ctx),
                Action::MoveBubble(position) => self.bubble.move_to(position),
                Action::Reveal => self.set_visible(ctx, true),
                Action::PreviewBubble(bounds) => self.preview_from_bubble(ctx, bounds),
                Action::CollectionChange(change) => self.change_collection(change, ctx),
                Action::Settings
                | Action::SettingsGeneral
                | Action::SettingsTray
                | Action::SettingsColors(_)
                | Action::SettingsSection(_)
                | Action::SettingsStatus
                | Action::SettingsWindow(_) => {
                    match action {
                        Action::SettingsWindow(section) => self.settings.open_window(section),
                        Action::SettingsSection(section) => self.settings.open(section),
                        Action::SettingsStatus => {
                            self.workspace_views.select(Page::ProviderStatus);
                            self.settings.open(settings::Section::Main);
                        }
                        Action::SettingsColors(vendors) => {
                            self.settings.open(settings::Section::Appearance);
                            self.appearance.show_colors(vendors);
                        }
                        _ => {}
                    }
                    if matches!(action, Action::SettingsGeneral) {
                        self.settings.open_general();
                    }
                    if matches!(action, Action::SettingsTray) {
                        self.settings.open_window(settings::WindowSection::Tray);
                        self.tray.restore_display_check();
                    }
                    self.set_page(Page::Settings, ctx);
                    self.set_visible(ctx, true);
                }
                Action::SyncMethod(method, port) => self.benchmark_sync(method, port, ctx),
                Action::TrayDisplay(layout) => {
                    if self.tray.apply_display(layout) {
                        self.sync_quota_sources();
                    }
                }
                Action::Tools | Action::Models => {
                    let page = if matches!(action, Action::Tools) {
                        Page::Tools
                    } else {
                        Page::Models
                    };
                    self.set_page(page, ctx);
                    self.set_visible(ctx, true);
                }
                Action::TrayDock(shortcut) => {
                    match self.edge_dock.apply_shortcut(shortcut) {
                        Ok(true) => self.sync_quota_sources(),
                        Ok(false) => (),
                        Err(_) => {
                            self.settings.open_window(settings::WindowSection::EdgeDock);
                            self.set_page(Page::Settings, ctx);
                            self.set_visible(ctx, true);
                        }
                    }
                    self.tray.sync_dock(&self.edge_dock);
                }
                Action::TrayWindow(mode) => {
                    let previous = self.tray.presence();
                    let next = tray::Presence {
                        tray_only: mode.is_none(),
                        ..previous
                    };
                    let saved = self.tray.set_presence(next);
                    if !saved {
                        self.settings.open_window(settings::WindowSection::Tray);
                    }
                    let applied = mode.is_none_or(|mode| self.chrome.set_window_mode(ctx, mode));
                    if !applied {
                        self.settings.open_window(settings::WindowSection::Main);
                    }
                    self.sync_tray_presence(ctx, previous);
                    if !saved || !applied {
                        self.set_page(Page::Settings, ctx);
                    }
                    if mode.is_some() || !saved {
                        self.set_visible(ctx, true);
                    }
                }
                Action::Sessions => {
                    self.hub_receiver.local_sessions();
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                }
                Action::CodexLimits | Action::ClaudeLimits => {
                    let page = if matches!(action, Action::CodexLimits) {
                        Page::CodexLimits
                    } else {
                        Page::ClaudeLimits
                    };
                    if self.page == page
                        && let Some(limits) = self.limits(page)
                    {
                        limits.refresh(ctx);
                    }
                    self.set_page(page, ctx);
                    self.set_visible(ctx, true);
                }
                Action::CodexAccount(action)
                    if self.benchmark && self.page == Page::CodexLimits && self.visible =>
                {
                    self.codex_limits.benchmark_account(action, ctx);
                }
                Action::CodexAccount(_) => (),
                Action::CodexProxy(saved)
                    if self.benchmark && self.page == Page::CodexLimits && self.visible =>
                {
                    self.codex_limits.benchmark_proxy(saved, ctx);
                }
                Action::CodexProxy(_) => (),
                Action::ProviderStatus => {
                    self.set_page(Page::ProviderStatus, ctx);
                    self.set_visible(ctx, true);
                }
                Action::CheckProviderStatus => {
                    if self.visible && self.page == Page::ProviderStatus {
                        self.provider_status.check(ctx);
                    }
                }
                Action::DiscordSharing(enabled) => self.discord.fixture_sharing(enabled),
                Action::Plugins => {
                    self.set_page(Page::Plugins, ctx);
                    self.set_visible(ctx, true);
                    self.report_plugins_after_draw = true;
                }
                Action::SupportReport => {
                    self.settings.open_general();
                    self.set_page(Page::Settings, ctx);
                    self.support_report
                        .generate(ctx, self.collection_settings.config());
                }
                Action::Language(choice) if self.benchmark => {
                    self.settings.open_general();
                    self.language.choose(choice, ctx);
                    self.set_page(Page::Settings, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Language(_) => {}
                Action::PluginCommand(command)
                    if self.visible
                        && if command.edits_settings() {
                            self.page == Page::Settings && self.settings.is_plugins()
                        } else {
                            self.page == Page::Plugins
                        } =>
                {
                    if let Some(PluginPageAction::Settings) = self.plugins.command(command, ctx) {
                        self.open_plugin_settings(ctx);
                    }
                    self.report_plugins_after_draw = true;
                }
                Action::PluginCommand(_) => {}
                Action::Subscriptions(day, draft) => {
                    self.billing
                        .lock()
                        .expect("Billing")
                        .plans
                        .benchmark(day, draft);
                    self.set_page(Page::Subscriptions, ctx);
                    self.set_visible(ctx, true);
                }
                Action::TopUps(day, record) => {
                    self.billing
                        .lock()
                        .expect("Billing")
                        .top_ups
                        .benchmark(day, record);
                    self.set_page(Page::TopUps, ctx);
                    self.set_visible(ctx, true);
                }
                Action::SearchSessions(query) => {
                    self.hub_receiver.local_sessions();
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                    self.session_view.search.query = query;
                    self.session_view.range = SessionRange::AllDates;
                    self.session_view.tool = None;
                    self.session_view.selected = None;
                    self.session_view.selected_claude_process = None;
                    self.session_view.search.focus = true;
                    self.session_view.filtered_day = None;
                    self.session_view.reset_scroll = true;
                }
                Action::InspectSessionActivity => {
                    if self.benchmark
                        && self.page == Page::Sessions
                        && !self.hub_receiver.remote_sessions()
                        && !self.session_view.in_details()
                    {
                        self.session_view.report_activity = true;
                    }
                }
                Action::OpenSession(query) => {
                    self.hub_receiver.local_sessions();
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                    self.session_view.search.query = query;
                    self.session_view.range = SessionRange::AllDates;
                    self.session_view.tool = None;
                    self.session_view.filtered_day = None;
                    self.session_view.reset_scroll = true;
                    self.session_view.select_first = true;
                }
                Action::ConnectHub(address, secret) => {
                    self.hub_receiver.benchmark(address, secret, ctx)
                }
                Action::DisconnectHub => self.hub_receiver.disconnect(),
                Action::SavedHub(command) => self.hub_receiver.benchmark_profiles(command, ctx),
                Action::RemoveHubDevice(device) => self.hub_receiver.remove_remote(device),
                Action::HubHistory(first, through) => {
                    self.hub_receiver.benchmark_history(first, through)
                }
                Action::HubProjects(range) => self.hub_receiver.benchmark_projects(range),
                Action::HubSessions(selection) => {
                    self.hub_receiver.benchmark_sessions(selection);
                    self.set_page(Page::Sessions, ctx);
                    self.set_visible(ctx, true);
                }
                Action::HubSharedSettings(command) => self.hub_receiver.benchmark_shared(command),
                Action::HubCodexLabel(label) => {
                    if let Some(key) = self.codex_limits.verified_presentation_key(Utc::now()) {
                        self.hub_receiver.benchmark_account_label(key, &label);
                    }
                }
                Action::ToolAccounts(fixture) if self.benchmark => {
                    self.set_page(Page::ToolLimits, ctx);
                    self.set_visible(ctx, true);
                    self.tool_limits.benchmark_accounts(&fixture);
                }
                Action::HubToolLabel(row, label)
                    if self.benchmark && self.page == Page::ToolLimits =>
                {
                    if let Some(identity) = self.tool_limits.benchmark_identity(row) {
                        self.hub_receiver.benchmark_provider_label(
                            identity.provider,
                            &identity.key,
                            &label,
                        );
                    }
                }
                Action::ToolAccounts(_) | Action::HubToolLabel(_, _) => {}
                Action::OpenDashboardWindow => {
                    self.open_dashboard_window(ctx);
                }
                Action::CloseDashboardWindow => {
                    self.dashboard_window.close(ctx, self.benchmark);
                    self.sync_detail_visibility(ctx);
                }
                Action::MinimizeDashboardWindow => {
                    if self.dashboard_window.shown() {
                        ctx.send_viewport_cmd_to(
                            dashboard_window::id(),
                            ViewportCommand::Minimized(true),
                        );
                        ctx.request_repaint_of(egui::ViewportId::ROOT);
                    }
                }
                Action::DashboardWindowRange(period) => {
                    self.dashboard_window.set_period(ctx, period);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardDevice(index) => self.dashboard_window.select_device(ctx, index),
                Action::DashboardFollowMain(follow) => {
                    self.dashboard_window.set_follow_main(ctx, follow);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardToggleRange(period) => {
                    self.dashboard_window.toggle_range(ctx, period);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardMainRangesFixture(fixture) => {
                    if self.home_settings.apply_date_fixture(fixture).is_ok() {
                        self.period = self.home_settings.visible_range(self.period);
                        self.sync_detail_visibility(ctx);
                    }
                }
                Action::DashboardWindowTab(pane) => {
                    self.dashboard_window.set_pane(ctx, pane);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardActivityStage(stage) => {
                    self.dashboard_window.set_activity_stage(ctx, stage);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardActivityMetric(metric) => {
                    self.dashboard_window.set_activity_metric(ctx, metric)
                }
                Action::DashboardActivityDay(day) => self.dashboard_window.activity_pick(ctx, day),
                Action::DashboardSkyline(control) => {
                    self.dashboard_window.skyline_command(ctx, control)
                }
                Action::DashboardCalendar(control) => {
                    let today = self.billing.lock().expect("Billing").top_ups.today();
                    self.dashboard_window.calendar_control(ctx, today, control);
                }
                Action::DashboardBillingChart(control) => {
                    self.dashboard_window.billing_chart_control(ctx, control)
                }
                Action::DashboardVelocity(enabled) => {
                    self.dashboard_window.set_show_velocity(ctx, enabled);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardDisplayMode(mode) => {
                    self.dashboard_window.set_display_mode(ctx, mode);
                }
                Action::DashboardBackground(background) => {
                    self.dashboard_window.set_background(ctx, background);
                }
                Action::DashboardFlowAnimation(animation) => {
                    self.dashboard_window.set_flow_animation(ctx, animation);
                }
                Action::DashboardFlowHover(enabled) => {
                    self.dashboard_window.set_flow_hover(ctx, enabled);
                }
                Action::DashboardWindowSettings(page) => {
                    self.dashboard_window.benchmark_settings_page(ctx, page);
                }
                Action::DashboardLimitsVisible(enabled) => {
                    self.dashboard_window.set_show_limits(ctx, enabled);
                    self.sync_quota_demand();
                }
                Action::DashboardLimitsHighlight(enabled) => {
                    self.dashboard_window.set_highlight_limits(ctx, enabled);
                }
                Action::DashboardLimitsOrder(preferred) => self
                    .dashboard_window
                    .set_limit_provider_order(ctx, preferred),
                Action::DashboardLimitsRestartCollector => self.restart_collection(ctx, false),
                Action::DashboardRibbon(grouping) => {
                    self.dashboard_window.set_ribbon_grouping(ctx, grouping);
                }
                Action::DashboardWindowTrendControls(controls) => {
                    self.dashboard_window
                        .apply_benchmark_controls(ctx, controls);
                    self.sync_detail_visibility(ctx);
                }
                Action::DashboardWindowTrends(query) => {
                    self.dashboard_window.set_trends(query);
                    self.dashboard_window
                        .watch(&self.collector, self.detail_view);
                }
                Action::ObserveDashboardWindow(observation) => {
                    self.dashboard_window
                        .observe(ctx, observation, self.benchmark);
                    self.sync_detail_visibility(ctx);
                }
                Action::NavigateFromDashboardWindow(destination) => {
                    self.open_from_overview(ctx, Some(destination));
                    self.set_visible(ctx, true);
                }
                Action::Dashboard(period) => {
                    if let Some(period) = period {
                        self.trends = dashboard_trends::View::default();
                        self.dashboard_tab = DashboardTab::Trends;
                        self.trends.set_query(dashboard_trends::Query {
                            period,
                            ..Default::default()
                        });
                    } else {
                        self.dashboard_tab = DashboardTab::Overview;
                    }
                    self.trends.reported_dashboard = None;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Overview(period) => {
                    self.dashboard_tab = DashboardTab::Overview;
                    self.dashboard_overview_period = period;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::ModelTrends(period, extended) => {
                    self.trends = dashboard_trends::View::default();
                    self.dashboard_tab = DashboardTab::Trends;
                    self.trends.set_query(dashboard_trends::Query {
                        period,
                        breakdown: TrendBreakdown::Model,
                        extended,
                        ..Default::default()
                    });
                    self.trends.reported_models = None;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Activity => {
                    self.dashboard_tab = DashboardTab::Activity;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Projects(range) => {
                    self.project_view.range = range;
                    self.set_page(Page::Projects, ctx);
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
                Action::Quit => self.quit(ctx),
            }
        }
        self.dashboard_window
            .sync_display_mode(ctx, frame_window(frame), self.benchmark);
        self.dashboard_window.sync_background(
            ctx,
            frame_window(frame),
            self.chrome.window_background(),
            self.appearance.glass_tint_alpha(),
            self.benchmark,
        );
        let visible_status = self.visible
            && !self.quitting
            && self.page == Page::ProviderStatus
            && ctx.input(|input| input.viewport().minimized != Some(true));
        if self.provider_status.update(ctx, visible_status) && self.benchmark {
            emit_benchmark(BenchmarkEvent::ProviderStatus {
                status: self.provider_status.evidence(),
            });
        }
        if self.plugins.poll(ctx) {
            self.report_plugins_after_draw = true;
        }
        self.hub_receiver.poll(
            ctx,
            self.visible && self.page == Page::Sessions,
            self.benchmark,
        );
        if self.dashboard_window.reading() {
            let hosted = self.hub.as_ref().map(|hub| hub.address);
            self.dashboard_window.sync_devices(
                ctx,
                self.hub_receiver.dashboard_devices(hosted),
                self.hub.as_ref(),
            );
        }
        self.share_hub_usage();
        let finishing_cli = self.quitting && self.tool_limits.finishing_on_quit(ctx);
        if self.quitting && !self.export.in_progress() && !finishing_cli {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            let show_icon = self.tray.presence().show_icon;
            if !self.quitting && (show_icon || self.dashboard_window.shown()) {
                self.set_visible(ctx, false);
                self.quit_after_dashboard = !show_icon;
            } else if !self.quitting {
                self.quit(ctx);
            }
        } else if self.quit_after_dashboard && !self.quitting && !self.dashboard_window.shown() {
            self.quit(ctx);
        }
        if !self.quitting && self.export.schedule_enabled() {
            let freshness = self.usage_freshness();
            self.export.check_schedule(
                UsageView::current(
                    Local::now().date_naive(),
                    self.snapshot.as_ref(),
                    self.history.as_ref(),
                    self.recent_models.as_ref(),
                    self.lifetime.as_ref(),
                ),
                freshness,
                ctx,
            );
        }
        self.sync_detail_visibility(ctx);
        self.dashboard_window
            .sync_claude_limits(ctx, self.limit_settings.saved().claude);
        if !self.quitting
            && self.view_visible(ctx)
            && let Some(limits) = self.limits(self.page)
        {
            limits.refresh_when_due(ctx);
        }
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
        let discord_today = (self.discord.enabled() && !self.quitting)
            .then(|| self.discord_today())
            .flatten();
        if self.discord.update(ctx, discord_today) && self.benchmark {
            emit_benchmark(BenchmarkEvent::Discord {
                status: self.discord.evidence(),
            });
        }
        let snapshot = self
            .snapshot
            .as_ref()
            .filter(|_| !self.snapshot_saved && !self.hub_stale);
        let overview_period = (self.page == Page::Dashboard
            && self.dashboard_tab == DashboardTab::Overview
            && self.detail_view.is_some())
        .then_some(self.dashboard_overview_period);
        let window_period = self.dashboard_window.local_accounting_period();
        let overview_ranges = [overview_period, window_period].into_iter().flatten();
        self.collector.watch_model_counts(
            ModelWatch::Off
                .with_recent(
                    overview_ranges
                        .clone()
                        .any(|period| period != Period::AllTime),
                )
                .with_lifetime(
                    overview_ranges
                        .into_iter()
                        .any(|period| period == Period::AllTime),
                ),
        );
        let usage = || {
            UsageView::current(
                Local::now().date_naive(),
                snapshot,
                self.history
                    .as_ref()
                    .filter(|_| self.history_reconciled && self.history_error.is_none()),
                self.recent_models.as_ref(),
                self.lifetime.as_ref().filter(|_| self.lifetime_reconciled),
            )
        };
        // A pinned or tray-only window never collapses into the bubble.
        let collapsible = !self.tray.presence().tray_only
            && self.chrome.window_mode() != chrome::WindowMode::Desktop;
        self.bubble.update(ctx, currency, collapsible, || {
            let mut readout = usage();
            if !self.recent_reconciled {
                readout.recent = None;
            }
            readout
        });
        self.edge_dock
            .update(ctx, currency, self.appearance.text_size(), || {
                (
                    snapshot,
                    self.recent_models.as_ref().map(|reports| &reports.today),
                    self.quota,
                )
            });
        if self.tray.update(ctx, currency, self.quota, usage) && self.benchmark {
            emit_benchmark(BenchmarkEvent::TrayReadouts {
                rows: self.tray.rows.clone(),
            });
        }
        self.publish_dashboard_window(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.dashboard_window.declare(ui.ctx(), self.benchmark);
        self.plugins.begin_frame();
        self.appearance
            .zoom_shortcuts(ui.ctx(), self.shortcuts.is_recording());
        if std::mem::take(&mut self.tray_start) {
            // eframe shows the root after its first paint. Hide it on the next pass.
            self.hide_after_frame = true;
            ui.ctx().request_repaint();
            return;
        }
        if !self.visible {
            return;
        }
        self.appearance.poll_background(ui.ctx());
        let palette = Palette::workspace(ui);
        let background_rect = ui.available_rect_before_wrap();
        let previous_mode = self.chrome.window_mode();
        egui::Frame::new()
            .fill(self.chrome.background(palette))
            .inner_margin(egui::Margin {
                left: 14,
                right: 14,
                top: 12,
                bottom: 0,
            })
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                if self.chrome.window_background() != dashboard_backdrop::Background::Solid {
                    self.appearance
                        .paint_background(ui, background_rect, palette);
                }
                palette.workspace_style(ui, true);
                if matches!(self.page, Page::Usage | Page::Tools | Page::Models) {
                    let order = self.home_settings.date_tabs();
                    self.period = self.home_settings.visible_range(self.period);
                    let mut remembered = None;
                    if order.is_empty() {
                        let middle = usage_middle(self.period, self.home_settings.middle_range());
                        let width = usage_dates_width(ui, middle);
                        self.chrome.home_header(ui, width, |ui| {
                            remembered = usage_dates(
                                ui,
                                &mut self.period,
                                self.home_settings.middle_range(),
                            );
                        });
                    } else {
                        let width = custom_date_tabs_width(ui, order);
                        self.chrome.home_header(ui, width, |ui| {
                            custom_date_tabs(ui, &mut self.period, order);
                        });
                    }
                    if let Some(period) = remembered {
                        const SAVE_ERROR: &str = "Could not remember the date range.";
                        if self.home_settings.remember_middle_range(period).is_err() {
                            self.message = Some(SAVE_ERROR);
                        } else if self.message == Some(SAVE_ERROR) {
                            self.message = None;
                        }
                    }
                    ui.add_space(16.0);
                } else if self.page == Page::Projects {
                    self.project_view.date_header(ui, &mut self.chrome);
                    ui.add_space(16.0);
                } else if self.page == Page::CodexLimits {
                    let width = home_dates_width(ui);
                    self.chrome
                        .home_header(ui, width, |ui| home_dates(ui, &mut self.period));
                    ui.add_space(16.0);
                } else if self.page == Page::Sessions && !self.hub_receiver.remote_sessions() {
                    self.session_view.date_header(ui, &mut self.chrome);
                    ui.add_space(16.0);
                } else if self.page == Page::Dashboard && dashboard::inline_header(ui) {
                    self.chrome.dashboard_header(ui, |ui| {
                        if self.dashboard_tab == DashboardTab::Overview {
                            dashboard::ranges(ui, &mut self.dashboard_overview_period);
                        }
                        dashboard::tabs(ui, &mut self.dashboard_tab);
                    });
                    ui.add_space(5.0);
                } else {
                    self.chrome.header(ui);
                    ui.add_space(5.0);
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
                    Page::Tools => {
                        self.tools_usage_ui(ui);
                        return;
                    }
                    Page::Models => {
                        self.model_usage_ui(ui);
                        return;
                    }
                    page @ (Page::CodexLimits | Page::ClaudeLimits) => {
                        self.workspace_navigation(ui, page);
                        if self.page == page {
                            if page == Page::ClaudeLimits {
                                ui.horizontal(|ui| {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            for (period, label) in [
                                                (Period::AllTime, Text::Total),
                                                (Period::Month, Text::Month),
                                                (Period::Today, Text::Day),
                                            ] {
                                                ui.selectable_value(
                                                    &mut self.period,
                                                    period,
                                                    desktop_locale::text(ui, label),
                                                );
                                            }
                                        },
                                    );
                                });
                                ui.add_space(12.0);
                            }
                            if page == Page::CodexLimits
                                && !matches!(
                                    self.period,
                                    Period::Today | Period::Month | Period::AllTime
                                )
                            {
                                ui.small(desktop_locale::text(ui, self.period.title()));
                            }
                            self.workspace_total(ui);
                            ui.add_space(10.0);
                            let limits = if page == Page::CodexLimits {
                                &mut self.codex_limits
                            } else {
                                &mut self.claude_limits
                            };
                            let received = limits.poll(self.benchmark);
                            if page == Page::CodexLimits {
                                let now = Utc::now();
                                let quota = if self.quitting
                                    || ui.input(|input| input.viewport().minimized == Some(true))
                                {
                                    None
                                } else {
                                    limits.quota_reading(now)
                                };
                                if received {
                                    self.plugins.observe_quota(quota, now);
                                    self.report_plugins_after_draw = true;
                                } else if quota.is_none() {
                                    self.plugins.close_quota_alert();
                                }
                                self.plugins.show_quota_alert(ui);
                            }
                            limits.ui(ui, self.benchmark, &mut self.hub_receiver);
                        }
                        return;
                    }
                    Page::ToolLimits => {
                        self.workspace_navigation(ui, Page::ToolLimits);
                        if self.page == Page::ToolLimits {
                            self.tool_limits.ui(
                                ui,
                                !self.benchmark && !self.quitting,
                                &mut self.hub_receiver,
                                self.benchmark,
                            );
                        }
                        return;
                    }
                    Page::ProviderStatus => {
                        self.workspace_navigation(ui, Page::ProviderStatus);
                        if self.page == Page::ProviderStatus {
                            self.provider_status.page(ui);
                        }
                        return;
                    }
                    Page::Plugins => {
                        self.workspace_navigation(ui, Page::Plugins);
                        if self.page == Page::Plugins {
                            match self.plugins.page(ui) {
                                Some(PluginPageAction::Settings) => {
                                    self.open_plugin_settings(ui.ctx())
                                }
                                Some(PluginPageAction::Choose) => {
                                    if let Some(path) = desktop_plugins::choose_windows(
                                        frame_window(frame).unwrap_or_default(),
                                    ) {
                                        self.plugins.review(path, ui.ctx());
                                    }
                                }
                                None => {}
                            }
                        }
                        return;
                    }
                    Page::Dashboard => {
                        self.dashboard_ui(ui);
                        return;
                    }
                    Page::Projects => {
                        self.projects_ui(ui);
                        return;
                    }
                    Page::Subscriptions => {
                        self.workspace_navigation(ui, Page::Subscriptions);
                        if self.page == Page::Subscriptions {
                            self.billing
                                .lock()
                                .expect("Billing")
                                .plans
                                .ui(ui, self.currency.billing_rates());
                        }
                        return;
                    }
                    Page::TopUps => {
                        self.workspace_navigation(ui, Page::TopUps);
                        if self.page == Page::TopUps {
                            let mut billing = self.billing.lock().expect("Billing");
                            let billing::Billing { plans, top_ups } = &mut *billing;
                            let today = top_ups.today();
                            let costs = self.top_up_usage_costs(today);
                            top_ups.ui(ui, today, plans, self.currency.billing_rates(), costs);
                        }
                        return;
                    }
                    Page::Usage => (),
                }
                self.home_ui(ui);
            });
        detail_tokens::finish_frame(ui.ctx());
        if self.chrome.window_mode() != previous_mode {
            self.tray.sync_window_mode(self.chrome.window_mode());
        }
        if std::mem::take(&mut self.report_plugins_after_draw) {
            self.report_plugins();
        }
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

fn format_rate(value: f64) -> String {
    if value > 0.0 && value < 0.1 {
        "<0.1".to_owned()
    } else if value < 100.0 {
        format!("{value:.1}")
    } else {
        format_tokens(value.round() as u128)
    }
}

fn date_tab_label(period: Period, language: Language) -> String {
    match period {
        Period::Today => language.text(Text::Day).to_uppercase(),
        Period::Month => language.text(Text::Month).to_uppercase(),
        Period::AllTime => language.text(Text::Total).to_uppercase(),
        Period::Yesterday => "YDAY".into(),
        Period::Week => "WEEK".into(),
        Period::Last7 => "7D".into(),
        Period::Last30 => "30D".into(),
    }
}

fn date_tab_text(period: Period, language: Language) -> RichText {
    RichText::new(date_tab_label(period, language))
        .monospace()
        .small()
}

const DATE_TAB_WIDTH: f32 = 42.0;
const MIDDLE_DATE_TAB_WIDTH: f32 = 58.0;

fn date_tab(period: Period, selected: Period, language: Language) -> egui::Button<'static> {
    egui::Button::selectable(period == selected, date_tab_text(period, language))
        .min_size(egui::vec2(DATE_TAB_WIDTH, 22.0))
}

fn date_bar<R>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> R) -> R {
    let look = Look::of(ui);
    egui::Frame::new()
        .fill(look.overlay(0.026))
        .stroke(egui::Stroke::new(1.0, look.line(0.12)))
        .corner_radius(10)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = look.overlay(0.09);
            visuals.selection.stroke.color = look.accent;
            // The theme's own text color would win over the muted tabs.
            visuals.override_text_color = None;
            visuals.widgets.inactive.fg_stroke.color = look.muted;
            content(ui)
        })
        .inner
}

fn date_tab_width(ui: &Ui, period: Period, language: Language, minimum: f32) -> f32 {
    let text = egui::WidgetText::from(date_tab_text(period, language)).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    (text.size().x + ui.spacing().button_padding.x * 2.0).max(minimum)
}

fn custom_date_tabs_width(ui: &Ui, order: &[Period]) -> f32 {
    let language = desktop_locale::language(ui);
    order
        .iter()
        .map(|&period| date_tab_width(ui, period, language, DATE_TAB_WIDTH))
        .sum::<f32>()
        + 2.0 * order.len() as f32
        + 6.0
}

fn custom_date_tabs(ui: &mut Ui, selected: &mut Period, order: &[Period]) {
    let language = desktop_locale::language(ui);
    date_bar(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for &period in order {
                let tab = ui
                    .add(
                        date_tab(period, *selected, language).wrap_mode(egui::TextWrapMode::Extend),
                    )
                    .on_hover_text(language.text(period.title()));
                if tab.clicked() {
                    *selected = period;
                    tab.request_focus();
                }
            }
        });
    });
}

/// The width of [`usage_dates`] with its gaps and border.
fn usage_dates_width(ui: &Ui, middle: Period) -> f32 {
    let language = desktop_locale::language(ui);
    let tab = |(period, minimum)| date_tab_width(ui, period, language, minimum);
    let tabs = [
        (Period::Today, DATE_TAB_WIDTH),
        (middle, MIDDLE_DATE_TAB_WIDTH),
        (Period::AllTime, DATE_TAB_WIDTH),
    ];
    tabs.map(tab).into_iter().sum::<f32>() + 12.0
}

/// The width of [`home_dates`] with its gaps, menu button and border.
fn home_dates_width(ui: &Ui) -> f32 {
    let language = desktop_locale::language(ui);
    let tab = |period| date_tab_width(ui, period, language, DATE_TAB_WIDTH);
    let tabs = [Period::Today, Period::Month, Period::AllTime].map(tab);
    tabs.into_iter().sum::<f32>() + 34.0
}

fn usage_middle(selected: Period, remembered: Period) -> Period {
    if Period::MIDDLE.contains(&selected) {
        selected
    } else {
        remembered
    }
}

fn usage_dates(ui: &mut Ui, selected: &mut Period, remembered: Period) -> Option<Period> {
    use egui::{Key, Modifiers, Popup, SetOpenCommand};
    let language = desktop_locale::language(ui);
    let middle = usage_middle(*selected, remembered);
    date_bar(ui, |ui| {
        let day = ui
            .add(date_tab(Period::Today, *selected, language))
            .on_hover_text(language.text(Text::Today));
        if day.clicked() {
            *selected = Period::Today;
            day.request_focus();
        }
        let active = *selected == middle;
        let response = ui
            .add(
                date_tab(middle, *selected, language)
                    .min_size(egui::vec2(MIDDLE_DATE_TAB_WIDTH, 22.0)),
            )
            .on_hover_text(language.text(middle.title()));
        if response.clicked() {
            response.request_focus();
        }
        menu_chevron(ui, response.rect.right_center() - egui::vec2(7.0, 0.0));
        let menu = Popup::menu(&response);
        let open = menu.is_open();
        let down = response.has_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowDown));
        let up = response.has_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::ArrowUp));
        let escape = open && ui.input(|input| input.key_pressed(Key::Escape));
        let tab = open && ui.input(|input| input.key_pressed(Key::Tab));
        if tab {
            ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        let command = if escape || tab {
            if escape {
                response.request_focus();
            }
            Some(SetOpenCommand::Bool(false))
        } else if down || up {
            Some(SetOpenCommand::Bool(true))
        } else if response.clicked() && active {
            Some(SetOpenCommand::Toggle)
        } else {
            if response.clicked() {
                *selected = middle;
            }
            None
        };
        let focus = if down {
            Some(0)
        } else if up {
            Some(Period::MIDDLE.len() - 1)
        } else if response.clicked() && active && !open {
            Period::MIDDLE.iter().position(|&period| period == middle)
        } else {
            None
        };
        let choice = menu
            .open_memory(command)
            .show(|ui| {
                let buttons = Period::MIDDLE.map(|period| {
                    ui.selectable_label(period == middle, language.text(period.title()))
                });
                if let Some(index) = buttons.iter().position(|button| button.clicked()) {
                    ui.close();
                    response.request_focus();
                    return Some(Period::MIDDLE[index]);
                }
                let target = focus.or_else(|| {
                    let index = buttons.iter().position(|button| button.has_focus())?;
                    let delta = ui.input_mut(|input| {
                        if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                            1
                        } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                            buttons.len() - 1
                        } else {
                            0
                        }
                    });
                    (delta != 0).then_some((index + delta) % buttons.len())
                });
                if let Some(index) = target {
                    ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                    buttons[index].request_focus();
                }
                None
            })
            .and_then(|popup| popup.inner);
        if let Some(period) = choice {
            *selected = period;
        }
        let total = ui
            .add(date_tab(Period::AllTime, *selected, language))
            .on_hover_text(language.text(Text::AllTime));
        if total.clicked() {
            *selected = Period::AllTime;
            total.request_focus();
        }
        if tab {
            if ui.input(|input| input.modifiers.shift) {
                day.request_focus();
            } else {
                total.request_focus();
            }
        }
        choice
    })
}

fn home_dates(ui: &mut Ui, selected: &mut Period) {
    let language = desktop_locale::language(ui);
    date_bar(ui, |ui| {
        for period in [Period::Today, Period::Month, Period::AllTime] {
            if ui
                .add(date_tab(period, *selected, language))
                .on_hover_text(language.text(period.title()))
                .clicked()
            {
                *selected = period;
            }
        }
        let (more, _) = egui::containers::menu::MenuButton::from_button(
            egui::Button::new("").min_size(egui::vec2(20.0, 22.0)),
        )
        .ui(ui, |ui| {
            for period in [
                Period::Yesterday,
                Period::Week,
                Period::Last7,
                Period::Last30,
            ] {
                if ui
                    .selectable_value(selected, period, language.text(period.title()))
                    .clicked()
                {
                    ui.close();
                }
            }
        });
        more.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                language.text(Text::MoreDateRanges),
            )
        });
        menu_chevron(ui, more.rect.center());
    });
}

/// The footer's view button. Its chevron looks like a second button, but both open the menu.
fn view_switcher(ui: &mut Ui, icon: icons::Icon, name: &str) -> egui::Response {
    const CHEVRON: f32 = 24.0;
    let look = Look::of(ui);
    // A placeholder color lets the text follow the button state.
    let text = RichText::new(name).color(egui::Color32::PLACEHOLDER);
    let text = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (ui.available_width() * 0.52).clamp(100.0, 150.0) - CHEVRON - 38.0,
        egui::TextStyle::Body,
    );
    let size = egui::vec2(text.size().x + 38.0 + CHEVRON, 30.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let open = egui::Popup::menu(&response).is_open();
    let (fill, border, color) = if open || response.hovered() || response.has_focus() {
        let border = if response.has_focus() { 0.9 } else { 0.24 };
        (
            look.tint(look.accent, 0.08),
            look.tint(look.accent, border),
            look.text,
        )
    } else {
        (look.overlay(0.049), look.line(0.18), look.muted)
    };
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.0, border);
    painter.rect(rect, 7, fill, stroke, egui::StrokeKind::Inside);
    painter.vline(rect.right() - CHEVRON, rect.shrink(1.0).y_range(), stroke);
    let square = |x: f32, size: f32| {
        egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::Vec2::splat(size))
    };
    paint(painter, icon, square(rect.left() + 16.5, 15.0), color);
    let chevron = if open {
        icons::CHEVRON_UP
    } else {
        icons::CHEVRON_DOWN
    };
    let middle = rect.right() - CHEVRON / 2.0;
    paint(painter, chevron, square(middle, 12.0), color);
    let place = egui::pos2(rect.left() + 30.0, rect.center().y - text.size().y / 2.0);
    painter.galley(place, text, color);
    response
}

fn menu_chevron(ui: &Ui, center: egui::Pos2) {
    ui.painter().add(egui::Shape::line(
        vec![
            center + egui::vec2(-3.0, -1.0),
            center + egui::vec2(0.0, 2.0),
            center + egui::vec2(3.0, -1.0),
        ],
        egui::Stroke::new(1.0, Palette::workspace(ui).secondary),
    ));
}

fn data_card<T>(ui: &mut Ui, content: impl FnOnce(&mut Ui) -> T) -> T {
    data_card_frame(ui)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui)
        })
        .inner
}

fn data_card_frame(ui: &Ui) -> egui::Frame {
    let palette = Palette::workspace(ui);
    egui::Frame::new()
        .fill(palette.card)
        .stroke(egui::Stroke::new(
            1.0,
            palette.secondary.gamma_multiply(0.17),
        ))
        .corner_radius(9)
        .inner_margin(13)
}

fn home_summary(
    ui: &mut Ui,
    totals: ByTool<u128>,
    appearance: &appearance::Settings,
    cost: Option<CostMetric<'_>>,
) {
    let palette = Palette::workspace(ui);
    let total = totals.into_iter().sum();
    let compact = appearance.compact_token_total(total, desktop_locale::language(ui));
    token_total_with_caption(
        ui,
        Some(total),
        palette.text,
        palette.secondary,
        compact.as_deref(),
    );
    if let Some(cost) = cost {
        show_cost_metric(ui, cost);
    }
    tool_summary(ui, totals, appearance.tool_rows());
}

fn tool_summary(ui: &mut Ui, totals: ByTool<u128>, tools: ToolRows) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    ui.horizontal_wrapped(|ui| {
        let additional = Tool::ALL
            .into_iter()
            .filter(|tool| !tool.is_core() && totals[tool.index()] > 0);
        for tool in tools.visible().chain(additional) {
            let total = totals[tool.index()];
            ui.label(
                RichText::new(format!("{}  {}", tool.name(), language.count(total)))
                    .small()
                    .color(palette.tool_color(tool)),
            );
        }
    });
}

fn estimated_cost(
    report: &ModelReport,
    currency: currency::Display,
    language: Language,
) -> (String, f64, u128) {
    let total = report.tool_totals().into_iter().sum();
    let (cost, unpriced) = report.pricing_totals();
    (
        currency.localized_cost(language, cost, total, unpriced),
        cost,
        unpriced,
    )
}

/// The cost under a total is a little larger than the text around it.
fn cost_size(ui: &Ui) -> f32 {
    egui::TextStyle::Body.resolve(ui.style()).size * 12.0 / 11.0
}

/// A shown price, its amount in USD, the tokens without a price and the currency.
type CostMetric<'a> = (&'a str, f64, u128, currency::Display);

fn show_cost_metric(ui: &mut Ui, (label, usd, unpriced, currency): CostMetric<'_>) {
    let language = desktop_locale::language(ui);
    let muted = Palette::workspace(ui).secondary;
    ui.horizontal_wrapped(|ui| {
        let source = currency.source_label(language);
        let price = ui.label(RichText::new(label).size(cost_size(ui)).color(muted));
        let mut name = language.text(Text::EstimatedCost).to_owned();
        if let Some(amount) = currency.hidden_amount(language, usd) {
            name = format!("{name} · {amount}");
            price.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        }
        price.on_hover_text(format!("{name} · {source}"));
        if unpriced > 0 {
            ui.small(format!(
                "{} {}",
                language.count(unpriced),
                language.text(Text::UnpricedTokens)
            ));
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

fn report_models_period(ui: &Ui, period: Period, middle: Period, report: &ModelReport) {
    let tokens = report.tool_totals().into_iter().sum();
    let rows = report
        .models
        .values()
        .map(std::collections::BTreeMap::len)
        .sum();
    let state = (period, middle, tokens, rows);
    let id = ui.make_persistent_id("model-usage-benchmark");
    let changed = ui.data_mut(|data| {
        if data.get_temp::<(Period, Period, u128, usize)>(id) == Some(state) {
            return false;
        }
        data.insert_temp(id, state);
        true
    });
    if changed {
        emit_benchmark(BenchmarkEvent::ModelUsage {
            period,
            middle,
            tokens,
            rows,
        });
    }
}

fn show_models(
    ui: &mut Ui,
    report: &ModelReport,
    currency: currency::Display,
    query: &mut String,
    settings: &mut model_settings::Settings,
) {
    let language = desktop_locale::language(ui);
    let palette = Palette::workspace(ui);
    ui.horizontal_wrapped(|ui| {
        let width = (ui.available_width() - 120.0).max(80.0);
        ui.add(
            egui::TextEdit::singleline(query)
                .hint_text(language.text(Text::SearchModels))
                .char_limit(256)
                .desired_width(width),
        );
        let order = if settings.ranks_by_cost() {
            Text::HighestModelCost
        } else {
            Text::MostModelTokens
        };
        if ui
            .button(language.text(order))
            .on_hover_text(language.text(Text::ChangeModelRanking))
            .clicked()
        {
            settings.toggle_ranking();
        }
    });
    if let Some(error) = settings.ranking_error() {
        ui.small(error);
    }
    let models = home::model_rows::combine_models(report);
    if models.is_empty() {
        ui.small(language.text(Text::NoModelsInRange));
        return;
    }
    let price_ranking =
        settings.ranks_by_cost() && models.values().any(|usage| usage.cost_usd > 0.0);
    let rank_value = |usage: &home::model_rows::ModelTotals| {
        if price_ranking {
            usage.cost_usd
        } else {
            usage.tokens as f64
        }
    };
    let needle = query.trim().to_lowercase();
    let mut rows: Vec<_> = models
        .into_iter()
        .filter_map(|(id, usage)| {
            let label = model_label(&settings.aliases, id);
            (needle.is_empty() || label.to_lowercase().contains(&needle))
                .then_some((id, label, usage))
        })
        .collect();
    let Some(peak) = rows
        .iter()
        .map(|(_, _, usage)| rank_value(usage))
        .reduce(f64::max)
    else {
        ui.small(language.text(Text::NoMatchingModels));
        return;
    };
    rows.sort_unstable_by(|(id_a, _, a), (id_b, _, b)| {
        let tokens = b.tokens.cmp(&a.tokens);
        let order = if price_ranking {
            b.cost_usd.total_cmp(&a.cost_usd).then(tokens)
        } else {
            tokens
        };
        order.then_with(|| id_a.cmp(id_b))
    });
    let total = report.tool_totals().into_iter().sum::<u128>();
    let row_height = 2.0 * ui.text_style_height(&egui::TextStyle::Body)
        + ui.text_style_height(&egui::TextStyle::Small)
        + 22.0;
    egui::ScrollArea::vertical()
        .id_salt("model-usage")
        .show_rows(ui, row_height, rows.len(), |ui, visible| {
            for row in visible {
                let (id, label, usage) = &rows[row];
                ui.allocate_ui(egui::vec2(ui.available_width(), row_height), |ui| {
                    ui.set_min_height(row_height);
                    ui.horizontal(|ui| {
                        let share = (100.0 * usage.tokens as f64 / total.max(1) as f64).min(100.0);
                        let mode = detail_tokens::Mode::read(ui);
                        let count = mode.localized_count(usage.tokens, language);
                        let share = format!("· {share:.1}%");
                        let summary = ui.painter().layout_no_wrap(
                            format!("{count} {share}"),
                            egui::TextStyle::Body.resolve(ui.style()),
                            palette.text,
                        );
                        let title_width =
                            (ui.available_width() - summary.size().x - 14.0).max(40.0);
                        ui.add_sized(
                            [title_width, summary.size().y],
                            egui::Label::new(RichText::new(*label).strong()).truncate(),
                        )
                        .on_hover_text(*id);
                        if mode.enabled() {
                            let scope = egui::Id::unique(("model-result-count", id));
                            ui.scope_builder(egui::UiBuilder::new().scope_id(scope), |ui| {
                                mode.label(ui, RichText::new(count), || {
                                    format_tokens(usage.tokens)
                                });
                                ui.label(share);
                            });
                        } else {
                            ui.label(summary);
                        }
                    });
                    let cost = currency.localized_cost(
                        language,
                        usage.cost_usd,
                        usage.tokens,
                        usage.unpriced,
                    );
                    show_cost_metric(ui, (&cost, usage.cost_usd, usage.unpriced, currency));
                    usage_bar(ui, rank_value(usage), peak, palette.tool_color(usage.tool));
                });
            }
        });
}

fn usage_bar(ui: &mut Ui, value: f64, peak: f64, color: egui::Color32) {
    let (bar, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 4.0), egui::Sense::hover());
    let fraction = if value > 0.0 && peak > 0.0 {
        (value / peak).clamp(0.02, 1.0) as f32
    } else {
        0.0
    };
    let fill = egui::Rect::from_min_size(bar.min, egui::vec2(bar.width() * fraction, bar.height()));
    let muted = Palette::workspace(ui).secondary.gamma_multiply(0.20);
    ui.painter().rect_filled(bar, 2.0, muted);
    ui.painter().rect_filled(fill, 2.0, color);
    ui.add_space(6.0);
}

fn show_range_summary(
    ui: &mut Ui,
    days: &[ChartDay],
    totals: Option<ByTool<u128>>,
    tools: ToolRows,
) {
    let language = desktop_locale::language(ui);
    if let Some(totals) = totals {
        ui.label(
            RichText::new(format!(
                "{} {}",
                language.count(totals.into_iter().sum::<u128>()),
                language.text(Text::RangeTotal),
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
    Tool,
    Model(&'a ModelChart<'a>, &'a Aliases),
}

impl<'a> BarMode<'a> {
    fn day_total(self, i: usize, day: &ChartDay) -> Option<u128> {
        match self {
            Self::Tool => day.total(),
            Self::Model(chart, _) => day
                .tokens
                .filter(|_| !chart.incomplete_on_day(i))
                .map(|_| chart.models(i).map(|(_, total)| total).sum()),
        }
    }

    fn top_name(self, i: usize, day: &ChartDay) -> Option<&'a str> {
        match self {
            Self::Tool => {
                let counts = day.tokens?;
                Tool::ALL
                    .into_iter()
                    .zip(counts)
                    .filter(|(_, n)| *n > 0)
                    .max_by_key(|(_, n)| *n)
                    .map(|(tool, _)| tool.name())
            }
            Self::Model(chart, aliases) => chart
                .models(i)
                .max_by_key(|(_, total)| *total)
                .map(|(model, _)| model_label(aliases, model)),
        }
    }

    fn day_label(self, index: usize, day: &ChartDay, expanded: bool, language: Language) -> String {
        let mut label = day.label(language);
        if let Self::Model(chart, aliases) = self {
            let date = history_date(language, day.date);
            let Some(total) = self.day_total(index, day) else {
                return format!("{date} · {}", language.text(Text::UsageUnavailable));
            };
            label = format!(
                "{date} · {} {}",
                language.count(total),
                language.text(Text::Tokens)
            );
            let mut append = |model, tokens| {
                let model = model_label(aliases, model);
                let _ = write!(label, "\n{model} · {}", language.count(tokens));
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

fn history_date(language: Language, date: NaiveDate) -> String {
    if language == Language::English {
        date.format("%b %-d, %Y").to_string()
    } else {
        language.date(date)
    }
}

fn daily_bars(ui: &mut Ui, days: &[ChartDay], peak: u128, mode: BarMode<'_>) {
    let palette = Palette::workspace(ui);
    let language = desktop_locale::language(ui);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let axis_color = palette.secondary.gamma_multiply(0.26);
    let label_width = ui
        .painter()
        .layout_no_wrap(language.count(peak), font.clone(), palette.secondary)
        .size()
        .x;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 286.0),
        egui::Sense::hover(),
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter_at(rect);
    let plot = egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + label_width + 8.0,
            rect.top() + font.size * 0.7,
        ),
        egui::pos2(rect.right() - 3.0, rect.bottom() - font.size - 7.0),
    );
    let axis_ticks = peak.min(4) as u8;
    for tick in 0..=axis_ticks {
        let fraction = f32::from(tick) / f32::from(axis_ticks.max(1));
        let value = peak * u128::from(tick) / u128::from(axis_ticks.max(1));
        let y = plot.bottom() - plot.height() * fraction;
        painter.hline(plot.x_range(), y, egui::Stroke::new(1.0, axis_color));
        painter.text(
            egui::pos2(plot.left() - 6.0, y),
            egui::Align2::RIGHT_CENTER,
            language.count(value),
            font.clone(),
            palette.secondary,
        );
    }
    let slot = plot.width() / days.len() as f32;
    let width = (slot * 0.7).min(34.0);
    let baseline = plot.bottom();
    for (i, day) in days.iter().enumerate() {
        let x = plot.left() + slot * (i as f32 + 0.5);
        match mode.day_total(i, day) {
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
                    && let Some(counts) = day.tokens
                {
                    let mut top = bar.top();
                    for (tool, count) in Tool::ALL.into_iter().zip(counts).filter(|(_, n)| *n > 0) {
                        let bottom = (top + height * (count as f32 / n as f32)).min(bar.bottom());
                        painter.rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(bar.left(), top),
                                egui::pos2(bar.right(), bottom),
                            ),
                            2.0,
                            palette.tool_color(tool),
                        );
                        top = bottom;
                    }
                } else {
                    painter.rect_filled(bar, 2.0, palette.chart_bar);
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
            language.short_date(days[index].date),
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
            response.on_hover_text(mode.day_label(index, day, false, language));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_total_keeps_the_exact_figure_visible_in_narrow_and_wide_windows() {
        const EXACT: &str = "12,345,678";
        const APPROX: &str = "≈ 12.3M";
        let root = tempfile::tempdir().unwrap();
        crate::profile_json::write(
            &root.path().join("appearance.json"),
            &serde_json::json!({ "showCompactTokenTotal": true, "compactTokenUnits": "western" }),
        )
        .unwrap();
        let mut totals = [0; Tool::ALL.len()];
        totals[Tool::Codex.index()] = 12_345_678;
        for width in [212.5, 900.0] {
            let ctx = Context::default();
            let appearance = appearance::Settings::open(root.path(), &ctx);
            let bounds = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 230.0));
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(bounds),
                    ..Default::default()
                },
                |ui| {
                    for font in ui.style_mut().text_styles.values_mut() {
                        font.size *= 1.2;
                    }
                    home_summary(ui, totals, &appearance, None);
                },
            );
            output.textures_delta.clear();
            let rect = |label| {
                output
                    .shapes
                    .iter()
                    .find_map(|draw| {
                        let egui::epaint::Shape::Text(text) = &draw.shape else {
                            return None;
                        };
                        (text.galley.text() == label)
                            .then(|| text.galley.rect.translate(text.pos.to_vec2()))
                    })
                    .expect("token figure")
            };
            let exact = rect(EXACT);
            let compact = rect(APPROX);
            assert!(bounds.contains_rect(exact) && bounds.contains_rect(compact));
            assert!(!exact.intersects(compact));
            if width > 300.0 {
                assert!(compact.left() > exact.right());
            }
        }
    }

    #[test]
    fn models_view_ranks_tokens_and_costs_and_searches_display_aliases() {
        use crate::usage::{ModelUsage, Tokens};
        use egui::epaint::Shape;

        let codex = ModelUsage {
            tokens: Tokens {
                input: 140,
                ..Default::default()
            },
            cost_usd: 0.42,
            unpriced_tokens: 35,
        };
        let claude = ModelUsage {
            tokens: Tokens {
                input: 260,
                ..Default::default()
            },
            cost_usd: 0.17,
            unpriced_tokens: 0,
        };
        let report = ModelReport {
            day: NaiveDate::from_ymd_opt(2027, 1, 2).unwrap(),
            tools: BTreeMap::from([(Tool::Codex, codex), (Tool::Claude, claude)]),
            models: BTreeMap::from([
                (Tool::Codex, BTreeMap::from([("gpt-5.4".into(), codex)])),
                (
                    Tool::Claude,
                    BTreeMap::from([("claude-sonnet-4-6".into(), claude)]),
                ),
            ]),
        };
        let aliases = Aliases::from([
            ("gpt-5.4".into(), "Daily Codex".into()),
            ("claude-sonnet-4-6".into(), "Daily Claude".into()),
        ]);
        let root = tempfile::tempdir().unwrap();
        profile_json::write(&root.path().join("model-aliases.json"), &aliases).unwrap();
        let display = currency::Settings::open(root.path()).display();
        let unpriced_row = |model: &ModelUsage| ModelUsage {
            cost_usd: 0.0,
            unpriced_tokens: model.tokens.total(),
            ..*model
        };
        let without_prices = ModelReport {
            day: report.day,
            tools: report
                .tools
                .iter()
                .map(|(&tool, model)| (tool, unpriced_row(model)))
                .collect(),
            models: report
                .models
                .iter()
                .map(|(&tool, rows)| {
                    let rows = rows
                        .iter()
                        .map(|(id, model)| (id.clone(), unpriced_row(model)))
                        .collect();
                    (tool, rows)
                })
                .collect(),
        };

        for (query, rank_cost, priced, order) in [
            ("", false, true, &["Daily Claude", "Daily Codex"][..]),
            ("", true, true, &["Daily Codex", "Daily Claude"][..]),
            ("", true, false, &["Daily Claude", "Daily Codex"][..]),
            ("", true, true, &["Daily Codex", "Daily Claude"][..]),
            ("daily co", false, true, &["Daily Codex"][..]),
        ] {
            let ctx = Context::default();
            let mut query = query.to_owned();
            let mut settings = model_settings::Settings::open(root.path(), root.path());
            if settings.ranks_by_cost() != rank_cost {
                settings.toggle_ranking();
            }
            let mut settings = model_settings::Settings::open(root.path(), root.path());
            assert_eq!(settings.ranks_by_cost(), rank_cost);
            let report = if priced { &report } else { &without_prices };
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 550.0),
                    )),
                    ..Default::default()
                },
                |ui| show_models(ui, report, display, &mut query, &mut settings),
            );
            output.textures_delta.clear();
            let painted: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|item| match &item.shape {
                    Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            let models: Vec<_> = painted
                .iter()
                .copied()
                .filter(|line| matches!(*line, "Daily Claude" | "Daily Codex"))
                .collect();
            assert_eq!(models, order, "{painted:?}");
            assert!(painted.contains(&"140 · 35.0%"));
            let unpriced = if priced { "35" } else { "140" };
            assert!(painted.contains(&format!("{unpriced} unpriced tokens").as_str()));
            assert_eq!(painted.iter().any(|line| line.contains("0.42")), priced);
            assert_eq!(
                painted.iter().any(|line| line.contains("0.17")),
                priced && order.len() == 2
            );
            assert_eq!(painted.contains(&"260 · 65.0%"), order.len() == 2);
            assert_eq!(
                model_settings::Settings::open(root.path(), root.path()).ranks_by_cost(),
                rank_cost
            );
        }
    }

    #[test]
    fn project_selection_survives_another_dashboard_range_and_uses_the_exact_key() {
        use crate::projects::Project;

        let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let range = ProjectRange::Month;
        let report = |range, paths: [&str; 2]| {
            Box::new(ProjectReport::new(
                day,
                range,
                paths
                    .into_iter()
                    .map(|path| Project::new(Some(path.into()), "demo".into()))
                    .collect(),
                [0; Tool::ALL.len()],
            ))
        };
        let mut view = ProjectView {
            range,
            selected: Some((range, Some("fixture/west/demo".into()))),
            ..Default::default()
        };
        view.update(Ok(report(
            range,
            ["fixture/east/demo", "fixture/west/demo"],
        )));
        assert_eq!(view.selected_index(view.report.as_ref().unwrap()), Some(1));
        assert!(view.show_breakdown(day));
        assert!(!view.show_breakdown(day.succ_opt().unwrap()));
        view.update(Ok(report(
            ProjectRange::Today,
            ["fixture/east/demo", "fixture/west/demo"],
        )));
        assert_eq!(view.selected_index(view.report.as_ref().unwrap()), None);
        assert!(!view.show_breakdown(day));
        view.update(Ok(report(
            range,
            ["fixture/west/demo", "fixture/east/demo"],
        )));
        assert_eq!(view.selected_index(view.report.as_ref().unwrap()), Some(0));
        assert!(view.show_breakdown(day));
        view.search.query = "east".into();
        assert!(!view.show_breakdown(day));
        view.search.query = "WEST".into();
        assert!(view.show_breakdown(day));
    }
    use crate::history::DailyTotal;
    use crate::usage::{Session, Tokens};
    use std::sync::Arc;

    #[test]
    fn home_opens_the_exact_session_even_with_prior_filters_or_a_reused_id() {
        let session = |tool, id: &str| Session {
            tool,
            id: id.to_owned(),
            last_active_ms: None,
            tokens: Tokens::default(),
            models: BTreeMap::new(),
            projects: std::collections::BTreeSet::new(),
            local_cost: crate::usage::SessionCost::default(),
            native_total: None,
            recorded_calls: None,
        };
        let mut view = SessionView {
            tool: Some(Tool::Claude),
            search: SearchField {
                query: "another session".into(),
                ..Default::default()
            },
            range: SessionRange::Today,
            ..SessionView::default()
        };
        view.open_from_home(Some((Tool::Codex, "fixture".into())));
        assert!(view.search.query.is_empty() && view.tool.is_none());
        assert!(view.range == SessionRange::AllDates);
        view.update(Ok(SessionIndex::new(
            vec![
                session(Tool::Claude, "fixture"),
                session(Tool::Codex, "fixture-old"),
                session(Tool::Codex, "fixture"),
            ],
            BTreeMap::new(),
        )));
        assert_eq!(view.selected, Some(2));
        assert!(view.focus_details);
        view.open_from_home(Some((Tool::Codex, "gone".into())));
        view.update(Ok(SessionIndex::new(
            vec![session(Tool::Claude, "gone")],
            BTreeMap::new(),
        )));
        assert_eq!(view.selected, None);
        assert!(view.home_target_missing);
    }

    #[test]
    fn refreshing_sessions_keeps_the_selected_identity_when_positions_change() {
        let make = |id: &str, tool| Session {
            tool,
            id: id.to_owned(),
            last_active_ms: None,
            tokens: Tokens::default(),
            models: Default::default(),
            projects: Default::default(),
            local_cost: Default::default(),
            native_total: None,
            recorded_calls: None,
        };
        let mut view = SessionView::default();
        view.update(Ok(SessionIndex::new(
            vec![make("same", Tool::Codex), make("same", Tool::Claude)],
            Default::default(),
        )));
        view.selected = Some(1);
        view.update(Ok(SessionIndex::new(
            vec![make("same", Tool::Claude), make("same", Tool::Codex)],
            Default::default(),
        )));
        assert_eq!(view.selected, Some(0));
        view.update(Ok(SessionIndex::new(
            vec![make("same", Tool::Codex)],
            Default::default(),
        )));
        assert_eq!(view.selected, None);
    }

    #[test]
    fn window_controls_fit_on_one_row_at_largest_text() {
        let ctx = Context::default();
        let mut heights = Vec::new();
        let mut chrome = chrome::Chrome::default();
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
                    chrome.header(ui);
                    heights.push(ui.next_widget_position().y - start);
                },
            );
            output.textures_delta.clear();
        }
        assert!((heights[0] - heights[1]).abs() < 1.0);
        assert!(heights[0] < 70.0);
    }

    #[test]
    fn home_and_dashboard_controls_fit_in_both_themes() {
        use egui::epaint::Shape;

        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            for (width, height) in [(340.0, 390.0), (900.0, 700.0)] {
                let viewport =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
                let ctx = Context::default();
                ctx.set_theme(match theme {
                    egui::Theme::Light => egui::ThemePreference::Light,
                    egui::Theme::Dark => egui::ThemePreference::Dark,
                });

                let mut selected = Period::Month;
                let mut tab = DashboardTab::Overview;
                for (page, labels) in [
                    (Page::Usage, &["DAY", "MONTH", "TOTAL"][..]),
                    (
                        Page::Dashboard,
                        &[
                            "DAY", "YDAY", "WEEK", "7D", "30D", "MONTH", "TOTAL", "Overview",
                            "Trends", "Activity",
                        ][..],
                    ),
                ] {
                    let mut chrome = chrome::Chrome::default();
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(viewport),
                            ..Default::default()
                        },
                        |ui| {
                            assert_eq!(ui.visuals().dark_mode, theme == egui::Theme::Dark);
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(15, 9))
                                .show(ui, |ui| {
                                    ui.set_min_size(ui.available_size());
                                    Palette::workspace(ui).workspace_style(ui, true);
                                    if page == Page::Usage {
                                        let width = home_dates_width(ui);
                                        chrome.home_header(ui, width, |ui| {
                                            usage_dates(ui, &mut selected, Period::Month);
                                        });
                                    } else if dashboard::inline_header(ui) {
                                        chrome.dashboard_header(ui, |ui| {
                                            dashboard::ranges(ui, &mut selected);
                                            dashboard::tabs(ui, &mut tab);
                                        });
                                    } else {
                                        chrome.header(ui);
                                        ui.add_space(5.0);
                                        dashboard::tabs(ui, &mut tab);
                                        ui.add_space(8.0);
                                        dashboard::ranges(ui, &mut selected);
                                    }
                                });
                        },
                    );
                    output.textures_delta.clear();
                    for label in labels {
                        let (draw, painted) = output
                            .shapes
                            .iter()
                            .find_map(|draw| match &draw.shape {
                                Shape::Text(text) if text.galley.text() == *label => {
                                    Some((draw, text.galley.rect.translate(text.pos.to_vec2())))
                                }
                                _ => None,
                            })
                            .unwrap_or_else(|| {
                                panic!("{theme:?}, {width} × {height}: missing {label}")
                            });
                        let visible = viewport.intersect(draw.clip_rect).expand(1.0);
                        assert!(
                            visible.contains_rect(painted),
                            "{theme:?}, {width} × {height}: {label} {painted:?} outside {visible:?}"
                        );
                    }
                    assert_eq!(selected, Period::Month);
                    assert!(tab == DashboardTab::Overview);
                }
            }
        }
    }

    #[test]
    fn project_arrow_focus_moves_one_row_past_the_viewport() {
        use crate::projects::Project;
        use egui::{Event, Key, Modifiers, PointerButton};
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let ctx = Context::default();
        let projects = (1..=30)
            .map(|number| {
                let mut project = Project::new(
                    Some(format!("workspace-{number}")),
                    format!("Project {number:02}"),
                );
                project
                    .add(
                        Tool::Codex,
                        "sample-model".into(),
                        None,
                        crate::usage::Tokens {
                            input: 100,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                project
            })
            .collect();
        let mut view = ProjectView::default();
        view.update(Ok(Box::new(ProjectReport::new(
            today,
            ProjectRange::Month,
            projects,
            crate::usage::core_counts(3_000, 0),
        ))));
        let mut frame = |events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 225.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    view.results_ui(ui, today, &Aliases::default(), currency);
                },
            );
            output.textures_delta.clear();
            let selected = view.selected.as_ref().and_then(|(_, key)| key.clone());
            (output, selected)
        };
        let (output, _) = frame(vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|draw| match &draw.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "Project 01" => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("first project row visible");
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(vec![Event::PointerMoved(pos), pointer(true)]);
        assert_eq!(
            frame(vec![pointer(false)]).1.as_deref(),
            Some("workspace-1")
        );

        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for _ in 0..5 {
            frame(vec![key(Key::ArrowDown, true)]);
            frame(vec![key(Key::ArrowDown, false)]);
            frame(vec![]);
        }
        assert_eq!(
            frame(vec![key(Key::Space, true)]).1.as_deref(),
            Some("workspace-6")
        );
        frame(vec![key(Key::Space, false)]);
        frame(vec![key(Key::ArrowUp, true)]);
        frame(vec![key(Key::ArrowUp, false)]);
        frame(vec![]);
        assert_eq!(
            frame(vec![key(Key::Enter, true)]).1.as_deref(),
            Some("workspace-5")
        );
    }

    #[test]
    fn project_focus_survives_collapsing_an_above_viewport_breakdown_and_refresh() {
        use crate::projects::Project;
        use egui::{Event, Modifiers, PointerButton};

        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let ctx = Context::default();
        let report = |after_refresh| {
            let mut projects: Vec<_> = (0..30)
                .map(|n| Project::new(Some(format!("workspace-{n}")), format!("Project {n}")))
                .collect();
            for n in 0..24 {
                projects[0]
                    .add(
                        Tool::Codex,
                        format!("model-{n}"),
                        None,
                        Tokens {
                            input: 10,
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
            if after_refresh {
                projects.rotate_left(2);
            }
            Box::new(ProjectReport::new(
                today,
                ProjectRange::Month,
                projects,
                crate::usage::core_counts(240, 0),
            ))
        };
        let mut view = ProjectView {
            selected: Some((ProjectRange::Month, Some("workspace-0".into()))),
            ..Default::default()
        };
        view.breakdown.mode = project_shares::Mode::Models;
        view.update(Ok(report(false)));
        let run = |view: &mut ProjectView, events| {
            let mut layout = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let step = project_rows::row_height(ui) + ui.spacing().item_spacing.y;
                    let viewport = project_rows::Viewport::new(
                        step,
                        project_rows::detail_step(ui),
                        30,
                        Some((0, 24)),
                    );
                    layout = Some(viewport.row_top(1));
                    view.results_ui(ui, today, &Aliases::default(), currency);
                },
            );
            output.textures_delta.clear();
            (output, layout.unwrap())
        };
        let project_center = |output: egui::FullOutput| {
            output.shapes.iter().find_map(|draw| match &draw.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == "Project 1" => {
                    let center = text.pos + text.galley.rect.center().to_vec2();
                    draw.clip_rect.contains(center).then_some(center)
                }
                _ => None,
            })
        };
        let (_, offset) = run(&mut view, vec![]);
        let wheel = |phase, amount| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, amount),
            phase,
            source: egui::MouseWheelSource::Trackpad,
            modifiers: Modifiers::NONE,
        };
        run(
            &mut view,
            vec![
                Event::PointerMoved(egui::pos2(120.0, 240.0)),
                wheel(egui::TouchPhase::Start, 0.0),
                wheel(egui::TouchPhase::Move, 10.0 - offset),
            ],
        );
        let pos = project_center(run(&mut view, vec![wheel(egui::TouchPhase::End, 0.0)]).0)
            .expect("the second project should be visible below the expanded breakdown");
        let pointer = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        run(&mut view, vec![Event::PointerMoved(pos), pointer(true)]);
        run(&mut view, vec![pointer(false)]);
        assert_eq!(
            view.selected.as_ref().and_then(|(_, key)| key.as_deref()),
            Some("workspace-1")
        );
        let focused = ctx.memory(|memory| memory.focused()).unwrap();
        run(&mut view, vec![]);
        assert!(
            project_center(run(&mut view, vec![]).0).is_some(),
            "project hidden after switching, pending={:?}",
            view.pending_project_focus
        );
        assert!(ctx.memory(|memory| memory.has_focus(focused)));

        view.update(Ok(report(true)));
        run(&mut view, vec![]);
        assert!(
            project_center(run(&mut view, vec![]).0).is_some(),
            "project hidden after refresh, pending={:?}",
            view.pending_project_focus
        );
        assert!(ctx.memory(|memory| memory.has_focus(focused)));
    }

    #[test]
    fn projects_headline_preserves_pricing_coverage_while_filtering() {
        use crate::projects::Project;
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let render = |view: &mut ProjectView| {
            let ctx = Context::default();
            let mut output = ctx.run_ui(Default::default(), |ui| {
                view.results_ui(ui, today, &Aliases::default(), currency);
            });
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .filter_map(|draw| match draw.shape {
                    egui::epaint::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        for (cost, unpriced, expected) in [
            (1.25, 0, "$1.2500"),
            (1.25, 40, "$1.2500"),
            (0.0, 40, "$0.0000"),
            (0.0, 100, "No pricing available"),
        ] {
            let mut row = Project::new(Some("sample".into()), "sample".into());
            row.tokens.input = 100;
            row.cost = crate::usage::SessionCost {
                usd: cost,
                unpriced,
            };
            let mut view = ProjectView {
                search: SearchField {
                    query: "different".into(),
                    open: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            view.update(Ok(Box::new(ProjectReport::new(
                today,
                ProjectRange::Month,
                vec![row],
                crate::usage::core_counts(100, 0),
            ))));
            let labels = render(&mut view);
            assert!(labels.iter().any(|label| label == "100"));
            assert!(labels.iter().any(|label| label == expected));
            assert!(labels.iter().any(|label| label == "No matching projects."));
            if unpriced > 0 {
                assert!(
                    labels
                        .iter()
                        .any(|label| label == &format!("{unpriced} unpriced tokens"))
                );
            } else {
                assert!(!labels.iter().any(|label| label.contains("unpriced tokens")));
            }

            view.range = ProjectRange::Last7;
            let waiting = render(&mut view);
            assert!(
                !waiting
                    .iter()
                    .any(|label| label == expected || label == "100")
            );
        }
    }

    #[test]
    fn projects_caption_exposes_the_range_at_compact_and_wide_sizes() {
        for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
            for width in [212.5, 340.0, 900.0] {
                let ctx = Context::default();
                ctx.set_theme(theme);
                let mut chrome = chrome::Chrome::default();
                let mut view = ProjectView {
                    range: ProjectRange::Last7,
                    ..Default::default()
                };
                let viewport =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 550.0));
                let frame = |view: &mut ProjectView, chrome: &mut chrome::Chrome| {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(viewport),
                            ..Default::default()
                        },
                        |ui| {
                            for font in ui.style_mut().text_styles.values_mut() {
                                font.size *= 1.2;
                            }
                            egui::Frame::new()
                                .inner_margin(egui::Margin::symmetric(15, 9))
                                .show(ui, |ui| view.date_header(ui, chrome));
                        },
                    );
                    output.textures_delta.clear();
                    output
                };
                frame(&mut view, &mut chrome);
                assert_eq!(view.middle_range, ProjectRange::Last7);
                view.range = ProjectRange::Today;
                let output = frame(&mut view, &mut chrome);
                for label in ["DAY", "7D", "TOTAL"] {
                    let rect = output
                        .shapes
                        .iter()
                        .find_map(|draw| {
                            let egui::epaint::Shape::Text(text) = &draw.shape else {
                                return None;
                            };
                            let rect = text.galley.rect.translate(text.pos.to_vec2());
                            (text.galley.text() == label
                                && viewport.intersect(draw.clip_rect).contains_rect(rect))
                            .then_some(rect)
                        })
                        .unwrap_or_else(|| {
                            panic!("{label} clipped in {theme:?} at {width} points")
                        });
                    assert_eq!(
                        rect.center().y < 34.0,
                        width >= 340.0,
                        "{label} at {rect:?} in {theme:?} at {width} points"
                    );
                }
                assert_eq!(view.range, ProjectRange::Today);
                assert_eq!(view.middle_range, ProjectRange::Last7);
            }
        }
    }

    #[test]
    fn projects_search_updates_when_the_new_range_arrives() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let names = ["Alpha workspace", "Beta workspace"];
        let report = |range| {
            Box::new(ProjectReport::new(
                today,
                range,
                names
                    .map(|name| crate::projects::Project::new(Some(name.into()), name.into()))
                    .into(),
                crate::scanner_report::empty_tool_counts(),
            ))
        };
        let mut view = ProjectView::default();
        view.update(Ok(report(ProjectRange::Month)));
        let frame = |view: &mut ProjectView, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 550.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    view.results_ui(ui, today, &Aliases::default(), currency);
                },
            );
            output.textures_delta.clear();
        };
        frame(&mut view, vec![]);
        assert_eq!(view.matches, [0, 1]);
        assert!(!view.search.open);

        view.range = ProjectRange::Last7;
        view.load();
        view.search.focus = true;
        frame(&mut view, vec![]);
        assert!(view.search.open);
        frame(&mut view, vec![egui::Event::Text("beta".into())]);
        assert_eq!(view.search.query, "beta");
        assert!(view.reset_scroll);
        view.update(Ok(report(ProjectRange::Last7)));
        frame(&mut view, vec![]);
        assert_eq!(view.matches, [1]);
        assert!(!view.reset_scroll);

        frame(
            &mut view,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(view.search.open && view.search.query.is_empty());
        assert_eq!(view.matches, [0, 1]);
    }

    #[test]
    fn project_search_launcher_keeps_focus_when_results_load() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let ctx = Context::default();
        let root = tempfile::tempdir().unwrap();
        let currency = currency::Settings::open(root.path()).display();
        let mut view = ProjectView::default();
        view.load();
        let frame = |view: &mut ProjectView, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 550.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    view.results_ui(ui, today, &Aliases::default(), currency);
                },
            );
            output.textures_delta.clear();
        };
        let key = |key, pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };

        frame(&mut view, vec![]);
        frame(&mut view, vec![key(egui::Key::Tab, true)]);
        let launcher = ctx.memory(|memory| memory.focused()).unwrap();
        assert!(!view.search.open);
        view.update(Ok(Box::new(ProjectReport::new(
            today,
            ProjectRange::Month,
            Vec::new(),
            crate::scanner_report::empty_tool_counts(),
        ))));
        frame(&mut view, vec![key(egui::Key::Tab, false)]);
        assert_eq!(ctx.memory(|memory| memory.focused()), Some(launcher));
        frame(&mut view, vec![key(egui::Key::Enter, true)]);
        assert!(view.search.open);
        assert_ne!(ctx.memory(|memory| memory.focused()), Some(launcher));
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
    fn date_middle_selects_first_and_opens_its_menu_on_the_second_click() {
        use egui::{Event, Modifiers, PointerButton, Pos2};

        fn frame(
            ctx: &Context,
            periods: &mut (Period, Period),
            events: Vec<Event>,
        ) -> egui::FullOutput {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340.0, 390.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if let Some(choice) = usage_dates(ui, &mut periods.0, periods.1) {
                        periods.1 = choice;
                    }
                },
            );
            output.textures_delta.clear();
            output
        }

        fn label(output: &egui::FullOutput, expected: &str) -> Option<Pos2> {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Text(text) if text.galley.text() == expected => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                _ => None,
            })
        }

        fn click(ctx: &Context, periods: &mut (Period, Period), pos: Pos2) -> egui::FullOutput {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(ctx, periods, vec![Event::PointerMoved(pos), button(true)]);
            frame(ctx, periods, vec![button(false)]);
            frame(ctx, periods, Vec::new())
        }

        fn key_with_modifiers(
            ctx: &Context,
            periods: &mut (Period, Period),
            key: egui::Key,
            modifiers: Modifiers,
        ) -> egui::FullOutput {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            frame(
                ctx,
                periods,
                vec![Event::ModifiersChanged(modifiers), event(true)],
            );
            frame(
                ctx,
                periods,
                vec![event(false), Event::ModifiersChanged(Modifiers::NONE)],
            );
            frame(ctx, periods, Vec::new())
        }

        fn key(ctx: &Context, periods: &mut (Period, Period), key: egui::Key) -> egui::FullOutput {
            key_with_modifiers(ctx, periods, key, Modifiers::NONE)
        }

        let ctx = Context::default();
        let mut periods = (Period::Today, Period::Week);
        let output = frame(&ctx, &mut periods, Vec::new());
        let output = click(&ctx, &mut periods, label(&output, "WEEK").unwrap());
        assert_eq!(periods.0, Period::Week);
        assert!(label(&output, "Last 30 Days").is_none());

        let output = click(&ctx, &mut periods, label(&output, "WEEK").unwrap());
        let item = label(&output, "Last 30 Days").unwrap();
        let output = click(&ctx, &mut periods, item);
        assert_eq!(periods, (Period::Last30, Period::Last30));
        assert!(label(&output, "Last 30 Days").is_none());

        let output = click(&ctx, &mut periods, label(&output, "DAY").unwrap());
        assert_eq!(periods, (Period::Today, Period::Last30));
        assert!(label(&output, "30D").is_some());

        // Keep Day selected when the focused middle tab opens via the keyboard.
        key(&ctx, &mut periods, egui::Key::Tab);
        let output = key(&ctx, &mut periods, egui::Key::ArrowDown);
        assert_eq!(periods.0, Period::Today);
        assert!(label(&output, "Last 30 Days").is_some());
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Month, Period::Month));

        key(&ctx, &mut periods, egui::Key::ArrowDown);
        key(&ctx, &mut periods, egui::Key::ArrowDown);
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Yesterday, Period::Yesterday));

        key(&ctx, &mut periods, egui::Key::ArrowUp);
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Last30, Period::Last30));

        key(&ctx, &mut periods, egui::Key::ArrowDown);
        let output = key(&ctx, &mut periods, egui::Key::Escape);
        assert!(label(&output, "Last 30 Days").is_none());
        let output = key(&ctx, &mut periods, egui::Key::Enter);
        assert!(label(&output, "Last 30 Days").is_some());
        let output = key(&ctx, &mut periods, egui::Key::Tab);
        assert!(label(&output, "Last 30 Days").is_none());
        let output = key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::AllTime, Period::Last30));

        click(&ctx, &mut periods, label(&output, "30D").unwrap());
        key(&ctx, &mut periods, egui::Key::ArrowUp);
        let output = key_with_modifiers(&ctx, &mut periods, egui::Key::Tab, Modifiers::SHIFT);
        assert!(label(&output, "Last 30 Days").is_none());
        key(&ctx, &mut periods, egui::Key::Enter);
        assert_eq!(periods, (Period::Today, Period::Last30));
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
            days: Arc::from([DailyTotal::new(saturday, crate::usage::core_counts(140, 0))]),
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
        assert_eq!(range_totals(&week), Some(crate::usage::core_counts(0, 210)));
        let last7 = chart_days(Period::Last7, sunday, Some(&history), Some(&snapshot));
        assert_eq!(last7.len(), 7);
        assert_eq!(last7[5].tokens, Some(crate::usage::core_counts(140, 0)));
        assert_eq!(last7[6].tokens, Some(crate::usage::core_counts(0, 210)));
    }

    #[test]
    fn recent_tool_prices_require_current_source_totals_on_each_day() {
        use crate::usage::{ModelUsage, OverviewDay, core_counts};

        let today = NaiveDate::from_ymd_opt(2027, 1, 9).unwrap(); // Saturday
        let yesterday = today.pred_opt().unwrap();
        let previous = yesterday.pred_opt().unwrap();
        let mut history = History {
            through: today,
            days: (1..=6)
                .rev()
                .map(|offset| {
                    let day = today - Days::new(offset);
                    let tokens = match day {
                        day if day == yesterday => 220,
                        day if day == previous => 110,
                        _ => 0,
                    };
                    DailyTotal::new(day, core_counts(tokens, 0))
                })
                .collect(),
        };
        let snapshot = Snapshot {
            day: today,
            total: 0,
            tools: Default::default(),
            sessions: Vec::new(),
        };
        let empty = || ModelReport {
            day: today,
            tools: Default::default(),
            models: Default::default(),
        };
        let report = ModelReport {
            tools: [(
                Tool::Codex,
                ModelUsage {
                    tokens: Tokens {
                        input: 330,
                        ..Tokens::default()
                    },
                    cost_usd: 0.25,
                    unpriced_tokens: 0,
                },
            )]
            .into(),
            ..empty()
        };
        let recent = RecentModelReports {
            dashboard_week: None,
            graph_matched: true,
            today: empty(),
            month: empty(),
            overview: [(previous, 110), (yesterday, 220)]
                .into_iter()
                .map(|(day, tokens)| {
                    (
                        day,
                        OverviewDay {
                            parts: [0; 4],
                            tokens: core_counts(tokens, 0),
                            counts: Default::default(),
                        },
                    )
                })
                .collect(),
            ranges: vec![(SessionRange::Last7Days, report)],
        };
        let freshness = || export::Freshness {
            snapshot: true,
            history: true,
            recent: true,
            lifetime: false,
        };
        let view = UsageView::current(today, Some(&snapshot), Some(&history), Some(&recent), None);
        let known = view.detail_for_period(Period::Last7, freshness(), &[]);
        assert_eq!(known.pricing.unwrap().pricing_totals(), (0.25, 0));
        let retained = view.detail_for_period(Period::Last7, freshness(), &[yesterday]);
        assert_eq!(retained.totals, Some(core_counts(330, 0)));
        assert!(retained.pricing.is_none());
        let stale = view.detail_for_period(
            Period::Last7,
            export::Freshness {
                recent: false,
                ..freshness()
            },
            &[],
        );
        assert!(stale.pricing.is_none());

        let known_totals = known.totals;
        for day in Arc::make_mut(&mut history.days) {
            day.tokens = match day.day {
                date if date == yesterday => core_counts(110, 0),
                date if date == previous => core_counts(220, 0),
                _ => day.tokens,
            };
        }
        let swapped =
            UsageView::current(today, Some(&snapshot), Some(&history), Some(&recent), None)
                .detail_for_period(Period::Last7, freshness(), &[]);
        assert_eq!(swapped.totals, known_totals);
        assert!(swapped.pricing.is_none());
    }

    #[test]
    fn current_snapshot_replaces_today_while_missing_days_stay_unavailable() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 3).unwrap();
        let history = History {
            through: today,
            days: Arc::from([
                DailyTotal::new(today - Days::new(1), [0; Tool::ALL.len()]),
                DailyTotal::new(today, crate::usage::core_counts(10, 25)),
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
        assert_eq!(days[2].tokens, Some(crate::usage::core_counts(0, 32)));
        assert_eq!(range_totals(&days), None);
        assert_eq!(
            range_totals(&days[1..]),
            Some(crate::usage::core_counts(0, 32))
        );
        snapshot.day = today - Days::new(1);
        let days = chart_days(Period::Month, today, Some(&history), Some(&snapshot));
        assert_eq!(days[1].total(), Some(0));
        assert_eq!(days[2].tokens, None);
    }
}
