mod activity;
mod activity_home;
mod activity_stage;
mod advanced_settings;
pub(crate) mod agent_limits;
mod agy_accounts;
mod all_devices;
mod amp_sync;
mod android_sync;
mod antigravity_sync;
mod appearance;
mod background_image;
mod billing;
mod billing_calendar;
mod billing_cards;
mod billing_editor;
mod billing_history;
mod billing_services;
mod billing_summary;
mod billing_upcoming;
mod billing_widget;
mod bubble;
mod captures;
#[cfg(windows)]
pub(crate) mod child_job;
mod chrome;
mod codex_limits;
mod collection_settings;
mod color_picker;
#[cfg(target_os = "macos")]
#[path = "windows/mac/companions/mod.rs"]
mod companions;
mod composition;
mod currency;
mod cursor_sync;
mod dashboard;
mod dashboard_attribution;
mod dashboard_backdrop;
mod dashboard_dates;
mod dashboard_day;
mod dashboard_details;
mod dashboard_display_mode;
mod dashboard_drawer;
mod dashboard_flow;
mod dashboard_history_summary;
mod dashboard_limits;
mod dashboard_ribbon;
mod dashboard_trends;
mod dashboard_window;
mod dashboard_work;
mod date_control;
mod detail_tokens;
mod device_icons;
mod device_work;
pub(crate) mod devices;
mod display_options;
mod edge_dock;
mod export;
#[cfg_attr(target_os = "linux", path = "windows/unix/file_picker.rs")]
#[cfg_attr(target_os = "macos", path = "windows/mac/file_picker.rs")]
pub(crate) mod file_picker;
mod font_settings;
mod footer;
mod ghosts;
mod glass;
mod home;
mod http;
mod hub_networks;
mod hub_receiver;
pub(crate) mod imported;
mod installed_tools;
mod keyring_gate;
#[cfg_attr(not(windows), path = "windows/unix/launch.rs")]
mod launch;
mod leaderboard;
mod limit_checks;
mod limit_credentials;
mod limit_history;
mod limit_providers;
mod limit_readings;
mod limit_settings;
mod limits_view;
#[cfg_attr(not(windows), path = "windows/unix/main_placement.rs")]
mod main_placement;
#[cfg(target_os = "macos")]
#[path = "windows/mac/material.rs"]
mod material;
mod model_chart;
mod model_intelligence;
mod model_settings;
mod models_view;
mod motion;
mod native;
mod number_roll;
mod ordered_rows;
mod outgoing;
mod overflow_text;
mod own_hub;
mod page_header;
mod pair_phone;
#[cfg_attr(target_os = "linux", path = "windows/unix/popover.rs")]
mod popover;
mod popups;
#[cfg_attr(not(windows), path = "windows/unix/private_folder.rs")]
mod private_folder;
mod project_rows;
mod project_shares;
use crate::{atomic_file, profile_json};
pub(crate) mod proxy;
mod rate_chart;
mod recap;
mod release_check;
mod reset_forecast;
mod scroll_fade;
mod search_field;
#[cfg_attr(not(windows), path = "windows/unix/secret_clipboard.rs")]
mod secret_clipboard;
mod service_icon;
mod session_settings;
mod sessions;
mod settings;
mod setup;
mod shared_limits;
mod shortcuts;
#[cfg_attr(target_os = "linux", path = "windows/unix/startup.rs")]
#[cfg_attr(target_os = "macos", path = "windows/mac/startup.rs")]
mod startup;
mod subscriptions;
mod support_report;
#[cfg_attr(target_os = "linux", path = "windows/unix/surface.rs")]
#[cfg_attr(target_os = "macos", path = "windows/mac/surface.rs")]
mod surface;
mod surface_facts;
mod sync_settings;
#[cfg_attr(target_os = "linux", path = "windows/unix/system.rs")]
#[cfg_attr(target_os = "macos", path = "windows/mac/system.rs")]
mod system;
mod system_monitor;
mod theme;
mod token_rate;
mod tool_details;
mod tool_limits;
mod tool_list;
mod tools_usage;
mod top_ups;
mod tray;
mod trends;
mod usage_query;
mod usage_rows;
#[cfg(windows)]
pub(crate) mod windows_user;
mod workspace_views;
#[cfg_attr(not(windows), path = "windows/unix/wsl_panel.rs")]
mod wsl_panel;

use crate::desktop_import;
use crate::desktop_locale::{self, Language, Text};
use crate::desktop_look::{Look, icons, paint};
use crate::desktop_plugins::{self, DashboardPage, Plugin, QuotaKind};
use crate::desktop_ui::Compact;
use crate::history::{History, SessionDayError};
use crate::hub::{self, Hub, HubSettings, history::dashboard::DerivedRange};
use crate::live_rate;
use crate::projects::{ProjectHeadline, ProjectRange, ProjectReport};
use crate::session_history::{GroupKind, SessionIndex, SessionPeriod, SessionRange, SessionTotals};
use crate::transcripts::{Transcript, Turn, Turns, WSL_STOPPED};
use crate::tray_quota::Observation;
use crate::usage::{
    ByTool, ClaudeProcessSession, Collector, Config, DetailReport, DetailSurface, DetailView,
    FullScan, HOME_DEFAULT_ROWS, HOME_MAX_ROWS, HomeSession, ModelReport, ModelTrends, ModelWatch,
    RecentModelReports, SessionSharing, Snapshot, Tool, Update, snapshot_totals,
};
use activity::ActivityView;
use appearance::{Palette, TextSize, muted};
#[cfg(test)]
use chrono::Days;
use chrono::{DateTime, Local, NaiveDate, Utc};
use codex_limits::account_switch::Cli;
use codex_limits::history::archive::Archive;
use eframe::egui::{self, Context, RichText, Ui, ViewportCommand};
use limit_readings::Quota;
use model_settings::{Aliases, label as model_label};
pub(crate) use native::HWND;
use raw_window_handle::HasWindowHandle;
use search_field::SearchField;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    Arc,
    mpsc::{self, Receiver, Sender},
};
use std::time::Instant;
use std::{env, thread};

pub(crate) const TITLE: &str = "Token Monitor Rust";

enum Action {
    /// Where a check holds the pointer, or that it lets go of it.
    Pointer(Option<TestPointer>),
    /// Opens the monitor in the Dashboard at a metric of this computer, or at all devices.
    OpenSystem(Option<system_monitor::Metric>),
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
    Pairing(Option<bool>),
    Phone,
    SupportReport,
    TrayDisplay(tray::Layout),
    TrayDock(edge_dock::Shortcut),
    /// The account at this place of the menu becomes the one of Codex.
    TrayAccount(Cli, usize),
    Dock(edge_dock::Event),
    Setup(setup::Event),
    TrayWindow(Option<chrome::WindowMode>),
    Sessions,
    Tools,
    Models,
    Limits,
    CodexAccount(codex_limits::accounts::BenchmarkCommand),
    CodexProxy(proxy::Saved),
    ConnectHub(String, String),
    DisconnectHub,
    SavedHub(hub_receiver::Command),
    RemoveHubDevice(String),
    HubSessions(hub_receiver::SessionSelection),
    HubSharedSettings(hub_receiver::SharedCommand),
    HubCodexLabel(String),
    ToolAccounts(String),
    HubToolLabel(usize, String),
    TopUps(Option<NaiveDate>),
    ProviderStatus,
    CheckProviderStatus,
    DiscordSharing(bool),
    Plugins,
    PluginCommand(desktop_plugins::Command),
    Language(Language),
    Subscriptions(Option<NaiveDate>, Option<serde_json::Value>),
    Dashboard,
    Devices,
    Trends,
    OpenDashboardWindow,
    /// Plays the yearly recap in the Dashboard window.
    Recap,
    CloseDashboardWindow,
    MinimizeDashboardWindow,
    DashboardWindowRange(Period),
    DashboardZoom(appearance::Zoom),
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
    SwitchRateUnit,
    DashboardDisplayMode(dashboard_display_mode::Mode),
    DashboardBackground(dashboard_backdrop::Background),
    DashboardFlowAnimation(dashboard_flow::Animation),
    DashboardFlowHover(bool),
    DashboardLimitsVisible(bool),
    DashboardLimitsHighlight(bool),
    DashboardLimitsOrder(limits_view::list::Change),
    DashboardLimitsRestartCollector,
    DashboardRibbon(dashboard_ribbon::RibbonGrouping),
    DashboardWindowTrendControls(dashboard_trends::BenchmarkControls),
    DashboardWindowTrends(dashboard_trends::Query),
    ObserveDashboardWindow(dashboard_window::ViewportObservation),
    NavigateFromDashboardWindow(dashboard::Destination),
    Overview(Period),
    Activity,
    Projects(ProjectRange),
    SearchSessions(String),
    InspectSessionActivity,
    OpenSession(String),
    Export(export::BenchmarkRequest),
    Hide,
    #[cfg(not(windows))]
    StartAtLogin(bool),
    #[cfg(target_os = "macos")]
    Companion(companions::Command),
    Refresh,
    RefreshTray,
    RestartWithoutPlugins,
    Quit,
}

struct Options {
    config: Config,
    benchmark: bool,
    plugins_safe_mode: bool,
    claude_statusline: bool,
    claude_history_profile: Option<String>,
    tray_start: bool,
    hub: Option<HubSettings>,
    isolated_profile: bool,
    /// No version has used the profile yet.
    new_profile: bool,
    scanner_override: Option<PathBuf>,
}

fn path_env(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn options(mut args: impl Iterator<Item = std::ffi::OsString>) -> io::Result<Options> {
    let mut scanner = None;
    let mut profile = None;
    let mut benchmark = false;
    let mut plugins_safe_mode = false;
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
            Some("--plugins-safe-mode") => plugins_safe_mode = true,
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
    let home = path_env(crate::platform::HOME_VARIABLE)
        .or_else(|| path_env("HOME"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Could not find the home folder"))?;
    let home = std::path::absolute(home)?;
    let app_data = launch::app_data(&home)?;
    let scanner_override = scanner.map(launch::scanner).transpose()?;
    let scanner = match &scanner_override {
        Some(path) => path.clone(),
        None => launch::bundled_scanner(&home)?,
    };
    let scanner_config = env::var("TOKSCALE_CONFIG_DIR")
        .ok()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from);
    let cache_override = profile
        .as_ref()
        .map(|root| root.join("tokscale"))
        .or_else(|| scanner_config.clone().filter(|_| benchmark));
    let cache = std::path::absolute(cache_override.unwrap_or_else(|| app_data.join("tokscale")))?;
    let codex_home =
        std::path::absolute(path_env("CODEX_HOME").unwrap_or_else(|| home.join(".codex")))?;
    let claude_home =
        std::path::absolute(path_env("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude")))?;
    let scanner_home = env::var("HOME")
        .ok()
        .map(|path| PathBuf::from(path.trim()))
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.clone());
    // A benchmark prints names and takes commands, so it never opens a person's own data.
    let folders = [&home, &scanner_home, &codex_home, &claude_home, &cache];
    if benchmark && crate::usage::personal(folders.into_iter().chain(&profile)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--benchmark needs a generated profile. Point --profile, USERPROFILE, HOME, \
             APPDATA, LOCALAPPDATA and the variables of each tool, such as CODEX_HOME, to its \
             folders.",
        ));
    }
    let cursor_cache = std::path::absolute(
        scanner_config
            .clone()
            .unwrap_or_else(|| scanner_home.join(".config/tokscale"))
            .join("cursor-cache"),
    )?;
    let provider_cache = std::path::absolute(scanner_config.unwrap_or_else(|| {
        if benchmark && cfg!(windows) {
            path_env("APPDATA")
                .unwrap_or_else(|| home.join("AppData/Roaming"))
                .join("tokscale")
        } else {
            Config::default_tokscale_config(&home)
        }
    }))?;
    let cache = if benchmark {
        cache
    } else {
        crate::usage::tokscale_inputs::isolated_cache(cache, &provider_cache)?
    };
    let tok_inputs = if benchmark && cache == provider_cache {
        Default::default()
    } else {
        Arc::new(crate::usage::tokscale_inputs::Inputs::new(
            provider_cache.clone(),
        ))
    };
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
            agent_archive: None,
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
            untracked: [Tool::CatPaw].into(),
            codex_work: Default::default(),
            scan_wsl: false,
            codex_work_walk: Default::default(),
            whole_reports: Default::default(),
            kept: Default::default(),
            tokscale_inputs: tok_inputs,
            left_out: Default::default(),
            wsl_sources: Default::default(),
            extra_roots: BTreeMap::new(),
            hide_titles: Default::default(),
            calm_sessions: Default::default(),
            cadence: Default::default(),
            auto_prices: false,
            trend_interval: std::time::Duration::from_secs(
                crate::collection::DEFAULT_TREND_MINUTES * 60,
            ),
            preserve_deleted: true,
        },
        benchmark,
        plugins_safe_mode,
        claude_statusline,
        claude_history_profile,
        tray_start: start_in_tray,
        hub,
        isolated_profile: profile.is_some(),
        new_profile: false,
        scanner_override,
    })
}

pub fn run() -> eframe::Result {
    let result = start();
    // Without a console nobody would see why the app doesn't open.
    let quiet = |argument: &OsString| {
        ["--benchmark", "--claude-statusline"]
            .iter()
            .any(|flag| argument.to_string_lossy().starts_with(flag))
    };
    if let Err(error) = &result
        && !env::args_os().any(|argument| quiet(&argument))
    {
        surface::show_error(&format!("Token Monitor could not start.\n\n{error}"));
    }
    result
}

fn start() -> eframe::Result {
    let mut options = options(env::args_os().skip(1))
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    if options.claude_statusline {
        return codex_limits::claude::record(
            &options.config.claude_home,
            options.claude_history_profile,
            io::stdin().lock(),
            io::stdout().lock(),
        )
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)));
    }
    if options.benchmark && env::var_os("TOKEN_MONITOR_BENCHMARK_RECAP_FLAT").is_some() {
        recap::engine::force_flat_for_benchmark();
    }
    let state_dir = options.config.state_root();
    options.new_profile = is_new_profile(&state_dir);
    std::fs::create_dir_all(&state_dir)
        .map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    #[cfg(not(windows))]
    crate::small_app::take_over(&state_dir);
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
            if !options.tray_start
                && let Some(running) = launches
            {
                running.notify();
            }
            return Ok(());
        }
        Err(error) => return Err(eframe::Error::AppCreation(Box::new(error))),
    }
    options.config.antigravity_cache_ready =
        collection_settings::configure_antigravity(&options.config).is_ok();
    let mut placement = main_placement::Placement::open(&options.config.state_root());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size(placement.size(options.new_profile && !options.benchmark))
        .with_min_inner_size(main_placement::SMALLEST)
        .with_visible(!options.tray_start)
        .with_active(!options.tray_start)
        // Otherwise eframe sets its own. `chrome::set_icon` gives each window the real one.
        .with_icon(egui::IconData::default());
    if options.benchmark
        && let Ok(bounds) = env::var("TOKEN_MONITOR_BENCHMARK_VIEWPORT")
        && let Ok([x, y, width, height]) = serde_json::from_str::<[u16; 4]>(&bounds)
        && f32::from(width) >= main_placement::SMALLEST[0]
        && f32::from(height) >= main_placement::SMALLEST[1]
    {
        viewport = viewport
            .with_position([f32::from(x), f32::from(y)])
            .with_inner_size([f32::from(width), f32::from(height)]);
        // A comparison decides where the window is.
        placement.leave();
    }
    let native = eframe::NativeOptions {
        viewport: launch::window(viewport),
        event_loop_builder: launch::event_loop(),
        ..Default::default()
    };
    let restart = Arc::new(AtomicBool::new(false));
    let request = (!options.benchmark).then(|| Arc::clone(&restart));
    eframe::run_native(
        TITLE,
        native,
        Box::new(move |cc| {
            let mut app = TrayApp::new(cc.egui_ctx.clone(), options, launches)?;
            app.placement = placement;
            app.restart_without_plugins = request;
            Ok(Box::new(app))
        }),
    )?;
    drop(instance);
    if restart.load(Ordering::Relaxed) {
        restart_plugins_safe().map_err(|error| eframe::Error::AppCreation(Box::new(error)))?;
    }
    Ok(())
}

fn restart_plugins_safe() -> io::Result<()> {
    std::process::Command::new(env::current_exe()?)
        .args(restart_arguments(env::args_os().skip(1)))
        .arg("--plugins-safe-mode")
        .spawn()
        .map(|_| ())
}

/// The window was open, so it opens again also after a quiet start at sign-in.
fn restart_arguments(args: impl Iterator<Item = OsString>) -> impl Iterator<Item = OsString> {
    args.filter(|argument| argument != "--plugins-safe-mode" && argument != "--start-in-tray")
}

fn dispatch(sender: &Sender<Action>, ctx: &Context, action: Action) {
    if sender.send(action).is_ok() {
        ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
}

fn listen_for_benchmark(captures: captures::Captures, sender: Sender<Action>, ctx: Context) {
    thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            #[cfg(target_os = "macos")]
            if let Some(command) = companions::Command::parse(&line) {
                dispatch(&sender, &ctx, Action::Companion(command));
                continue;
            }
            let action = match line.as_str() {
                "show" => Action::Show,
                "settings" => Action::Settings,
                "settings-general" => Action::SettingsGeneral,
                "settings-plugins" => Action::SettingsSection(settings::Section::Plugins),
                "settings-sync" => Action::SettingsSection(settings::Section::Sync),
                "sync-local" => Action::SyncMethod(sync_settings::Method::Local, None),
                "sync-client" => Action::SyncMethod(sync_settings::Method::Client, None),
                "sync-networks" => Action::Pairing(None),
                "sync-pair-code" => Action::Pairing(Some(false)),
                "sync-pair-manual" => Action::Pairing(Some(true)),
                "sync-phone" => Action::Phone,
                // Hosts on this PC only, so a test can't open a network port.
                line if line.starts_with("sync-host ") => {
                    let Ok(port) = line["sync-host ".len()..].parse() else {
                        continue;
                    };
                    Action::SyncMethod(sync_settings::Method::Host, Some(port))
                }
                line if line.starts_with("cursor ") => {
                    let mut at = line.split_ascii_whitespace().skip(1).map(str::parse);
                    if let (Some(Ok(x)), Some(Ok(y))) = (at.next(), at.next()) {
                        surface::place_cursor((x, y));
                    }
                    continue;
                }
                "pointer off" => Action::Pointer(None),
                line if line.starts_with("pointer ") => {
                    let Some(pointer) = TestPointer::parse(line) else {
                        continue;
                    };
                    Action::Pointer(Some(pointer))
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
                "codex-limits" | "claude-limits" => Action::Limits,
                "confirm-codex-profile" => {
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Confirm)
                }
                "cancel-codex-profile" => {
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Cancel)
                }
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
                "top-ups" => Action::TopUps(None),
                "overview" => Action::Dashboard,
                line if line.starts_with("overview ") => {
                    let Ok(period) = serde_json::from_str(&line["overview ".len()..]) else {
                        continue;
                    };
                    Action::Overview(period)
                }
                "devices" => Action::Devices,
                "trends" => Action::Trends,
                "dashboard-window" => Action::OpenDashboardWindow,
                "recap" => Action::Recap,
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
                "dashboard-window-limits-order-codex" => Action::DashboardLimitsOrder(
                    limits_view::list::Change::Move(limit_providers::CODEX, 0),
                ),
                "dashboard-window-limits-order-claude" => Action::DashboardLimitsOrder(
                    limits_view::list::Change::Move(limit_providers::CLAUDE, 0),
                ),
                "dashboard-window-limits-order-auto" => {
                    Action::DashboardLimitsOrder(limits_view::list::Change::Reset)
                }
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
                "dashboard-window-system" => Action::OpenSystem(None),
                "dashboard-window-system-cpu" => {
                    Action::OpenSystem(Some(system_monitor::Metric::Cpu))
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
                "activity" => Action::Activity,
                "projects-today" => Action::Projects(ProjectRange::Today),
                "projects-last7" => Action::Projects(ProjectRange::Last7),
                "projects-month" => Action::Projects(ProjectRange::Month),
                "projects-last30" => Action::Projects(ProjectRange::Last30),
                "projects-all" => Action::Projects(ProjectRange::AllTime),
                "hide" => Action::Hide,
                #[cfg(not(windows))]
                "login-on" => Action::StartAtLogin(true),
                #[cfg(not(windows))]
                "login-off" => Action::StartAtLogin(false),
                "disconnect-hub" => Action::DisconnectHub,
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
                    Action::TopUps(Some(day))
                }
                line if line.starts_with("subscriptions ") => {
                    let Ok(day) = line["subscriptions ".len()..].parse() else {
                        continue;
                    };
                    Action::Subscriptions(Some(day), None)
                }
                line if line.starts_with("save-billing ") => {
                    let Ok(record) = serde_json::from_str(&line["save-billing ".len()..]) else {
                        continue;
                    };
                    Action::Subscriptions(None, Some(record))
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
                line if line.starts_with("switch-codex-account ") => {
                    let Ok(slot) = line["switch-codex-account ".len()..].parse() else {
                        continue;
                    };
                    Action::CodexAccount(codex_limits::accounts::BenchmarkCommand::Switch(slot))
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
                line if line.starts_with("capture-dashboard ") => {
                    let path = line["capture-dashboard ".len()..].into();
                    captures.save(&ctx, dashboard_window::id(), path);
                    continue;
                }
                line if line.starts_with("capture-history ") => {
                    let path = line["capture-history ".len()..].into();
                    captures.save(&ctx, limits_view::history_viewport(), path);
                    continue;
                }
                "replay-setup" => Action::Setup(setup::Event::Replay),
                line if line.starts_with("capture-setup ") => {
                    let path = line["capture-setup ".len()..].into();
                    captures.save(&ctx, setup::id(), path);
                    continue;
                }
                line if line.starts_with("capture ") => {
                    let path = line["capture ".len()..].into();
                    captures.save(&ctx, egui::ViewportId::ROOT, path);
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
    /// How a desktop other than Windows shows the app.
    #[cfg(not(windows))]
    Desktop {
        #[serde(flatten)]
        shown: system::Shown,
    },
    /// The notch panel, the widgets and iCloud Drive.
    #[cfg(target_os = "macos")]
    Mac {
        #[serde(flatten)]
        state: serde_json::Value,
    },
    /// The size of a saved frame, or nothing when it could not be written to a new file.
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
    Billing {
        report: billing::Report,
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
        rail: Vec<String>,
        cards: Vec<Vec<String>>,
        order: Vec<&'static str>,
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
        display_area: [i32; 4],
        placement_area: [i32; 4],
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

#[derive(
    Clone, Copy, Debug, Default, serde::Deserialize, Eq, Hash, PartialEq, serde::Serialize,
)]
#[serde(rename_all = "camelCase")]
enum Period {
    #[default]
    Today,
    Yesterday,
    Month,
    Last30,
    AllTime,
    Last7,
    Week,
}

impl Period {
    /// The Hub's name for a range that every device reports as a whole.
    fn hub_key(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Month => "month",
            _ => "allTime",
        }
    }

    /// The range to add up from the days that another device reported.
    fn derived(self) -> Option<DerivedRange> {
        match self {
            Self::Yesterday => Some(DerivedRange::Yesterday),
            Self::Week => Some(DerivedRange::Week),
            Self::Last7 => Some(DerivedRange::Last7),
            Self::Last30 => Some(DerivedRange::Last30),
            Self::Today | Self::Month | Self::AllTime => None,
        }
    }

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

/// A page of the main window. It scrolls without a bar, which would cover the numbers at its edge.
fn page_scroll() -> egui::ScrollArea {
    let hidden = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    egui::ScrollArea::vertical().scroll_bar_visibility(hidden)
}

/// The free space on the right of a page whose rows don't leave it themselves.
/// For a list of sessions or projects.
const PARTIAL_DEVICES: &str =
    "Some sessions or projects of other devices are missing here. The totals include their usage.";
const PAGE_MARGIN: egui::Margin = egui::Margin {
    right: 2,
    ..egui::Margin::ZERO
};

fn saved_tokens(history: Option<&History>, date: NaiveDate) -> Option<ByTool<u64>> {
    history?.daily(date).map(|row| row.tokens)
}

#[derive(Clone)]
struct ChartDay {
    date: NaiveDate,
    tokens: Option<ByTool<u64>>,
    other_tokens: u128,
}

#[derive(Clone, Copy)]
struct UsageView<'a> {
    today: NaiveDate,
    snapshot: Option<&'a Snapshot>,
    history: Option<&'a History>,
    recent: Option<&'a RecentModelReports>,
    lifetime: Option<&'a ModelReport>,
    /// The other devices, where they count too.
    others: Option<&'a all_devices::AllDevices>,
}

impl<'a> UsageView<'a> {
    fn with(self, others: &'a all_devices::AllDevices) -> Self {
        Self {
            others: Some(others),
            ..self
        }
    }

    /// The totals and prices of this computer are complete before the others come to them.
    fn whole(self, period: Period, own: RangeUsage<'a>) -> RangeUsage<'a> {
        match self.others {
            Some(others) => others.add(period, own),
            None => own,
        }
    }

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
            others: None,
        }
    }

    fn days(self, period: Period) -> Vec<ChartDay> {
        let mut days = chart_days(period, self.today, self.history, self.snapshot);
        if let Some(others) = self.others {
            others.add_days(&mut days);
        }
        days
    }

    fn for_period(self, period: Period) -> RangeUsage<'a> {
        self.whole(period, self.own_for_period(period))
    }

    fn own_for_period(self, period: Period) -> RangeUsage<'a> {
        match period {
            Period::Today | Period::AllTime => self.range(period, None),
            period => {
                let totals = self.history.and_then(|history| {
                    self.totals(
                        period,
                        chart_rows(period, self.today, Some(history), self.snapshot),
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
        let mut usage = self.own_for_period(period);
        let Some(range) = period.recent_detail_range() else {
            return self.whole(period, usage);
        };
        usage.pricing = self.gated_pricing(
            self.recent.and_then(|recent| recent.range(range)),
            chart_rows(period, self.today, self.history, self.snapshot),
            usage.totals,
            fresh,
            retained_days,
        );
        self.whole(period, usage)
    }

    fn selected_range(self, period: Period) -> (Vec<ChartDay>, RangeUsage<'a>) {
        let mut days = chart_days(period, self.today, self.history, self.snapshot);
        let range = self.range(period, self.totals(period, days.iter().cloned()));
        if let Some(others) = self.others {
            others.add_days(&mut days);
        }
        (days, self.whole(period, range))
    }

    fn export_range(self, period: Period) -> Option<(Vec<ChartDay>, RangeUsage<'a>)> {
        let mut days = chart_days(period, self.today, self.history, self.snapshot);
        let range = self.range(period, self.totals(period, days.iter().cloned()));
        if let Some(others) = self.others {
            if period.session_range().only_tracked() {
                let untracked = self.history.iter().flat_map(|history| &history.untracked);
                for tool in untracked {
                    for counts in days.iter_mut().filter_map(|day| day.tokens.as_mut()) {
                        counts[tool.index()] = 0;
                    }
                }
            }
            others.add_export_days(period, &mut days)?;
        }
        Some((days, self.whole(period, range)))
    }

    /// What a day has of tools that this range leaves out.
    fn left_out(self, period: Period, day: &ChartDay) -> u64 {
        let untracked = (self.history.iter())
            .filter(|_| period.session_range().only_tracked())
            .flat_map(|history| &history.untracked);
        let tokens = day.tokens.unwrap_or([0; Tool::ALL.len()]);
        untracked.map(|tool| tokens[tool.index()]).sum()
    }

    /// The sum of these days. A tool that is switched off keeps its days in the charts and its
    /// part of Today, This Month and All Time, but not in the other ranges.
    fn totals(
        self,
        period: Period,
        days: impl IntoIterator<Item = ChartDay>,
    ) -> Option<ByTool<u128>> {
        let mut totals = sum_day_counts(days.into_iter().map(|day| day.tokens))?;
        if period.session_range().only_tracked() {
            for tool in self.history.iter().flat_map(|history| &history.untracked) {
                totals[tool.index()] = 0;
            }
        }
        Some(totals)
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
        RangeUsage {
            totals,
            pricing,
            shared: None,
        }
    }
}

/// Whether the app has never run with this folder. An agent can have left its files there.
fn is_new_profile(folder: &std::path::Path) -> bool {
    std::fs::read_dir(folder).map_or(true, |files| {
        let mut names = files.flatten().map(|file| file.file_name());
        names.all(|name| {
            name.to_str()
                .is_some_and(crate::this_computer::is_shared_file)
        })
    })
}

struct RangeUsage<'a> {
    totals: Option<ByTool<u128>>,
    pricing: Option<&'a ModelReport>,
    /// Set when other devices are in it.
    shared: Option<all_devices::Shared>,
}

impl RangeUsage<'_> {
    fn tokens(&self) -> Option<u128> {
        let rest = self.shared.map_or(0, |shared| shared.rest);
        (self.totals).map(|totals| totals.into_iter().sum::<u128>() + u128::from(rest))
    }
}

impl ChartDay {
    fn total(&self) -> Option<u128> {
        self.tokens
            .map(|counts| counts.into_iter().map(u128::from).sum::<u128>() + self.other_tokens)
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
        if self.other_tokens > 0 {
            let _ = write!(
                label,
                " · {} {}",
                language.phrase("Unclassified"),
                language.count(self.other_tokens)
            );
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
            ChartDay {
                date,
                tokens,
                other_tokens: 0,
            }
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
    /// Earlier versions had a view for Codex, for Claude Code and for the other tools.
    #[serde(alias = "codexLimits", alias = "claudeLimits", alias = "toolLimits")]
    Limits,
    Leaderboard,
    ProviderStatus,
    Subscriptions,
    TopUps,
    Dashboard,
    Trends,
    Devices,
    #[serde(other)]
    Settings,
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum DashboardTab {
    #[default]
    Overview,
    Activity,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum TrendBreakdown {
    #[default]
    Tool,
    Model,
}

type DeviceWorks = Arc<Vec<Arc<crate::hub_client::work::DeviceWork>>>;

#[derive(Default)]
struct ProjectView {
    range: ProjectRange,
    /// What this computer used, and that together with the other devices.
    own: Option<Arc<ProjectReport>>,
    joined: Option<(Arc<ProjectReport>, DeviceWorks)>,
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
        self.shown_report(today)
            .and_then(|report| {
                self.selected_index(report)
                    .and_then(|index| report.rows.get(index))
            })
            .is_some_and(|project| project.matches(&self.search.query.to_lowercase()))
    }

    /// The total of the shown report.
    fn headline(&self, today: NaiveDate) -> Option<page_header::Headline> {
        let headline = self.shown_report(today)?.headline;
        let unavailable = Language::English.text(Text::CostUnavailable);
        Some(page_header::Headline {
            tokens: Some(headline.tokens),
            cost: headline
                .cost_usd
                .map(|usd| (usd, headline.unpriced_tokens))
                .ok_or(unavailable),
            devices: page_header::Devices::Unnamed,
        })
    }

    fn shown_report(&self, today: NaiveDate) -> Option<&Arc<ProjectReport>> {
        self.report
            .as_ref()
            .filter(|report| report.day == today && report.range == self.range)
    }

    /// The search button beside the total.
    fn actions(&mut self, ui: &mut Ui) {
        self.reset_scroll |= self.search.button(ui, "Search projects");
    }

    fn load(&mut self) {
        self.loading = true;
        self.error = None;
    }

    fn update(&mut self, result: Result<Box<ProjectReport>, &'static str>) {
        self.loading = false;
        self.error = result
            .map(|report| {
                self.own = Some(Arc::from(report));
                self.joined = None;
                self.show(self.own.clone());
            })
            .err();
    }

    fn show(&mut self, report: Option<Arc<ProjectReport>>) {
        self.report = report;
        self.dirty = true;
    }

    /// Adds what the other devices share, or takes it out again.
    fn join(&mut self, works: Option<DeviceWorks>) {
        let own = self.own.as_ref();
        let own = own.filter(|own| own.range == self.range);
        let next = own.cloned().zip(works);
        let same = |held: &(Arc<ProjectReport>, DeviceWorks)| {
            let next = next.as_ref();
            next.is_some_and(|(own, works)| {
                Arc::ptr_eq(&held.0, own) && Arc::ptr_eq(&held.1, works)
            })
        };
        if self.joined.as_ref().map_or(next.is_none(), same) {
            return;
        }
        let shown = match &next {
            Some((own, works)) => Some(crate::usage::joined_projects(own, works)),
            None => self.own.clone(),
        };
        self.joined = next;
        self.show(shown);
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
        let cost = (project.cost.usd, u128::from(project.cost.unpriced));
        usage_rows::price(currency, language, Some(cost))
    }

    fn results_ui(
        &mut self,
        ui: &mut Ui,
        today: NaiveDate,
        aliases: &Aliases,
        currency: currency::Display,
    ) -> Option<&ProjectReport> {
        if let Some(error) = self.error {
            ui.label(desktop_locale::phrase(ui, error));
        } else if self.loading {
            ui.label(desktop_locale::phrase(ui, "Reading project usage…"));
        }
        let palette = Palette::workspace(ui);
        if self.error.is_some() && self.shown_report(today).is_some() {
            let text = desktop_locale::phrase(ui, "Showing the last project results.");
            ui.label(RichText::new(text).color(muted(ui)));
        }
        self.reset_scroll |= self
            .search
            .input(ui, "Search projects", "project-search-input");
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
            let reason = desktop_locale::phrase(ui, "No project usage in this period");
            let muted = Look::of(ui).muted;
            ui.small(RichText::new(reason).color(muted));
            ui.add_space(7.0);
            ghosts::projects(ui);
        } else if self.matches.is_empty() {
            ui.label(desktop_locale::phrase(ui, "No matching projects."));
        } else if !self.search.query.trim().is_empty() {
            let [shown, total] =
                [&self.matches.len(), &report.rows.len()].map(|n| language.count(n));
            ui.small(language.fill(
                "{shown} of {total} project groups",
                &[("shown", &shown), ("total", &total)],
            ));
        }
        let scroll_salt = "project-results";
        let mut list = page_scroll()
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
                    let row =
                        project_rows::show(&mut row_ui, project, &estimate, selected, peak, shares);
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
                        let text = language.phrase("No usage breakdown available");
                        detail.small(text);
                    }
                }
            }
            if let Some((position, _, _)) = &expanded {
                let line = viewport.detail_line(*position);
                let line = egui::Rangef::new(origin.y + line.min, origin.y + line.max);
                let edge = egui::Stroke::new(1.0, Look::of(ui).overlay(0.08));
                ui.painter().vline(origin.x + 4.5, line, edge);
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

/// The Home sessions last matched to rows, and the item for each matched row.
type LiveRows = (Arc<[HomeSession]>, BTreeMap<usize, usize>);

#[derive(Default)]
struct SessionView {
    index: Option<SessionIndex>,
    /// What the other devices share for the range, and their sessions as Home shows them.
    joined: Option<(
        Arc<crate::usage::WorkReport>,
        SessionRange,
        Arc<[HomeSession]>,
    )>,
    /// The live sessions of this computer and of the others together.
    together: Option<[Arc<[HomeSession]>; 3]>,
    search: SearchField,
    tool: Option<Tool>,
    /// All usage of that tool and of every tool in the range, when it is known.
    tool_usage: Option<[SessionTotals; 2]>,
    range: SessionRange,
    matches: Vec<usize>,
    /// The places in `matches` whose rows also show the session's ID.
    id_rows: Vec<usize>,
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
    live: Option<LiveRows>,
    /// The open group page, by its kind and the session that stands for it.
    group: Option<(GroupKind, Tool, String)>,
    pending_layout: Vec<(usize, String)>,
    selected_claude_process: Option<String>,
    reset_scroll: bool,
    select_first: bool,
    home_target: Option<(Tool, String)>,
    /// The dates Home had when it opened that session.
    home_range: SessionRange,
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
            .map(|mut index| {
                if let Some(earlier) = self.index.as_mut().filter(|_| self.joined.is_some()) {
                    let selected = self.selected.and_then(|position| {
                        let row = earlier.rows.get(position)?;
                        Some((row.session.tool, row.session.id.clone()))
                    });
                    index.keep_devices(earlier);
                    self.selected = None;
                    if let Some((tool, id)) = selected {
                        self.selected = index
                            .rows
                            .iter()
                            .position(|row| row.session.tool == tool && row.session.id == id);
                    }
                } else {
                    self.selected = self.selected.and_then(|position| {
                        let session = &self.index.as_ref()?.rows.get(position)?.session;
                        index.rows.iter().position(|row| {
                            row.session.tool == session.tool && row.session.id == session.id
                        })
                    });
                }
                if let Some((tool, id)) = self.home_target.take() {
                    self.selected = index
                        .rows
                        .iter()
                        .position(|row| row.session.tool == tool && row.session.id == id);
                    self.home_target_missing = self.selected.is_none();
                    // The dates of Home stay when the session was active in them.
                    let active = self
                        .selected
                        .and_then(|place| index.rows[place].session.last_active_ms)
                        .and_then(DateTime::from_timestamp_millis)
                        .map(|time| time.with_timezone(&Local).date_naive());
                    let today = Local::now().date_naive();
                    if active.is_some() && self.home_range.includes(today, active) {
                        self.range = self.home_range;
                    }
                    self.focus_details = self.selected.is_some();
                    self.search.focus = self.selected.is_none();
                    self.prompts.open_on_load = self.selected.is_some();
                }
                self.index = Some(index);
                // The session's cost may have changed.
                self.prompts.invalidate();
                self.match_claude_processes();
                self.live = None;
                self.filtered_day = None;
                self.period = None;
            })
            .err();
    }

    /// `range` has the dates that Home shows.
    fn open_from_home(&mut self, target: Option<(Tool, String)>, range: SessionRange) {
        self.selected = None;
        self.selected_claude_process = None;
        self.group = None;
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
        self.home_range = range;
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
        self.group = None;
        self.live = None;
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

/// What the costs in the Subscriptions section were worked out from.
/// The window is higher than this when it has the footer.
const FOOTER_FROM: f32 = 280.0;

impl Page {
    /// The window is higher than this when it shows more of a page than the total.
    fn shown_from(self) -> f32 {
        match self {
            Self::Tools | Self::Models | Self::Projects | Self::Devices | Self::Sessions => 200.0,
            _ => 240.0,
        }
    }
}

#[derive(PartialEq)]
struct HomeBillingKey {
    usage: u64,
    records: u64,
    day: NaiveDate,
    rates: currency::BillingRates,
}

struct TrayApp {
    tray: tray::Surface,
    edge_dock: edge_dock::Dock,
    bubble: bubble::Bubble,
    popover: popover::Popover,
    placement: main_placement::Placement,
    /// The main window closed without a tray icon while the Dashboard was open.
    quit_after_dashboard: bool,
    #[cfg(not(windows))]
    reported_desktop: Option<system::Shown>,
    #[cfg(target_os = "macos")]
    companions: companions::Companions,
    /// What these were told last: the usage by its number, and whether it is current.
    #[cfg(target_os = "macos")]
    companions_told: Option<(u64, bool)>,
    #[cfg(target_os = "macos")]
    reported_companions: serde_json::Value,
    shortcuts: shortcuts::Settings,
    startup: startup::Settings,
    quota: Option<Observation>,
    /// The local Claude Code reading while a dashboard or a desktop surface uses it.
    claude_quota: Option<codex_limits::claude::DashboardQuota>,
    /// The limits and live rate the desktop surfaces last drew.
    surface_readings: (Vec<Quota>, Option<live_rate::Reading>, Compact),
    quota_enabled: bool,
    limit_settings: limit_settings::Settings,
    session_settings: session_settings::Settings,
    limit_providers: limit_providers::Providers,
    limit_credentials: limit_credentials::Credentials,
    limit_history: Arc<Archive>,
    limit_checks: limit_checks::Checks,
    codex_limits: codex_limits::Limits,
    agy_accounts: agy_accounts::Accounts,
    claude_limits: codex_limits::Limits,
    limit_reports: tool_limits::Reports,
    reset_forecast: reset_forecast::Client,
    limit_list: limits_view::list::List,
    /// The accounts of the enabled providers, as the Limits page and Home show them.
    limit_accounts: Vec<limits_view::Account>,
    shared_limits: shared_limits::Shared,
    /// A background check has another state.
    limits_read: Arc<AtomicBool>,
    readings_at: Option<Instant>,
    /// The account names a benchmark last reported.
    reported_accounts: Vec<String>,
    leaderboard: Arc<std::sync::Mutex<leaderboard::Leaderboard>>,
    monitor: crate::system_monitor::service::Monitor,
    monitor_settings: system_monitor::Settings,
    provider_status: crate::desktop_status::Status,
    discord: crate::discord_presence::Presence,
    plugins: desktop_plugins::Plugins,
    restart_without_plugins: Option<Arc<AtomicBool>>,
    language: desktop_locale::Settings,
    import: desktop_import::Wizard,
    import_scanner: Option<PathBuf>,
    report_plugins_after_draw: bool,
    collector: Collector,
    hub: Option<Hub>,
    android_sync: Option<android_sync::AndroidSync>,
    hub_receiver: hub_receiver::Receiver,
    /// Whether usage is shared with other devices, which decides when This Week starts.
    synced: bool,
    home_settings: home::Settings,
    recap_invite: recap::Invite,
    recap_desk: recap::Desk,
    device_desk: device_work::Desk,
    main_desk: device_work::Desk,
    /// Why the other devices aren't in the list of the page, or not with everything.
    devices_note: Option<&'static str>,
    home_desk: device_work::Desk,
    appearance: appearance::Settings,
    display: display_options::Settings,
    last_view: display_options::Last,
    model_settings: model_settings::Settings,
    currency: currency::Settings,
    collection_settings: collection_settings::Settings,
    tool_list: tool_list::Settings,
    export: export::Settings,
    live_rate: live_rate::Tracker,
    native_rates: dashboard_window::NativeRates,
    fleet_rate: Option<live_rate::Reading>,
    live_rate_enabled: bool,
    reported_rate: Option<(bool, f64, f64)>,
    settings: settings::Navigation,
    advanced_settings: advanced_settings::Settings,
    setup: setup::Setup,
    release_check: release_check::Settings,
    support_report: support_report::Panel,
    workspace_views: workspace_views::Settings,
    devices: devices::View,
    /// Moves on with every change to this computer's usage or its prices.
    usage_revision: u64,
    /// What Model Intelligence was told about the usage.
    kept_models: usage_query::Kept,
    home_billing: Option<(HomeBillingKey, billing::Frame)>,
    refreshes: Vec<limits_view::refresh::Refresh>,
    billing: Arc<std::sync::Mutex<billing::Billing>>,
    page: Page,
    /// Whether a person went to the Limits page, which can also be the first view.
    limits_opened: bool,
    switcher: footer::Switcher,
    refresh_button: footer::Refresh,
    rate_pill: token_rate::Pill,
    /// Whether the view was opened from Home, which adds a way back.
    opened_from_home: bool,
    session_view: SessionView,
    dashboard_tab: DashboardTab,
    overview: dashboard::Overview,
    dashboard_window: dashboard_window::Window,
    all_devices: all_devices::AllDevices,
    chrome: chrome::Chrome,
    model_trends: Option<Arc<ModelTrends>>,
    model_trends_error: Option<&'static str>,
    activity_view: ActivityView,
    project_view: ProjectView,
    detail_view: Option<DetailView>,
    detail_revision: u64,
    hub_observed_at: Option<DateTime<Utc>>,
    snapshot_partial: bool,
    snapshot_sequence: Option<u64>,
    /// The sessions, details and projects that the last summary could have.
    /// What the connected and the own Hub get.
    hub_choices: [(SessionSharing, bool); 2],
    hub_turns: outgoing::Turns,
    hub_stale: bool,
    /// For the Hub in this app and for the connected one. An agent can send to one of them.
    usage_senders: [crate::this_computer::Sender; 2],
    collection_error: Option<&'static str>,
    hub_usage_version: u64,
    own_hub: own_hub::OwnHub,
    hub_session_days: Option<(NaiveDate, crate::hub_client::PriorDays)>,
    hub_title_owner: Option<Arc<str>>,
    /// Whether the Hub in this app gets the titles of this computer.
    own_hub_titles: bool,
    hub_title_epoch: u64,
    hub_title_names: Option<Arc<crate::transcripts::SharedTitles>>,
    actions: Receiver<Action>,
    snapshot: Option<Snapshot>,
    live_models: Option<Box<ModelReport>>,
    snapshot_saved: bool,
    history: Option<History>,
    history_error: Option<&'static str>,
    collection_notice: Option<String>,
    archive_notice: Option<&'static str>,
    history_reconciled: bool,
    retained_history_days: Vec<NaiveDate>,
    recent_reconciled: bool,
    lifetime_reconciled: bool,
    /// It is from the last start, which no other device gets.
    lifetime_saved: bool,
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
    models_view: models_view::View,
    tools_view: tools_usage::View,
    visible: bool,
    quitting: bool,
    pointer: Option<TestPointer>,
    benchmark: bool,
    tray_start: bool,
    hide_after_frame: bool,
    report_hidden: bool,
    drawn_total: Option<u64>,
    reported_total: Option<u64>,
    reported_history: Option<(NaiveDate, [u128; 3])>,
    reported_currency: Option<String>,
    reported_appearance: Option<(bool, TextSize, u8, Vec<Tool>, u128)>,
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
        let display = display_options::Settings::open(&state_root, &ctx, options.new_profile);
        device_icons::open(&state_root, &ctx);
        let chrome = chrome::Chrome::open(&state_root, &ctx);
        let tray = tray::Surface::new(&ctx, &sender, &state_root, options.new_profile)?;
        tray.sync_window_mode(chrome.window_mode());
        let presence = tray.presence();
        // A folder from the command line belongs to a test or a comparison.
        let first = options.new_profile && !options.benchmark && !options.isolated_profile;
        let setup = setup::Setup::open(&state_root, sender.clone(), first);
        // Sign-in starts quietly even with no icon. A normal relaunch can reveal this instance.
        let tray_start =
            options.tray_start || (presence.show_icon && (setup.is_due() || presence.tray_only));
        let edge_dock = edge_dock::Dock::open(&state_root, sender.clone(), options.benchmark);
        tray.sync_dock(&edge_dock);
        let bubble = bubble::Bubble::open(&state_root, sender.clone(), options.benchmark);
        let shortcuts =
            shortcuts::Settings::open(&state_root, sender.clone(), ctx.clone(), options.benchmark);
        let mut startup = startup::Settings::new(options.benchmark, options.isolated_profile);
        // An entry of an earlier version is brought up to date.
        if !cfg!(test) {
            startup.refresh();
        }
        if !cfg!(test)
            && let Some(captures) = captures::Captures::new(options.benchmark)
        {
            listen_for_benchmark(captures, sender.clone(), ctx.clone());
        }
        let wake = ctx.clone();
        let home_settings = home::Settings::open(&state_root);
        let model_settings = model_settings::Settings::open(&state_root, &options.config.cache)
            .with_catalogs(options.config.clone());
        let currency = currency::Settings::open(&state_root);
        let export = export::Settings::new(&state_root);
        let billing = Arc::new(std::sync::Mutex::new(billing::Billing::open(&state_root)));
        let claude_home = options.config.claude_home.clone();
        let leaderboard = leaderboard::Leaderboard::open(&state_root);
        let leaderboard = Arc::new(std::sync::Mutex::new(leaderboard));
        let mut dashboard_window = dashboard_window::Window::load(
            &state_root,
            &claude_home,
            sender.clone(),
            Arc::clone(&billing),
            Arc::clone(&leaderboard),
        );
        let monitor = crate::system_monitor::service::Monitor::default();
        dashboard_window.set_monitor(monitor.clone());
        let monitor_settings = system_monitor::Settings::open(&state_root);
        #[cfg(target_os = "macos")]
        let companions = companions::Companions::open(
            &state_root,
            options.config.codex_home.clone(),
            options.benchmark,
            options.isolated_profile,
            &ctx,
        );
        let mut limit_settings = limit_settings::Settings::open(&state_root);
        let hide_titles = Arc::clone(&options.config.hide_titles);
        let session_settings = session_settings::Settings::open(&state_root, &ctx, hide_titles);
        let mut hub_receiver = hub_receiver::Receiver::open(&state_root, &ctx);
        dashboard_window.computer = hub_receiver.computer().into();
        hub_receiver.hide_titles(session_settings.titles_hidden());
        let found = first.then(|| limit_providers::found(&options.config));
        let mut limit_providers = limit_providers::Providers::start(
            &state_root,
            limit_settings.saved(),
            dashboard_window.preferred_limits(),
            found,
        );
        limit_providers.share_switches(&mut limit_settings);
        let limits = limit_settings.saved();
        limit_settings::share(&ctx, limits);
        let limits_read = Arc::new(AtomicBool::default());
        let announce = {
            let (announced, ctx) = (Arc::clone(&limits_read), ctx.clone());
            move || {
                announced.store(true, Ordering::Relaxed);
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            }
        };
        let limit_credentials =
            limit_credentials::Credentials::open(&state_root).notify(announce.clone());
        let _ = limit_providers.prune_joins(&limit_credentials);
        let limit_history = Archive::open(
            state_root.join("limit-history.json"),
            limit_credentials.ids(),
        );
        let codex_limits = codex_limits::Limits::new(
            codex_limits::Source::Codex,
            options.config.codex_home.clone(),
            options.config.state_root().join("codex-quota-history.json"),
            limits,
        );
        let history = Arc::clone(&limit_history);
        let codex_history = codex_limits.history();
        let renewals = limit_credentials::renewals::Renewals::new(&options.config.state_root());
        let check = move |job: &limit_checks::Job| {
            if let limit_checks::Origin::Codex(profile) = &job.wanted.origin {
                return codex_limits::read_beside(profile, &codex_history, job);
            }
            let mut quota = tool_limits::check_in_background(job, &renewals)?;
            if job.wanted.tool != limit_providers::OPENAI {
                history.keep(job, &mut quota);
            }
            Ok(quota)
        };
        let limit_checks = limit_checks::Checks::new(check, announce);
        let claude_limits = codex_limits::Limits::new(
            codex_limits::Source::Claude,
            options.config.claude_home.clone(),
            options
                .config
                .state_root()
                .join("claude-quota-history.json"),
            limits,
        )
        .ask_with(
            crate::this_computer::claude_probe().map(codex_limits::claude::command::Command::new),
        );
        let mut collection_settings = collection_settings::Settings::open(options.config);
        let default_range = home_settings.default_range();
        let (android_sync, hub) = if let Some(settings) = options.hub {
            (None, Some(Hub::start(settings.in_profile(&state_root))?))
        } else {
            let (settings, hub) = android_sync::AndroidSync::open(&state_root);
            (Some(settings), hub)
        };
        let synced = sync_settings::synced(android_sync.as_ref(), hub.as_ref(), &hub_receiver);
        crate::calendar::set_week_start(desktop_locale::week_start(synced));
        let live_rate_enabled = home_settings.show_live_rate();
        let collector = Collector::start(
            collection_settings.collector_config(),
            live_rate_enabled,
            move || wake.request_repaint_of(eframe::egui::ViewportId::ROOT),
        );
        let quota_enabled = limits.codex
            && (home_settings.show_limits()
                || tray.wants()[0]
                || edge_dock.wants()[0]
                || bubble.wants()[0]);
        if quota_enabled {
            collector.set_tray_quota(true);
        }
        let mut app = Self {
            tray,
            all_devices: Default::default(),
            reset_forecast: Default::default(),
            edge_dock,
            bubble,
            popover: popover::Popover::default(),
            placement: main_placement::Placement::open(&state_root),
            quit_after_dashboard: false,
            #[cfg(not(windows))]
            reported_desktop: None,
            #[cfg(target_os = "macos")]
            companions,
            #[cfg(target_os = "macos")]
            companions_told: None,
            #[cfg(target_os = "macos")]
            reported_companions: serde_json::Value::Null,
            shortcuts,
            startup,
            quota: None,
            claude_quota: None,
            surface_readings: Default::default(),
            quota_enabled,
            limit_settings,
            limit_providers,
            limit_credentials,
            limit_history,
            limit_checks,
            codex_limits,
            agy_accounts: agy_accounts::Accounts::open(&state_root),
            claude_limits,
            limit_reports: Default::default(),
            limit_list: Default::default(),
            limit_accounts: Vec::new(),
            shared_limits: Default::default(),
            limits_read,
            readings_at: None,
            reported_accounts: Vec::new(),
            leaderboard,
            monitor,
            monitor_settings,
            provider_status: crate::desktop_status::Status::open(&state_root, options.benchmark),
            discord: crate::discord_presence::Presence::open(&state_root, options.benchmark),
            plugins: desktop_plugins::Plugins::open_windows(
                &state_root,
                options.benchmark,
                options.plugins_safe_mode,
            ),
            restart_without_plugins: None,
            language: desktop_locale::Settings::open(&state_root, &ctx, options.benchmark),
            import: desktop_import::Wizard::open(&state_root),
            import_scanner: options.scanner_override,
            report_plugins_after_draw: false,
            collector,
            hub,
            android_sync,
            hub_receiver,
            synced,
            home_settings,
            recap_invite: recap::Invite::open(&state_root),
            recap_desk: recap::Desk::default(),
            device_desk: device_work::Desk::default(),
            main_desk: device_work::Desk::default(),
            devices_note: None,
            home_desk: device_work::Desk::default(),
            session_settings,
            appearance,
            display,
            last_view: display_options::Last::open(&state_root),
            model_settings,
            currency,
            collection_settings,
            tool_list: tool_list::Settings::open(&state_root),
            export,
            live_rate: live_rate::Tracker::default(),
            native_rates: Default::default(),
            fleet_rate: None,
            live_rate_enabled,
            reported_rate: None,
            settings: settings::Navigation::default(),
            advanced_settings,
            setup,
            release_check: release_check::Settings::open(&state_root, options.benchmark),
            support_report: support_report::Panel::default(),
            devices: devices::View::default(),
            usage_revision: 0,
            kept_models: usage_query::Kept::default(),
            home_billing: None,
            refreshes: Vec::new(),
            workspace_views: workspace_views::Settings::open(&state_root, options.new_profile),
            pointer: None,
            billing,
            page: Page::Usage,
            limits_opened: false,
            switcher: footer::Switcher::default(),
            refresh_button: footer::Refresh::default(),
            rate_pill: token_rate::Pill::default(),
            opened_from_home: false,
            session_view: SessionView::default(),
            dashboard_tab: DashboardTab::Overview,
            overview: dashboard::Overview::default(),
            dashboard_window,
            chrome,
            model_trends: None,
            model_trends_error: None,
            activity_view: ActivityView::default(),
            project_view: ProjectView::open(&state_root),
            detail_view: None,
            detail_revision: 0,
            hub_observed_at: None,
            snapshot_partial: false,
            snapshot_sequence: None,
            hub_choices: Default::default(),
            hub_turns: outgoing::Turns::default(),
            hub_stale: false,
            usage_senders: [&state_root; 2].map(|folder| {
                crate::this_computer::Sender::new(crate::this_computer::shared(folder))
            }),
            collection_error: None,
            hub_usage_version: 0,
            own_hub: own_hub::OwnHub::default(),
            hub_session_days: None,
            hub_title_owner: None,
            own_hub_titles: false,
            hub_title_epoch: 0,
            hub_title_names: None,
            actions,
            snapshot: None,
            live_models: None,
            snapshot_saved: false,
            history: None,
            history_error: None,
            collection_notice: None,
            archive_notice: None,
            history_reconciled: false,
            retained_history_days: Vec::new(),
            recent_reconciled: false,
            lifetime_reconciled: false,
            lifetime_saved: false,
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
            models_view: models_view::View::default(),
            tools_view: tools_usage::View::default(),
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
        app.configure_limits();
        app.offer_limits();
        if !options.benchmark {
            thread::spawn(tool_limits::clean_up);
        }
        let (page, period) = app
            .last_view
            .view(&ctx)
            .unwrap_or((app.workspace_views.first(), app.period));
        app.period = app.home_settings.visible_range(period);
        app.show_page(app.workspace_views.return_view(page), &ctx);
        if app.setup.is_due() {
            app.open_setup(&ctx);
        }
        Ok(app)
    }

    /// What the Limits page does with the readers of Codex and Claude Code.
    fn limit_readers(&mut self) -> [&mut codex_limits::Limits; 2] {
        [&mut self.codex_limits, &mut self.claude_limits]
    }

    /// Ends what was typed or opened for the limits.
    fn leave_limits(&mut self) {
        match self.page {
            Page::Limits => {
                self.plugins.close_quota_alert();
                for limits in self.limit_readers() {
                    limits.leave();
                }
            }
            Page::Settings => {
                self.limit_list.close();
                self.limit_reports.close();
                self.codex_limits.leave();
            }
            _ => (),
        }
    }

    /// What Subscriptions on Home needs, unless there is no record. It is worked out again only
    /// when something in it changed.
    fn home_billing_frame(&mut self) -> Option<billing::Frame> {
        let records = {
            let mut billing = self.billing.lock().expect("Billing");
            if billing.is_empty() {
                return None;
            }
            billing.set_codex_account(self.codex_limits.verified_presentation_key(Utc::now()));
            billing.revision()
        };
        let key = HomeBillingKey {
            usage: self.usage_revision,
            records,
            day: Local::now().date_naive(),
            rates: self.currency.billing_rates(),
        };
        if let Some((held, frame)) = &self.home_billing
            && *held == key
        {
            return Some(*frame);
        }
        let frame = self.billing_frame();
        self.home_billing = Some((key, frame));
        Some(frame)
    }

    fn billing_frame(&self) -> billing::Frame {
        let day = Local::now().date_naive();
        let fresh = self.usage_freshness();
        let usage = UsageView::current(
            day,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        );
        let month = fresh
            .covers(Period::Month)
            .then(|| self.all_usage().for_period(Period::Month).pricing)
            .flatten();
        let year =
            dashboard::verified_lifetime_overview(usage, fresh, self.lifetime_overview.as_deref())
                .and_then(|lifetime| lifetime.year.as_ref());
        let mut billing = self.billing.lock().expect("Billing");
        billing.set_codex_account(self.codex_limits.verified_presentation_key(Utc::now()));
        billing.frame(day, self.currency.billing_rates(), month, year)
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

    fn discord_today(&self, ctx: &Context) -> Option<crate::discord_presence::Today> {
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
        if self.discord.counts_all() && self.all_devices.any() {
            let usage = self.all_usage().for_period(Period::Today);
            let estimate = estimate.and_then(|_| {
                let (cost, unpriced) = usage.pricing?.pricing_totals();
                let known = unpriced == 0 && cost.is_finite() && cost >= 0.0;
                known.then(|| {
                    self.currency
                        .display()
                        .cost(cost, usage.tokens()?, 0)
                        .into()
                })
            });
            return crate::discord_presence::Today::new(
                snapshot.day,
                usage.tokens()?,
                Tool::ALL.into_iter().zip(usage.totals?),
                estimate.flatten(),
                detail_tokens::compact(ctx),
            );
        }
        crate::discord_presence::Today::new(
            snapshot.day,
            snapshot.total.into(),
            snapshot
                .tools
                .iter()
                .map(|(&tool, tokens)| (tool, u128::from(tokens.total()))),
            estimate,
            detail_tokens::compact(ctx),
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

    /// Whether the dock, the bubble or the tray shows the Codex quota, the
    /// Claude quota or the live rate. The quota alerts need both quotas too.
    fn surface_wants(&self) -> [bool; 3] {
        let surfaces = [
            self.edge_dock.wants(),
            self.bubble.wants(),
            self.tray.wants(),
        ];
        let alerts = [self.plugins.alerts(); 2];
        std::array::from_fn(|index| {
            surfaces.iter().any(|wanted| wanted[index]) || alerts.get(index) == Some(&true)
        })
    }

    /// Every enabled provider in the saved order, with the last reading of each account.
    fn limit_states(&self) -> Vec<limit_readings::State> {
        let now = Utc::now();
        let codex = self.quota.as_ref();
        let codex = codex.and_then(|quota| Quota::local_codex(quota, now));
        let claude = self.claude_quota.and_then(|quota| quota.quota(now));
        // The active Codex profile comes before the others.
        let mut states: Vec<_> = self.codex_limits.state(codex, now).into_iter().collect();
        states.extend(self.claude_limits.state(claude, now));
        states.extend(self.limit_checks.states());
        self.claude_limits.leave_out_known(&mut states, now);
        states.extend(self.limit_reports.states());
        let mut shown = self.limit_providers.shown();
        shown.retain(|entry| !self.limit_providers.rests(entry, &self.limit_credentials));
        if self.benchmark {
            let fixtures = self.limit_reports.states();
            let fixtures = fixtures.map(|state| state.provider.entry());
            shown.extend(fixtures.filter(|entry| !self.limit_providers.enabled(entry.id)));
        }
        limit_readings::arrange(shown, states)
    }

    /// Sends the quota alerts of new readings as notifications. `open` is the Limits page.
    fn send_alerts(&mut self, read: bool, open: bool, ctx: &Context) {
        self.plugins
            .set_notifies(self.tray.notifies() || self.benchmark);
        let language = desktop_locale::language_of(ctx);
        if self.plugins.take_test() && !self.benchmark {
            let text = language.phrase("This is a test. Your quota is not low.");
            self.tray
                .notify(language.phrase("AI Tool Limits"), text, false);
        }
        self.sync_quota_demand();
        if !read || self.quitting || !self.plugins.watches(open) {
            return;
        }
        let now = Utc::now();
        let active = self.codex_limits.active_slot();
        let accounts = self.limit_accounts.iter();
        let readings = accounts.flat_map(|account| account.sessions(ctx, active, now));
        let legacy = self.codex_limits.legacy_quota_alert(now);
        let Some(alerts) = self
            .plugins
            .observe_quota(readings.collect(), open, now, legacy)
        else {
            return;
        };
        self.report_plugins_after_draw = true;
        if self.benchmark || alerts.is_empty() {
            return;
        }
        // Windows shows only the last of several, so one notification has them all.
        let low = alerts.iter().any(|alert| alert.kind == QuotaKind::Low);
        if let [alert] = &alerts[..] {
            self.tray.notify(&alert.title(language), &alert.text, low);
            return;
        }
        let lines = alerts.iter().map(|alert| {
            let text = alert.text.lines().next().unwrap_or_default();
            format!("{} · {text}", alert.title(language))
        });
        let lines: Vec<_> = lines.collect();
        self.tray
            .notify(language.phrase("AI Tool Limits"), &lines.join("\n"), low);
    }

    /// Reads the limits again for every view and surface.
    fn read_limits(&mut self) -> Vec<Quota> {
        self.limit_credentials.open_names();
        let mut states = self.limit_states();
        self.limit_providers.join(&mut states, Utc::now());
        let computer = self.hub_receiver.computer();
        let interval = self.limit_settings.saved().interval();
        let changed = self.shared_limits.update(&states, computer, interval);
        if changed {
            self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
        }
        let spend = self
            .android_sync
            .as_ref()
            .is_some_and(|sync| sync.choices().spend);
        self.shared_limits.host(self.hub.as_mut(), changed, spend);
        let own_hub = self.hub.as_ref().map(|hub| hub.address);
        let mut states = self.shared_limits.add_others(
            states,
            self.hub.as_ref(),
            self.hub_receiver.limits(own_hub),
            computer,
        );
        self.limit_providers.trim(&mut states);
        let hub = &self.hub_receiver;
        let accounts = limits_view::ordered_accounts(states.clone(), |slot, key| {
            let named = key.and_then(|key| hub.provider_label(key.provider, &key.key));
            let joined = || self.limit_providers.joined_with(slot?);
            let named = named.or_else(|| self.limit_credentials.name(slot?));
            let named = named.or_else(|| self.limit_credentials.name(joined()?));
            let named = named.or_else(|| self.codex_limits.profile_name(slot?));
            let own = slot.and_then(|slot| self.limit_providers.account_place(slot));
            let shared = key.and_then(|key| hub.provider_rank(key));
            let rank = own
                .map(|rank| (0, rank))
                .or_else(|| shared.map(|rank| (1, rank)));
            let shared = shared.filter(|_| hub.shares_account_order());
            ((rank, named.map(Into::into)), shared)
        });
        if self.limit_accounts != accounts {
            self.limit_accounts = accounts;
            self.edge_dock.invalidate();
            let accounts = limits_view::billing_accounts(&self.limit_accounts, computer);
            let mut billing = self.billing.lock().expect("Billing");
            billing.set_limit_accounts(accounts);
        }
        if self.benchmark {
            let reported = self.limit_reports.account_names(&self.limit_accounts);
            if self.reported_accounts != reported {
                self.reported_accounts.clone_from(&reported);
                emit_benchmark(BenchmarkEvent::ToolAccountCards { cards: reported });
            }
        }
        let read = |state: &limit_readings::State| (state.provider, state.quota.is_some());
        self.edge_dock.connect(states.iter().map(read));
        limit_readings::running(limits_view::owned(&self.limit_accounts), Utc::now())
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
        if !visible && !system::can_hide(self.tray.is_missing()) {
            // Nothing would bring the window back.
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            return;
        }
        if visible && self.setup.holds_main() {
            self.setup.focus(ctx);
            return;
        }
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
            self.leave_limits();
        } else if !self.visible {
            self.chrome.refresh_native_on_show();
        }
        if !visible && let Some(settings) = &mut self.android_sync {
            settings.conceal();
        }
        if let Some(window) = self.chrome.window() {
            self.popover.end_preview(window, visible);
            if visible && !self.visible {
                if tray_only {
                    self.popover.open_at_tray(window, self.tray.icon_bounds());
                } else {
                    self.placement.reopen_normal(window);
                }
            }
        }
        self.tray_start = false;
        self.hide_after_frame = false;
        self.quit_after_dashboard = false;
        if visible && !std::mem::replace(&mut self.visible, visible) {
            self.open_limits(ctx);
        }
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

    fn follow_placement(&mut self, ctx: &Context, window: HWND) {
        self.placement.restore(window);
        let at_tray = self.tray.presence().tray_only;
        if self.visible
            && !self.hide_after_frame
            && !at_tray
            && self.chrome.window_mode().can_maximize()
            && self.placement.take_maximized(window)
        {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
        // Beside the bubble the window isn't where it belongs.
        if self.visible && !self.popover.is_preview() {
            self.placement.follow(ctx, window, at_tray);
        }
    }

    fn preview_from_bubble(&mut self, ctx: &Context, bubble: surface::Rect) {
        let floating = self.chrome.window_mode() == chrome::WindowMode::Floating;
        if let Some(window) = self.chrome.window()
            && (!self.visible || system::is_minimized(ctx, window))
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

    /// Hands new usage to the notch panel, the widgets and iCloud Drive.
    #[cfg(target_os = "macos")]
    fn follow_companions(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let today = Local::now().date_naive();
        let reports = self.recent_models.as_ref().zip(self.lifetime.as_ref());
        let current = self.collection_error.is_none()
            && self.recent_models_error.is_none()
            && self.lifetime_error.is_none()
            && !self.snapshot_saved
            && reports.is_some_and(|(recent, all)| recent.today.day == today && all.day == today);
        let told = Some((self.usage_revision, current));
        if self.companions_told != told {
            self.companions_told = told;
            let reports = reports.filter(|_| current);
            let reports = reports
                .map(|(recent, all)| [&recent.today, &recent.month, all].map(ModelReport::clone));
            self.companions.take(reports);
        }
        let window = frame_window(frame).unwrap_or(native::NO_WINDOW);
        self.companions.update(ctx, window);
        if self.benchmark {
            let state = self.companions.evidence();
            if self.reported_companions != state {
                self.reported_companions.clone_from(&state);
                emit_benchmark(BenchmarkEvent::Mac { state });
            }
        }
    }

    /// Brings the window back when the panel with its icon goes away.
    #[cfg(not(windows))]
    fn follow_desktop(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let hidden = !self.visible && !self.quitting && !self.setup.holds_main();
        if hidden && !system::can_hide(self.tray.is_missing()) {
            self.set_visible(ctx, true);
        }
        if self.benchmark {
            let shown = system::Shown::of(
                frame,
                self.visible,
                self.tray.is_registered(),
                self.startup.enabled(),
            );
            if self.reported_desktop != shown {
                self.reported_desktop.clone_from(&shown);
                if let Some(shown) = shown {
                    emit_benchmark(BenchmarkEvent::Desktop { shown });
                }
            }
        }
    }

    fn quit(&mut self, ctx: &Context) {
        self.dashboard_window.close(ctx, self.benchmark);
        self.quitting = true;
        self.currency.settle();
        self.configure_limits();
        self.collection_settings.stop_cursor_sync();
        self.codex_limits.close();
        self.claude_limits.close();
        self.limit_list.close();
        self.limit_reports.close();
        self.bubble.flush();
        self.tray.flush();
        self.placement.flush();
        if self.export.in_progress() {
            self.message = Some("Finishing the export before quitting.");
        }
        ctx.request_repaint();
    }

    fn refresh(&mut self) {
        self.message = None;
        self.refresh_button.usage = self.collector.refresh();
        self.collection_settings.refresh_cursor();
        self.collection_settings.refresh_tools();
        self.refresh_limits();
    }

    /// Checks the background limits again now. A provider that asked for fewer requests
    /// keeps its wait.
    fn refresh_limits(&mut self) {
        self.limit_checks.refresh(None);
        self.codex_limits.check_again();
    }

    /// Reads Codex and Claude Code for the Limits page, unless the background already does.
    /// Reads the limits for a person who opened their page and can see it. As the first
    /// view it asks nothing at launch or in the tray.
    fn open_limits(&mut self, ctx: &Context) {
        if self.page == Page::Limits && self.limits_opened && self.visible {
            for limits in self.limit_readers() {
                if !limits.in_background() {
                    limits.refresh(ctx);
                }
            }
        }
    }

    fn open_home(&mut self, ctx: &Context) {
        self.period = self.home_settings.default_range();
        self.set_page(Page::Usage, ctx);
        self.set_visible(ctx, true);
    }

    fn set_page(&mut self, page: Page, ctx: &Context) {
        let opened = std::mem::replace(&mut self.limits_opened, page == Page::Limits);
        let changed = self.page != page;
        if changed || page == Page::Settings {
            self.show_page(page, ctx);
        }
        if changed || !opened {
            self.open_limits(ctx);
        }
    }

    fn show_page(&mut self, page: Page, ctx: &Context) {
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
        self.leave_limits();
        if self.page == Page::Settings && page != Page::Settings {
            self.plugins.leave_settings();
        }
        if page == Page::Settings && self.page != Page::Settings {
            self.settings.return_to = self.page;
        }
        let returning_to_sessions =
            self.page == Page::Settings && self.settings.return_to == Page::Sessions;
        if page == Page::Sessions
            && !returning_to_sessions
            && self.session_view.home_target.is_none()
        {
            let range = self.period.session_range();
            self.session_view.open_from_home(None, range);
            self.session_view.range = range;
        }
        // Settings lies over the view, so a visit there keeps the way back.
        self.opened_from_home &= page == Page::Settings
            || (self.page == Page::Settings && page == self.settings.return_to);
        if page != self.page {
            motion::open_view(ctx);
        }
        self.page = page;
        self.refresh_button.leave();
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
        self.dashboard_window
            .sync_pages(ctx, self.plugins.dashboard_pages());
    }

    fn open_dashboard_window(&mut self, ctx: &Context) {
        self.sync_dashboard_settings(ctx);
        self.dashboard_window.open(ctx);
        self.sync_detail_visibility(ctx);
    }

    fn open_recap(&mut self, ctx: &Context) {
        self.open_dashboard_window(ctx);
        self.dashboard_window.play_recap(ctx);
        self.sync_detail_visibility(ctx);
        self.recap_invite.settle(Local::now().date_naive());
    }

    /// Offers the recap of the year in its season.
    fn invite_to_recap(&mut self, ui: &Ui) {
        let active = self.lifetime_overview.as_deref();
        let active = active
            .filter(|report| report.dates_complete)
            .map(|report| &*report.active_dates);
        self.recap_invite
            .consider(Local::now().date_naive(), active);
        if self.recap_invite.ask(ui, self.lifetime.as_ref()) {
            self.open_recap(ui.ctx());
        }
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
        let separate_dashboard = self.dashboard_window.overview_period().is_some()
            || self.dashboard_window.showing_system();
        let home_sessions = || {
            let mut sections = self.home_settings.sections();
            sections.any(|section| section == home::Section::Sessions)
        };
        let preview_rows = if visible && self.page == Page::Usage && home_sessions() {
            self.home_settings
                .session_row_count()
                .max(HOME_DEFAULT_ROWS)
        } else if separate_dashboard || (visible && (overview || local_session_list)) {
            HOME_DEFAULT_ROWS
        } else {
            0
        };
        // Each provider has a card of the dock with its own latest ones.
        let dock = self.edge_dock.wants_sessions();
        // Other devices show which sessions run while this window is closed.
        let shared = self.hub_choices.iter().any(|(_, details)| *details);
        let rows = match (dock, shared) {
            (true, _) => HOME_MAX_ROWS,
            (false, true) => preview_rows.max(HOME_DEFAULT_ROWS),
            (false, false) => preview_rows,
        };
        self.collector.watch_home_sessions(rows, preview_rows == 0);
        let live_rate = self.home_settings.show_live_rate()
            || self.dashboard_window.show_velocity()
            || self.dashboard_window.needs_flow_rate()
            || self.surface_wants()[2]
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
                    dashboard::project_range(self.period)
                        .map(DetailView::Projects)
                        .unwrap_or(DetailView::ModelTrends {
                            pricing: false,
                            extended: false,
                        }),
                ),
                (Page::Dashboard, DashboardTab::Activity) | (Page::Trends, _) => {
                    Some(DetailView::Activity)
                }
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
            Some(DetailView::ModelTrends { .. }) => {
                self.model_trends_error = None;
                self.model_trends = None;
            }
            Some(DetailView::DashboardWork(_) | DetailView::Recap) | None => (),
        }
        self.detail_revision = self
            .collector
            .watch_detail(DetailSurface::Main, self.detail_view);
    }

    fn usage_view(&self, today: NaiveDate) -> UsageView<'_> {
        UsageView::current(
            today,
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        )
        .with(&self.all_devices)
    }

    fn model_usage_ui(&mut self, ui: &mut Ui) {
        // The view changes while its report is open.
        let data = UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        )
        .with(&self.all_devices);
        let usage = data.detail_for_period(
            self.period,
            self.usage_freshness(),
            &self.retained_history_days,
        );
        let range_error = match self.period {
            Period::Today => None,
            Period::AllTime => self.lifetime_error,
            _ => self.history_error,
        };
        if let Some(report) = usage.pricing {
            if self.benchmark {
                report_models_period(ui, self.period, self.home_settings.middle_range(), report);
            }
            let currency = self.currency.display();
            self.models_view
                .show(ui, report, currency, &self.model_settings);
        } else {
            let (error, read) = match self.period {
                Period::AllTime => (None, self.lifetime_reconciled),
                _ => (self.recent_models_error, self.recent_models.is_some()),
            };
            let failed = range_error.or(error).is_some();
            let pending = !failed && !read;
            // The line below the total already tells about errors and missing totals.
            let reason = (!failed && usage.totals.is_some()).then(|| match pending {
                true => desktop_locale::text(ui, Text::CollectingUsage),
                false => "Model details unavailable for these totals.",
            });
            usage_rows::ghosts(ui, reason, pending);
        }
    }

    fn session_history_ui(&mut self, ui: &mut Ui) {
        self.sync_detail_visibility(ui.ctx());
        if self.hub_receiver.remote_sessions() {
            self.session_view.watch_turns(&self.collector, false);
            self.hub_receiver.sessions_ui(ui);
            return;
        }
        if self.session_view.selected.is_none() {
            self.devices_note_ui(ui);
        }
        let today = Local::now().date_naive();
        let tool = self.session_view.tool;
        let tool = tool.filter(|_| self.session_view.range == self.period.session_range());
        self.session_view.tool_usage = tool.and_then(|tool| {
            let usage = self.usage_view(today).detail_for_period(
                self.period,
                self.usage_freshness(),
                &self.retained_history_days,
            );
            let report = usage.pricing?;
            let total = report.tools.values().map(SessionTotals::of);
            let total = total.reduce(SessionTotals::and)?;
            Some([SessionTotals::of(report.tools.get(&tool)?), total])
        });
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
        self.sync_detail_visibility(ui.ctx());
        self.devices_note_ui(ui);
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
        let page = self.dashboard_window.plugin_page();
        let models = page == Some(DashboardPage::ModelIntelligence);
        if !self.dashboard_window.showing_recap() && self.recap_desk.clear() {
            crate::desktop_look::draw_glyphs_anew(ctx);
        }
        let lists = self.dashboard_window.overview_period().is_some()
            || self.dashboard_window.showing_recap();
        if !lists || self.dashboard_window.device_scope().is_none() {
            self.device_desk = Default::default();
        }
        let pages = self.plugins.dashboard_pages();
        self.dashboard_window.limit_models(
            pages.contains(&DashboardPage::ModelIntelligence),
            self.plugins.reads_models(Plugin::ModelIntelligence),
        );
        let reading = self.plugins.watch_models(models, ctx);
        if models {
            if let Some(reading) = reading {
                let request = self.dashboard_window.models_request();
                let usage = request.map(|(period, scope)| usage_query::Reply {
                    period,
                    scope,
                    answer: self.model_totals(Plugin::ModelIntelligence, period, ctx),
                });
                let frame = model_intelligence::Frame { reading, usage };
                self.dashboard_window.publish_model_intelligence(ctx, frame);
            }
            return;
        }
        let shares_detail = self.dashboard_window.shares_detail(self.detail_view);
        if let Some(period) = self.dashboard_window.overview_period() {
            if let Some(scope) = self.dashboard_window.device_scope() {
                let derived = period.derived();
                let wants_activity = self.dashboard_window.overview_activity_selected();
                let histories = self.device_histories(&scope, true, ctx);
                let now = Utc::now();
                let today = now.with_timezone(&Local).date_naive();
                let tick = Instant::now();
                let local_velocity = if scope.local_usage() {
                    self.live_rate.velocity(tick, |model| {
                        model_settings::label(&self.model_settings.aliases, model)
                    })
                } else {
                    Default::default()
                };
                let local_rate = local_velocity.current;
                let rates = self
                    .dashboard_window
                    .scoped_rates(&scope, local_velocity, now, tick);
                let peer_models = self.dashboard_window.scoped_peer_report(
                    &scope,
                    period,
                    histories.as_ref(),
                    now,
                );
                let activity = if wants_activity {
                    self.dashboard_window.prepare_device_activity(
                        &scope,
                        histories.clone(),
                        today,
                        &self.model_settings.aliases,
                    )
                } else {
                    None
                };
                let lifetime = if scope.local_usage() {
                    self.dashboard_lifetime()
                } else {
                    (dashboard_window::DeviceUsage::default(), None)
                };
                // The most used model of all devices, counted together.
                let model = self.dashboard_window.every_device().then(|| {
                    let models = self.read_model_totals(Period::AllTime, ctx);
                    usage_query::top_model(&models, &self.model_settings.aliases)
                });
                let summary = self.dashboard_window.prepare_scoped_summary(
                    &scope,
                    histories.clone(),
                    lifetime,
                    now,
                    &self.model_settings.aliases,
                    model.flatten(),
                );
                let (own_usage, own_models) = self.dashboard_device_accounting(period, derived);
                let (local, local_models) = if scope.local_usage() {
                    (own_usage, own_models)
                } else {
                    (dashboard_window::DeviceUsage::default(), None)
                };
                if let Some(wait) = histories
                    .as_deref()
                    .and_then(|history| scope.next_history_day(history, now))
                    .and_then(|end| (end - now).to_std().ok())
                {
                    ctx.request_repaint_after(wait);
                }
                let read = |scope: &dashboard_window::DeviceState, local| match derived {
                    Some(range) => histories
                        .as_deref()
                        .and_then(|history| scope.retained_usage(range, history, local, now))
                        .unwrap_or_default(),
                    None => scope.usage(period, local, now),
                };
                let usage = if derived.is_some() {
                    read(&scope, local)
                } else {
                    scope.usage_with_history(period, local, histories.as_deref(), now)
                };
                let picker = scope.picker(
                    period,
                    own_usage,
                    histories.as_deref(),
                    rates.peers.clone(),
                    now,
                );
                let models = if usage.tokens.is_some() && !usage.partial() {
                    peer_models.map(|report| {
                        let mut report = (*report).clone();
                        if let Some(local) = local_models {
                            report.add_own(local);
                        }
                        report.into_model_report(today)
                    })
                } else {
                    None
                };
                let own = scope.local_usage().then_some(device_work::Device {
                    name: None,
                    kind: crate::device_kind::host(),
                    system: system::NAME.to_owned(),
                    stale: false,
                    observed_at: None,
                    usage: local,
                    rate: local_rate,
                    work: Default::default(),
                });
                let peers = scope.peers().map(|peer| device_work::Device {
                    name: Some((peer.id.clone(), peer.name.clone())),
                    kind: peer.kind,
                    system: peer.system.clone(),
                    stale: peer.stale,
                    observed_at: peer.observed_at.or(peer.received_at),
                    usage: read(&scope.alone(&peer.id), Default::default()),
                    rate: rates.peers.get(&peer.id).copied(),
                    work: Default::default(),
                });
                let devices = own.into_iter().chain(peers).collect();
                let work = self.device_work_frame(&scope, period, devices, ctx);
                let mut frame = dashboard::OverviewFrame::for_devices(
                    period,
                    usage,
                    self.currency.display(),
                    work,
                    models.as_ref(),
                );
                frame.limits = self.scoped_dashboard_limits(&scope);
                frame.activity = activity;
                frame.history_summary = Some(summary);
                frame.set_scoped_rates(rates, self.home_settings.rate_unit());
                self.dashboard_window.publish_device_picker(ctx, picker);
                self.dashboard_window.publish_device_usage(
                    ctx,
                    &scope,
                    period,
                    (usage, frame),
                    self.benchmark,
                );
                return;
            }
            if let Some(scope) = self.dashboard_window.local_device_scope() {
                let derived = period.derived();
                let histories = self.device_histories(&scope, derived.is_some(), ctx);
                let now = Utc::now();
                let rates = self.dashboard_window.scoped_rates(
                    &scope,
                    Default::default(),
                    now,
                    Instant::now(),
                );
                let (local, _) = self.dashboard_device_accounting(period, derived);
                let picker = scope.picker(period, local, histories.as_deref(), rates.peers, now);
                self.dashboard_window.publish_device_picker(ctx, picker);
            }
            let today = Local::now().date_naive();
            if self.dashboard_window.activity_frame_needed(today) {
                let (activity, report) = if shares_detail {
                    (&self.activity_view, self.model_trends.as_ref())
                } else {
                    let (report, _) = self.dashboard_window.trend_details();
                    (&self.dashboard_window.activity, report)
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
                        today,
                        days,
                        report,
                        &self.model_settings.aliases,
                        peak,
                        status,
                    ));
            }
            let details = if shares_detail {
                self.primary_overview_details()
            } else {
                self.dashboard_window.overview_details()
            };
            let mut frame = self.prepare_dashboard_overview(period, details, true);
            if let Some(scope) = self.dashboard_window.local_device_scope() {
                frame.limits = self.scoped_dashboard_limits(&scope);
            }
            frame.activity = self.dashboard_window.activity_frame();
            let (work, error) = self.dashboard_window.work();
            frame.work = work.filter(|report| report.projects.day == today);
            frame.work_error = error.is_some();
            self.dashboard_window.publish_overview(ctx, frame);
        } else if let Some(query) = self.dashboard_window.trend_query() {
            if let Some(scope) = self.dashboard_window.device_scope() {
                let today = Local::now().date_naive();
                let source = self.device_histories(&scope, true, ctx);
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
            let frame = self.billing_frame();
            self.dashboard_window.publish_subscriptions(ctx, frame);
        } else if self.dashboard_window.showing_recap() {
            let frame = self.recap_frame(ctx);
            self.dashboard_window.publish_recap(ctx, frame);
        }
    }

    /// The Hub that gets the readings of this device, and what it calls the device. One this app
    /// is connected to comes before its own.
    fn monitor_hub(&self) -> (Option<crate::hub_endpoint::Endpoint>, String) {
        let own = self.hub.as_ref();
        let hosted = own.map(|hub| hub.address);
        if let Some(hub) = own.filter(|_| self.hub_receiver.shares_usage(hosted).is_none()) {
            return (hub.endpoint(), crate::hub::LOCAL_DEVICE_ID.to_owned());
        }
        let device = self.hub_receiver.computer().to_owned();
        (self.hub_receiver.endpoint(), device)
    }

    /// Tells the monitor whether it is on and where its readings may go.
    fn sync_monitor(&mut self, ctx: &Context) {
        self.home_settings
            .set_monitor(self.monitor_settings.enabled());
        if !self.monitor_settings.enabled() {
            self.monitor.bind(None);
            self.dashboard_window.offer_system(ctx, None);
            return;
        }
        let (hub, device) = self.monitor_hub();
        let target = hub.as_ref().map(|hub| system_monitor::target(hub, &device));
        let share = self.monitor_settings.shares(target.as_deref());
        self.monitor
            .bind(Some(crate::system_monitor::service::Binding {
                device: device.clone(),
                hub,
                share,
            }));
        let frame = if self.dashboard_window.showing_system() {
            self.monitor_frame(device, ctx)
        } else {
            system_monitor::Frame::default()
        };
        self.dashboard_window.offer_system(ctx, Some(frame));
    }

    /// Opens the monitor in the Dashboard at a metric of this computer, or at all devices.
    fn open_system(&mut self, ctx: &Context, metric: Option<system_monitor::Metric>) {
        if self.monitor_settings.enabled() {
            self.dashboard_window.open(ctx);
            self.sync_monitor(ctx);
            self.dashboard_window.open_system(ctx, metric);
        }
    }

    /// The devices with what their sessions do, for the page of the monitor.
    fn monitor_frame(&mut self, device: String, ctx: &Context) -> system_monitor::Frame {
        let scope = self.dashboard_window.devices();
        let (now, tick) = (Utc::now(), Instant::now());
        let velocity = self.live_rate.velocity(tick, |model| model);
        let rate = velocity.current;
        let unit = crate::live_rate::RateUnit::TokensPerSecond;
        let mut models: Vec<_> = velocity
            .models
            .iter()
            .map(|row| (row.model.clone(), unit.of(row.usage)))
            .collect();
        models.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let rates = self
            .dashboard_window
            .scoped_rates(&scope, velocity, now, tick);
        let sessions = self.home_sessions.iter();
        let own = system_monitor::Machine {
            id: device,
            name: devices::computer_name().to_owned(),
            kind: crate::device_kind::host(),
            system: crate::this_system::release().0,
            stale: false,
            sessions: sessions
                .filter(|session| session.state(now) != crate::session_activity::State::Idle)
                .count(),
            rate: rate.map(|(rate, _)| rate.value(unit)),
            models,
        };
        let mut frame = system_monitor::Frame::new(own, &scope, &rates.peers);
        let range = crate::projects::ProjectRange::Today;
        if let Some(Ok(works)) = self.device_works(&scope, range, ctx) {
            let today = Local::now().date_naive();
            let work = self.device_desk.together(&works, None, range, today);
            let sessions = work.report.home_sessions(usize::MAX);
            frame.count_sessions(&sessions, now);
        }
        frame
    }

    /// What the other devices share of their sessions and projects.
    fn device_works(
        &mut self,
        scope: &dashboard_window::DeviceState,
        range: crate::projects::ProjectRange,
        ctx: &Context,
    ) -> Option<Result<DeviceWorks, &'static str>> {
        let hubs = (&self.hub, &self.hub_receiver);
        Self::works_of(&mut self.device_desk, hubs, scope, range, ctx)
    }

    /// The Dashboard and the main window can show different devices and days.
    fn works_of(
        desk: &mut device_work::Desk,
        (hub, receiver): (&Option<Hub>, &hub_receiver::Receiver),
        scope: &dashboard_window::DeviceState,
        range: crate::projects::ProjectRange,
        ctx: &Context,
    ) -> Option<Result<DeviceWorks, &'static str>> {
        let endpoint = || {
            if scope.uses_hosted_hub() {
                hub.as_ref()?.endpoint()
            } else {
                receiver.endpoint()
            }
        };
        let today = Local::now().date_naive();
        let hidden = receiver.hides_titles();
        desk.works(scope, range, today, endpoint, hidden, ctx)
    }

    /// The devices that the main window adds to this computer.
    fn other_devices(&self) -> Option<dashboard_window::DeviceState> {
        let feed = self.all_devices.feed().filter(|_| self.all_devices.any())?;
        let mut scope = dashboard_window::DeviceState::default();
        scope.sync(Some(feed.clone()));
        Some(scope)
    }

    /// What they share for a list of the main window.
    fn main_works(
        &mut self,
        range: crate::projects::ProjectRange,
        ctx: &Context,
    ) -> Option<DeviceWorks> {
        let scope = self.other_devices()?;
        let hubs = (&self.hub, &self.hub_receiver);
        let works = Self::works_of(&mut self.main_desk, hubs, &scope, range, ctx);
        self.devices_note = match &works {
            None => Some("Loading the sessions and projects of other devices…"),
            Some(Err(_)) => Some("Could not read the sessions and projects of other devices."),
            Some(Ok(_)) => None,
        };
        works?.ok()
    }

    /// Why the other devices aren't in the list, or not with everything.
    fn devices_note_ui(&self, ui: &mut Ui) {
        if let Some(note) = self.devices_note {
            ui.small(desktop_locale::phrase(ui, note));
            ui.add_space(4.0);
        }
    }

    /// Puts the other devices into the list that the main window shows.
    fn join_devices(&mut self, ctx: &Context) {
        self.devices_note = None;
        match self.page {
            Page::Projects => {
                let range = self.project_view.range;
                let works = self.main_works(range, ctx);
                if let Some(works) = &works {
                    let today = Local::now().date_naive();
                    if self.main_desk.together(works, None, range, today).partial {
                        self.devices_note = Some(PARTIAL_DEVICES);
                    }
                }
                self.project_view.join(works);
            }
            Page::Sessions => {
                let range = self.session_view.range;
                let today = Local::now().date_naive();
                let works = self.main_works(range.into(), ctx);
                let work = works.map(|works| {
                    let desk = &mut self.main_desk;
                    let work = desk.together(&works, None, range.into(), today);
                    if work.partial {
                        self.devices_note = Some(PARTIAL_DEVICES);
                    }
                    Arc::clone(&work.report)
                });
                let titles = !self.session_settings.titles_hidden();
                let devices = &self.all_devices;
                self.session_view.join(work, titles, |id| devices.name(id));
            }
            _ => {}
        }
    }

    /// The sessions that the other devices worked on this month, the latest ones.
    fn other_home_sessions(&mut self, ctx: &Context) -> Vec<HomeSession> {
        const MOST: usize = 60;
        let range = crate::projects::ProjectRange::Month;
        let today = Local::now().date_naive();
        // The list on Home and the dock stay on this month, whatever a page shows.
        let Some(scope) = self.other_devices() else {
            return Vec::new();
        };
        let hubs = (&self.hub, &self.hub_receiver);
        let works = Self::works_of(&mut self.home_desk, hubs, &scope, range, ctx);
        let Some(Ok(works)) = works else {
            return Vec::new();
        };
        let work = self.home_desk.together(&works, None, range, today);
        let mut rows = work.report.home_sessions(MOST);
        for row in &mut rows {
            let name = row
                .device
                .as_deref()
                .and_then(|id| self.all_devices.name(id));
            row.device_name = name.map(|(name, _)| name);
        }
        if self.session_settings.titles_hidden() {
            for row in &mut rows {
                row.title = None;
            }
        }
        rows
    }

    fn device_work_frame(
        &mut self,
        scope: &dashboard_window::DeviceState,
        period: Period,
        mut devices: Vec<device_work::Device>,
        ctx: &Context,
    ) -> device_work::Frame {
        let today = Local::now().date_naive();
        let range = dashboard::work_range(period);
        let works = self.device_works(scope, range, ctx);
        let here = scope.local_usage();
        let (local, failed) = self.dashboard_window.work();
        let local = local.filter(|report| here && report.projects.day == today);
        // The sessions of the other devices don't wait for a failed scan of this one.
        let known = !here || local.is_some() || failed.is_some();
        let error = matches!(works, Some(Err(_)));
        let work = works.and_then(Result::ok).filter(|_| known);
        let work = work.map(|works| {
            self.device_desk
                .together(&works, local.as_ref(), range, today)
        });
        let now = Utc::now();
        let others = work
            .as_ref()
            .map(|work| work.report.home_sessions(usize::MAX));
        for device in &mut devices {
            device.work = match (&device.name, &others) {
                (None, _) => {
                    let mut own = self.home_sessions.to_vec();
                    if let Some(work) = &work {
                        work.report.name_projects(&mut own);
                    }
                    device_work::Work::of(&own, now)
                }
                (Some((id, _)), Some(others)) => {
                    let own = |session: &&HomeSession| session.device.as_deref() == Some(id);
                    device_work::Work::of(others.iter().filter(own), now)
                }
                _ => Default::default(),
            };
        }
        // The ones that work come first.
        devices.sort_by_key(|device| {
            let live = device
                .live_rate(Instant::now())
                .is_some_and(|rate| rate > 0.0);
            std::cmp::Reverse((device.work.active, live, device.usage.tokens))
        });
        device_work::Frame {
            work,
            error,
            live: if here {
                Arc::clone(&self.home_sessions)
            } else {
                Default::default()
            },
            aliases: self.model_settings.aliases.clone(),
            devices,
        }
    }

    /// The histories of the devices on a Hub. The recap keeps what it can only learn now.
    fn device_histories(
        &mut self,
        scope: &dashboard_window::DeviceState,
        needed: bool,
        ctx: &Context,
    ) -> Option<Arc<crate::hub::history::dashboard::DeviceHistories>> {
        let hosted = scope.uses_hosted_hub();
        let external = needed && !hosted || self.all_devices.reading();
        let external = self.hub_receiver.dashboard_history(external, ctx);
        let histories = if hosted {
            needed
                .then(|| self.dashboard_window.dashboard_hosted_history())
                .flatten()
        } else {
            external
        }?;
        self.recap_invite.note_devices(scope, &histories);
        Some(histories)
    }

    /// What the page of the recap tells, once it is known.
    fn recap_frame(&mut self, ctx: &Context) -> Option<Result<recap::Frame, &'static str>> {
        // Whoever opens the page has seen the recap.
        self.recap_invite.settle(Local::now().date_naive());
        let scope = self.dashboard_window.device_scope();
        let histories = match &scope {
            Some(scope) => Some(self.device_histories(scope, true, ctx)?),
            None => None,
        };
        let range = crate::projects::ProjectRange::AllTime;
        let works = scope
            .as_ref()
            .and_then(|scope| self.device_works(scope, range, ctx)?.ok());
        let report = match self.dashboard_window.recap_report()? {
            Ok(report) => report,
            Err(error) => return Some(Err(error)),
        };
        let billing = self.billing.lock().expect("Billing");
        let rates = self.currency.billing_rates();
        let every = self.dashboard_window.every_device();
        let data = self.recap_desk.gather(
            report,
            (scope.as_ref().zip(histories)).map(|(scope, histories)| (scope, histories, works)),
            Local::now().date_naive(),
            desktop_locale::language_of(ctx),
            every.then_some((&*billing, rates)),
            &self.recap_invite,
        );
        Some(Ok(recap::Frame::new(data, self.currency.display())))
    }

    fn dashboard_ui(&mut self, ui: &mut Ui) {
        dashboard::tabs(ui, &mut self.dashboard_tab);
        ui.add_space(8.0);
        if self.dashboard_tab == DashboardTab::Overview {
            self.dashboard_overview(ui);
            return;
        }
        let today = Local::now().date_naive();
        self.sync_detail_visibility(ui.ctx());
        let history = self
            .history
            .as_ref()
            .filter(|history| history.through == today);
        page_scroll()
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
    }

    fn publish_hub(&mut self) {
        self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
        if let Some(hub) = &mut self.hub
            && let Some((snapshot, observed)) = self.snapshot.as_ref().zip(self.hub_observed_at)
            && !self.snapshot_saved
            && !self.snapshot_partial
            && self.usage_senders[0].sends()
        {
            hub.set_collection_interval(self.collection_settings.interval());
            let year = self
                .lifetime_overview
                .as_ref()
                .and_then(|all| all.year.as_ref());
            let usage = crate::hub_wire::Usage {
                snapshot,
                history: self.history.as_ref(),
                lifetime: self.lifetime.as_ref().filter(|_| !self.lifetime_saved),
                recent: self.recent_models.as_ref(),
                costs: year.map(|year| &year.days),
                archive: self
                    .lifetime_overview
                    .as_ref()
                    .and_then(|all| all.archive.as_ref())
                    .filter(|_| {
                        self.android_sync
                            .as_ref()
                            .is_some_and(|sync| sync.choices().lifetime_history)
                    }),
            };
            let usage = crate::hub::LocalUsage::new(self.hub_receiver.computer(), usage);
            hub.publish(usage, observed, self.hub_stale);
        }
    }

    /// Whether the connected Hub or the one in this app gets titles.
    fn shares_titles(&self) -> bool {
        self.own_hub_titles || self.hub_title_owner.is_some()
    }

    /// Sends this computer's usage from the app, unless an agent on it sends the same.
    fn follow_usage_sender(&mut self, own_hub: Option<std::net::SocketAddr>, ctx: &Context) {
        if self.quitting {
            return;
        }
        let hosted = own_hub.map(|address| crate::this_computer::hub_here(address.port()));
        let connected = self.hub_receiver.shares_usage(own_hub);
        let hubs = [
            hosted.as_deref(),
            connected.filter(|_| connected != hosted.as_deref()),
        ];
        let mut started = [false; 2];
        for ((sender, hub), started) in self.usage_senders.iter_mut().zip(hubs).zip(&mut started) {
            let ctx = ctx.clone();
            let wake = move || ctx.request_repaint_of(egui::ViewportId::ROOT);
            *started = sender.follow(hub, wake);
        }
        if let Some(hub) = &self.hub {
            if self.usage_senders[0].elsewhere() {
                hub.leave_out_local();
            } else if started[0] {
                // The app adds what an agent sent before.
                hub.remove_device(self.hub_receiver.computer());
            }
        }
        if started.contains(&true) {
            self.publish_hub();
            ctx.request_repaint();
        }
    }

    fn share_hub_usage(&mut self, ctx: &Context) {
        let own_hub = self.hub.as_ref().map(|hub| hub.address);
        self.follow_usage_sender(own_hub, ctx);
        let sends = !self.quitting && self.usage_senders[1].sends();
        let sharing = if sends {
            self.hub_receiver.session_sharing(own_hub)
        } else {
            SessionSharing::Off
        };
        self.hub_receiver.keep_last_summary(|id| {
            if self.snapshot_partial {
                return None;
            }
            let (snapshot, at) = self.snapshot.as_ref().zip(self.hub_observed_at)?;
            let usage = crate::hub_wire::Usage {
                snapshot,
                history: self.history.as_ref().filter(|_| self.history_reconciled),
                lifetime: Some(self.lifetime.as_ref().filter(|_| !self.lifetime_saved)?),
                recent: Some(self.recent_models.as_ref()?),
                costs: None,
                archive: None,
            };
            let interval = self.collection_settings.interval();
            // A Hub can keep the pages of sessions until the totals have another time.
            let at = at + chrono::TimeDelta::milliseconds(1);
            let mut device = crate::hub_wire::sender_periods(id, usage, at, interval);
            // It keeps the earlier limits as well, unless there are others without the spend.
            device["limits"] = self.shared_limits.upload(false)?;
            Some(device)
        });
        let mut own = (self.android_sync.as_ref())
            .filter(|_| own_hub.is_some())
            .map_or_else(own_hub::Choices::default, |sync| sync.choices());
        own.titles &= !self.session_settings.titles_hidden();
        self.collector
            .watch_hub_session_days(sharing.max(own.sharing()));
        let details = self.hub_receiver.shares_details();
        let sharing_sessions = sharing != SessionSharing::Off;
        let choices = [
            (sharing, details && sharing != SessionSharing::Off),
            (own.sharing(), own.details),
        ];
        if choices.iter().any(|(_, details)| *details) {
            self.hub_turns.follow(&self.home_sessions, Utc::now());
        } else {
            self.hub_turns = outgoing::Turns::default();
        }
        let earlier = std::mem::replace(&mut self.hub_choices, choices);
        if (choices.iter().zip(&earlier))
            .any(|(now, before)| now.0 < before.0 || (before.1 && !now.1))
        {
            // The same for the Hub that still gets usage.
            let at = &mut self.hub_observed_at;
            *at = at.map(|at| at + chrono::TimeDelta::milliseconds(1));
        }
        if !sharing_sessions && !own.sessions {
            self.hub_session_days = None;
        }
        let owner = sharing_sessions
            .then(|| self.hub_receiver.title_owner(own_hub))
            .flatten();
        let other_owner = owner != self.hub_title_owner.as_deref();
        let collected = self.hub_title_owner.is_some() || self.own_hub_titles;
        self.own_hub_titles = own.titles;
        // The titles stay while only one of the two Hubs starts or stops getting them.
        if other_owner || collected != (owner.is_some() || own.titles) {
            self.hub_title_owner = owner.map(Arc::from);
            self.hub_title_epoch = self.hub_title_epoch.wrapping_add(1).max(1);
            self.hub_title_names = None;
            self.hub_usage_version = self.hub_usage_version.wrapping_add(1);
        }
        let epoch = if self.shares_titles() {
            self.hub_title_epoch
        } else {
            0
        };
        self.collector.watch_hub_title_index(epoch);
        let freshness = self.usage_freshness();
        let observed = self
            .snapshot
            .as_ref()
            .zip(self.hub_observed_at)
            .filter(|_| freshness.snapshot && !self.snapshot_partial);
        let upload_interval = self.hub_receiver.upload_interval();
        let days_known = observed.zip(self.hub_session_days.as_ref()).is_some_and(
            |((snapshot, _), (day, rows))| {
                *day == snapshot.day && !matches!(rows, Err(SessionDayError::Unavailable))
            },
        );
        let sessions_ready = !sharing_sessions || days_known;
        let titles_ready = self.hub_title_owner.is_none() || self.hub_title_names.is_some();
        let complete = freshness.history
            && freshness.recent
            && freshness.lifetime
            && sessions_ready
            && titles_ready;
        let summary = hub_receiver::Summary::new(
            complete,
            self.history_reconciled,
            self.lifetime.is_some() && !self.lifetime_saved,
        );
        let year = self
            .lifetime_overview
            .as_ref()
            .and_then(|all| all.year.as_ref());
        let view = observed.map(|(snapshot, stamp)| outgoing::Known {
            usage: crate::hub_wire::Usage {
                snapshot,
                // The report builder checks these against Today. All Time can lag
                // behind it until a full scan when the two cannot be reconciled.
                history: self.history.as_ref().filter(|_| self.history_reconciled),
                lifetime: self.lifetime.as_ref().filter(|_| !self.lifetime_saved),
                recent: self.recent_models.as_ref(),
                costs: year.map(|year| &year.days),
                archive: self
                    .lifetime_overview
                    .as_ref()
                    .and_then(|all| all.archive.as_ref()),
            },
            stamp,
            days: self
                .hub_session_days
                .as_ref()
                .filter(|(day, _)| freshness.history && *day == snapshot.day)
                .map(|(_, days)| days),
            interval: self.collection_settings.interval(),
            untracked: self.collection_settings.config().untracked,
        });
        let spend = self.hub_receiver.shares_spend();
        let lifetime_history = self.hub_receiver.shares_lifetime_history();
        self.hub_receiver.offer_usage(
            observed.filter(|_| sends).map(|_| self.hub_usage_version),
            summary,
            own_hub,
            |id, sharing, connection| {
                view.as_ref()?.offer(outgoing::For {
                    device: id,
                    sharing,
                    details,
                    lifetime_history,
                    connection,
                    interval: upload_interval,
                    states: Arc::clone(&self.hub_turns.states),
                    titles: (self.hub_title_owner.clone())
                        .zip(self.hub_title_names.clone())
                        .map(|(owner, names)| crate::hub_client::Titles {
                            owner,
                            claims: false,
                            names,
                        }),
                    limits: self.shared_limits.upload(spend),
                })
            },
        );
        // The Hub in this app gets the sessions the same way.
        if self.quitting || !self.usage_senders[0].sends() {
            self.own_hub.leave();
            return;
        }
        let hub = self.hub.as_ref().zip(self.android_sync.as_ref());
        let device = self.hub_receiver.computer();
        self.own_hub.follow(
            hub.and_then(|(hub, sync)| Some((hub, sync.protected_secret()?))),
            device,
            own,
            view.as_ref().map(|view| own_hub::Observed {
                version: self.hub_usage_version,
                turns: self.hub_turns.version,
                day: view.usage.snapshot.day,
                ready: days_known && (!own.titles || self.hub_title_names.is_some()),
            }),
            || hub.and_then(|(hub, sync)| sync.endpoint(hub)),
            |connection| {
                view.as_ref()?.offer(outgoing::For {
                    device,
                    sharing: own.sharing(),
                    details: own.details,
                    lifetime_history: own.lifetime_history,
                    connection,
                    interval: std::time::Duration::ZERO,
                    states: Arc::clone(&self.hub_turns.states),
                    titles: (self.hub_title_names.clone())
                        .filter(|_| own.titles)
                        .map(|names| crate::hub_client::Titles {
                            owner: connection.to_string().into(),
                            claims: true,
                            names,
                        }),
                    // The Hub has them from this app already.
                    limits: None,
                })
            },
        );
        if let Some(wait) = self.own_hub.wait() {
            ctx.request_repaint_after(wait);
        }
    }

    /// Keeps the subscriptions in step with the connected Hub, or else with the one this app runs.
    fn sync_subscriptions(&self, ctx: &Context) {
        let own_hub = self.hub.as_ref().map(|hub| hub.address);
        let mut billing = self.billing.lock().expect("Billing");
        if let Some(link) = self.hub_receiver.subscriptions(own_hub) {
            billing.sync(Some(link), ctx, |exchange| {
                self.hub_receiver.exchange_subscriptions(exchange)
            });
        } else if let Some(hub) = &self.hub {
            let link = billing::Link::hosted(hub.subscriptions_version());
            billing.sync(Some(link), ctx, |exchange| {
                let ctx = ctx.clone();
                hub.exchange_subscriptions(exchange, move || {
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                });
                true
            });
        } else {
            #[cfg(target_os = "macos")]
            if self.companions.sync_subscriptions(&mut billing, ctx) {
                return;
            }
            billing.sync(None, ctx, |_| false);
        }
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

    /// What a page shows below its total.
    fn page_ui(&mut self, ui: &mut Ui, frame: &eframe::Frame, page: Page) {
        // Lists end just before the scroll bar.
        let list = matches!(
            page,
            Page::Tools
                | Page::Models
                | Page::Projects
                | Page::Devices
                | Page::Subscriptions
                | Page::TopUps
                | Page::ProviderStatus
        );
        let mut area = ui.available_rect_before_wrap();
        area.max.x -= if list { 2.0 } else { 0.0 };
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            self.page_content(ui, frame, page);
        });
    }

    fn page_content(&mut self, ui: &mut Ui, frame: &eframe::Frame, page: Page) {
        match page {
            Page::Settings => self.settings_ui(ui, frame),
            Page::Sessions => {
                self.session_history_ui(ui);
            }
            Page::Tools => {
                self.tools_usage_ui(ui);
            }
            Page::Models => {
                self.model_usage_ui(ui);
            }
            Page::Limits => {
                self.limits_page(ui);
            }
            Page::Leaderboard => {
                let mut page = self.leaderboard.lock().expect("Leaderboard");
                page.page(ui, self.currency.display());
            }
            Page::ProviderStatus => {
                self.provider_status.icons = display_options::Options::of(ui.ctx()).tool_icons;
                self.provider_status.page(ui);
            }
            Page::Devices => {
                self.devices_ui(ui);
            }
            Page::Trends => {
                self.trends_ui(ui);
            }
            Page::Dashboard => {
                self.dashboard_ui(ui);
            }
            Page::Projects => {
                self.projects_ui(ui);
            }
            Page::Subscriptions | Page::TopUps => {
                let kind = if page == Page::TopUps {
                    subscriptions::Kind::TopUp
                } else {
                    subscriptions::Kind::Subscription
                };
                let frame = self.billing_frame();
                let mut billing = self.billing.lock().expect("Billing");
                billing.page(ui, frame, kind);
            }
            Page::Usage => self.home_ui(ui),
        }
    }

    fn home_ui(&mut self, ui: &mut Ui) {
        if self.home_settings.shows(home::Section::Devices) {
            self.read_devices(ui.ctx());
        }
        let shows_sessions = self.home_settings.shows(home::Section::Sessions);
        let others = shows_sessions.then(|| self.other_home_sessions(ui.ctx()));
        let others = others.unwrap_or_default();
        // Without a record, the section takes no room.
        let mut billing = self
            .home_settings
            .shows(home::Section::Subscriptions)
            .then(|| self.home_billing_frame())
            .flatten();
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
        let titles = !self.session_settings.titles_hidden();
        let saved_sessions = snapshot
            .filter(|_| self.snapshot_saved && self.home_sessions.is_empty())
            .map(|snapshot| crate::usage::saved_home_sessions(snapshot, session_limit, titles))
            .unwrap_or_default();
        let home_sessions: &[HomeSession] = if saved_sessions.is_empty() {
            &self.home_sessions
        } else {
            &saved_sessions
        };
        let home_sessions = home_sessions.to_vec();
        let home_sessions = if others.is_empty() {
            home_sessions
        } else {
            crate::usage::with_other_devices(&home_sessions, &others)
        };
        let (home_limits, limit_options) = self.home_limits(ui.ctx());
        let active_days_range = self.home_settings.active_days_range();
        let lifetime = dashboard::verified_lifetime_overview(
            data,
            self.usage_freshness(),
            self.lifetime_overview.as_deref(),
        )
        .filter(|report| report.dates_complete);
        let lifetime_dates = (active_days_range == home::ActiveDaysRange::AllTime)
            .then_some(lifetime)
            .flatten()
            .map(|report| report.active_dates.as_ref());
        let calendar_metric = match self.home_settings.heatmap_metric() {
            activity_stage::Metric::Tokens => activity_home::CalendarMetric::Tokens,
            activity_stage::Metric::Cost => {
                let prices = lifetime.map(|report| &report.activity_prices);
                activity_home::CalendarMetric::Cost(self.all_devices.prices(prices))
            }
        };
        let activity = self
            .home_settings
            .sections()
            .any(home::Section::uses_activity)
            .then(|| {
                let others = Some(&self.all_devices);
                self.activity_view
                    .home(today, data.history, snapshot, lifetime_dates, others)
            });
        let usage = data.with(&self.all_devices).detail_for_period(
            self.period,
            self.usage_freshness(),
            &self.retained_history_days,
        );
        let range_error = match self.period {
            Period::Today => None,
            Period::AllTime => self.lifetime_error,
            _ => self.history_error,
        };

        let mut destination = None;
        let mut sessions_destination = None;
        let mut recap = false;
        let mut system = false;
        // The first section starts a little lower than the other views.
        ui.add_space(2.0);
        let fade = scroll_fade::Fade::begin(ui);
        let page = page_scroll()
            .id_salt("home")
            .content_margin(PAGE_MARGIN)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = home::usage_lines::LINE_GAP;
                recap = self.recap_invite.card(ui, today, self.lifetime.as_ref());
                let mut previous = None;
                for section in self.home_settings.sections() {
                    if section == home::Section::Subscriptions && billing.is_none() {
                        continue;
                    }
                    let joined = [home::Section::Activity, home::Section::Trends];
                    match previous {
                        Some(previous) if [previous, section] == joined => ui.add_space(6.0),
                        Some(_) => home::rule(ui),
                        None => {}
                    }
                    previous = Some(section);
                    match section {
                        home::Section::Limits => {
                            if limits_view::compact::home(ui, &home_limits, limit_options) {
                                destination = Some(Page::Limits);
                            }
                        }
                        home::Section::Sessions => {
                            sessions_destination = home::session_rows::show(
                                ui,
                                &home_sessions,
                                &self.session_view.claude_processes,
                                &self.model_settings.aliases,
                                session_limit,
                                self.home_settings.detailed_sessions(),
                                |id| self.all_devices.name(id),
                            );
                        }
                        home::Section::Tools => {
                            let collecting = desktop_locale::text(ui, Text::CollectingUsage);
                            let unavailable = self.message.or(range_error);
                            if home::tool_rows::show(
                                ui,
                                usage.totals,
                                usage.tokens(),
                                unavailable
                                    .map_or(collecting, |text| desktop_locale::phrase(ui, text)),
                                self.home_settings.tool_row_count(),
                            ) {
                                destination = Some(Page::Tools);
                            }
                        }
                        home::Section::Devices => {
                            if self.devices.home(ui, self.home_settings.device_row_count()) {
                                destination = Some(Page::Devices);
                            }
                        }
                        home::Section::Subscriptions => {
                            if let Some(frame) = billing.take()
                                && self.billing.lock().expect("Billing").home(ui, frame)
                            {
                                destination = Some(Page::Subscriptions);
                            }
                        }
                        home::Section::System => {
                            system |= system_monitor::home::show(ui, &self.monitor);
                        }
                        home::Section::Models => {
                            let unavailable = match self.period {
                                Period::AllTime => {
                                    self.lifetime_error.unwrap_or("Reading model usage…")
                                }
                                _ => recent_model_status(
                                    self.recent_models.as_ref(),
                                    self.recent_models_error,
                                ),
                            };
                            if home::model_rows::show(
                                ui,
                                usage.pricing,
                                &self.model_settings.aliases,
                                desktop_locale::phrase(ui, unavailable),
                                self.home_settings.model_row_count(),
                            ) {
                                destination = Some(Page::Models);
                            }
                        }
                        home::Section::Trends => {
                            if let Some(activity) = &activity
                                && activity.trend(
                                    ui,
                                    self.home_settings.show_exact_trend_tokens(),
                                    lifetime.map(|report| &report.activity_prices),
                                    self.currency.display(),
                                )
                            {
                                destination = Some(Page::Trends);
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
                                destination = Some(Page::Dashboard);
                            }
                        }
                    }
                }
                if previous.is_none() && home::empty(ui) {
                    destination = Some(Page::Settings);
                }
            });
        // It grows with the first points of the way.
        let under = page.state.clamped_offset().y / 24.0;
        let size = 14.0 * under.clamp(0.0, 1.0);
        fade.side(ui, page.inner_rect, scroll_fade::Side::Top, size);
        if self.benchmark
            && self.period == Period::Today
            && let Some(snapshot) = snapshot
            && self.drawn_total != Some(snapshot.total)
        {
            self.drawn_total = Some(snapshot.total);
            ui.ctx().request_repaint();
        }
        if recap {
            self.open_recap(ui.ctx());
        } else if system {
            self.open_system(ui.ctx(), Some(system_monitor::Metric::Cpu));
        } else if let Some(target) = sessions_destination {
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
            self.session_view
                .open_from_home(chosen, self.period.session_range());
            self.set_page(Page::Sessions, ui.ctx());
            self.opened_from_home = true;
            self.session_view.selected_claude_process = process;
            self.session_view.focus_details |= self.session_view.selected_claude_process.is_some();
        } else if let Some(page) = destination {
            if page == Page::Settings {
                self.settings.open(settings::Section::Main);
            } else if page == Page::Dashboard {
                self.dashboard_tab = DashboardTab::Activity;
            }
            self.set_page(page, ui.ctx());
            self.opened_from_home = page != Page::Settings;
        }
    }

    /// The usage of this computer with that of the other devices on its Hub.
    fn all_usage(&self) -> UsageView<'_> {
        self.current_usage().with(&self.all_devices)
    }

    /// The usage of this computer.
    fn current_usage(&self) -> UsageView<'_> {
        UsageView::current(
            Local::now().date_naive(),
            self.snapshot.as_ref(),
            self.history.as_ref(),
            self.recent_models.as_ref(),
            self.lifetime.as_ref(),
        )
    }

    fn refresh_model_costs(&mut self) {
        self.usage_revision += 1;
        self.invalidate_surfaces();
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
        if matches!(self.detail_view, Some(DetailView::Projects(_))) {
            self.refresh_detail();
        }
    }

    fn reset_collection(&mut self) {
        self.usage_revision += 1;
        self.invalidate_surfaces();
        self.live_rate = live_rate::Tracker::default();
        self.hub_observed_at = None;
        self.hub_stale = false;
        self.collection_error = None;
        self.refresh_button.cancel(footer::Source::Usage);
        self.tray.refreshing = None;
        self.hub_session_days = None;
        self.hub_title_epoch = self.hub_title_epoch.wrapping_add(1).max(1);
        self.hub_title_names = None;
        if let Some(hub) = &self.hub {
            hub.reset();
        }
        self.snapshot = None;
        self.snapshot_sequence = None;
        self.live_models = None;
        self.snapshot_saved = false;
        self.history = None;
        self.history_error = None;
        self.collection_notice = None;
        self.archive_notice = None;
        self.history_reconciled = false;
        self.recent_reconciled = false;
        self.lifetime_reconciled = false;
        // The sum of the days before is still right until it is read again.
        self.lifetime_saved = self.lifetime.is_some();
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
        self.dashboard_window.clear_detail();
        self.reported_currency = None;
        self.model_trends = None;
        self.model_trends_error = None;
        self.session_view.reset();
        self.activity_view = ActivityView::default();
        self.project_view.report = None;
        self.project_view.selected = None;
        self.project_view.error = None;
        match self.detail_view {
            Some(DetailView::Sessions) => self.session_view.load(),
            Some(DetailView::Projects(_)) => self.project_view.load(),
            Some(DetailView::Activity) => self.activity_view.load(),
            Some(
                DetailView::ModelTrends { .. } | DetailView::DashboardWork(_) | DetailView::Recap,
            )
            | None => (),
        }
    }

    /// Shows the titles once a choice that could not be read allows them.
    fn retry_session_settings(&mut self, ctx: &Context) {
        if self.session_settings.retry(ctx) {
            self.session_titles_changed();
        }
    }

    /// Forgets what was read with the titles or without them, and reads it again.
    fn session_titles_changed(&mut self) {
        let hidden = self.session_settings.titles_hidden();
        self.hub_receiver.hide_titles(hidden);
        if hidden {
            let mut shown = crate::usage::SessionPreviews {
                recorded: self.home_sessions.to_vec(),
                claude: std::mem::take(&mut self.session_view.claude_processes),
            };
            shown.remove_titles();
            self.home_sessions = shown.recorded.into();
            self.session_view.reset();
            self.session_view.claude_processes = shown.claude;
        } else {
            self.session_view.index = None;
        }
        self.edge_dock.invalidate();
        self.collector.titles_changed();
        if self.detail_view == Some(DetailView::Sessions) {
            self.refresh_detail();
        }
        self.dashboard_window.refresh_detail(&self.collector);
    }

    fn apply_model_settings_change(&mut self, change: model_settings::Change) {
        match change {
            model_settings::Change::None => {}
            model_settings::Change::Alias => {
                self.observe_alias_models();
                self.invalidate_model_names();
            }
            model_settings::Change::Price => self.refresh_model_costs(),
        }
    }

    fn observe_alias_models(&mut self) {
        if self.model_settings.automatic_aliases() {
            let reports = self
                .lifetime
                .iter()
                .chain(self.live_models.as_deref())
                .chain(
                    self.recent_models
                        .iter()
                        .flat_map(|recent| [&recent.today, &recent.month]),
                );
            if self.model_settings.observe_models(reports) {
                self.invalidate_model_names();
            }
        }
    }

    fn invalidate_model_names(&mut self) {
        self.session_view.filtered_day = None;
        self.dashboard_window.invalidate_activity_frame();
        self.invalidate_surfaces();
    }

    fn invalidate_surfaces(&mut self) {
        self.tray.invalidate();
        self.edge_dock.invalidate();
        self.bubble.invalidate();
    }

    /// Whether to read again what the surfaces show. The frames of an animation use what is
    /// there. The time is for a change that nothing here announces, so a frame that is too
    /// early asks for one that isn't.
    fn readings_due(&mut self, changed: bool, ctx: &Context) -> bool {
        let settings = matches!(self.page, Page::Settings | Page::Limits) && self.view_visible(ctx);
        let ended = |quota: &Quota| quota.until <= Utc::now();
        let wait = self.readings_at.map_or(Default::default(), |at| {
            READINGS_AGE.saturating_sub(at.elapsed())
        });
        let due = self.limits_read.swap(false, Ordering::Relaxed)
            || changed
            || settings
            || wait.is_zero()
            || self.surface_readings.0.iter().any(ended);
        if due {
            self.readings_at = Some(Instant::now());
        } else {
            // egui wakes a little early.
            ctx.request_repaint_after(wait + std::time::Duration::from_millis(50));
        }
        due
    }

    fn sync_quota_sources(&mut self) {
        self.sync_quota_demand();
        self.invalidate_surfaces();
    }

    fn sync_limit_settings(&mut self, ctx: &Context) {
        self.limit_providers
            .share_switches(&mut self.limit_settings);
        limit_settings::share(ctx, self.limit_settings.saved());
        self.configure_limits();
        self.offer_limits();
        self.sync_quota_sources();
        self.dashboard_window.repaint(ctx);
        ctx.request_repaint();
    }

    /// The Limits page has something to show only while a provider is on.
    fn offer_limits(&mut self) {
        let any = !self.limit_providers.shown().is_empty();
        self.workspace_views.offer_limits(any);
    }

    /// Benchmarks and a closing app check nothing in the background, and neither does a new
    /// installation before its setup is over.
    fn configure_limits(&mut self) {
        self.limit_history.follow(self.limit_credentials.ids());
        self.limit_providers.configure(
            !self.benchmark && !self.quitting && !self.setup.is_due(),
            self.limit_settings.saved(),
            &self.limit_credentials,
            Some(&self.agy_accounts),
            &mut self.limit_checks,
            [&mut self.codex_limits, &mut self.claude_limits],
        );
    }

    fn sync_quota_demand(&mut self) {
        let enabled = self.limit_settings.saved().codex
            && (self.home_settings.show_limits()
                || self.surface_wants()[0]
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

const READINGS_AGE: std::time::Duration = std::time::Duration::from_secs(1);

/// The pointer of a check with generated data. The real one is elsewhere then.
struct TestPointer {
    dashboard: bool,
    at: egui::Pos2,
    /// Presses and releases that wait for a frame of their own.
    buttons: Vec<bool>,
    /// A pointer that rests sends nothing, so that hover cards open.
    arrived: bool,
}

impl TestPointer {
    /// `pointer main 120 40`, with `press`, `release` or both behind it.
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace().skip(1);
        let dashboard = match words.next()? {
            "main" => false,
            "dashboard" => true,
            _ => return None,
        };
        let mut number = || {
            words
                .next()?
                .parse::<f32>()
                .ok()
                .filter(|at| at.is_finite())
        };
        let at = egui::pos2(number()?, number()?);
        let buttons = words.map(|word| match word {
            "press" => Some(true),
            "release" => Some(false),
            _ => None,
        });
        Some(Self {
            dashboard,
            at,
            buttons: buttons.collect::<Option<_>>()?,
            arrived: false,
        })
    }

    fn feed(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        if self.dashboard != (input.viewport_id == dashboard_window::id()) {
            return;
        }
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::PointerMoved(_)
                    | egui::Event::PointerGone
                    | egui::Event::PointerButton { .. }
            )
        });
        if !std::mem::replace(&mut self.arrived, true) {
            input.events.push(egui::Event::PointerMoved(self.at));
        }
        if !self.buttons.is_empty() {
            input.events.push(egui::Event::PointerButton {
                pos: self.at,
                button: egui::PointerButton::Primary,
                pressed: self.buttons.remove(0),
                modifiers: egui::Modifiers::NONE,
            });
            ctx.request_repaint_of(input.viewport_id);
        }
    }
}

impl eframe::App for TrayApp {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        if let Some(pointer) = &mut self.pointer {
            pointer.feed(ctx, input);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        self.chrome.clear()
    }

    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.appearance.poll(ctx);
        if !self.benchmark {
            self.last_view.follow(ctx, self.page, self.period);
        }
        self.follow_week_start(ctx);
        let dock_sessions = (self.edge_dock.wants_sessions())
            .then(|| self.other_home_sessions(ctx))
            .filter(|others| !others.is_empty())
            .map(|others| crate::usage::with_other_devices(&self.home_sessions, &others));
        if let Some(window) = frame_window(frame) {
            self.follow_placement(ctx, window);
        }
        #[cfg(not(windows))]
        self.follow_desktop(ctx, frame);
        #[cfg(target_os = "macos")]
        self.follow_companions(ctx, frame);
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
        self.setup.sync_window(
            ctx,
            frame_window(frame),
            self.appearance.background(),
            Palette::active(ctx).dark,
            self.appearance.glass_tint_alpha(),
        );
        let billing = self.billing.lock().expect("Billing");
        let billed = !self.benchmark && billing.in_another_currency();
        drop(billing);
        self.currency.poll(ctx, billed);
        if self.page != Page::Settings || !self.settings.is_main() || !self.visible {
            self.currency.settle();
        }
        let wake = ctx.clone();
        let next_sync = self.collection_settings.sync_cursor(
            &self.limit_credentials,
            !self.benchmark && !self.quitting,
            move || wake.request_repaint_of(egui::ViewportId::ROOT),
        );
        if let Some(wait) = next_sync {
            ctx.request_repaint_after(wait);
        }
        let wake = ctx.clone();
        let (next_sync, came) =
            self.collection_settings
                .sync_tools(!self.benchmark && !self.quitting, move || {
                    wake.request_repaint_of(egui::ViewportId::ROOT);
                });
        if let Some(wait) = next_sync {
            ctx.request_repaint_after(wait);
        }
        if came {
            self.collector.refresh();
        }
        self.retry_session_settings(ctx);
        self.release_check.poll(ctx);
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
        let mut alias_models_changed = false;
        let mut publish_hub = false;
        while let Ok(update) = self.collector.updates.try_recv() {
            updated = true;
            alias_models_changed |= matches!(
                &update,
                Update::Data { .. }
                    | Update::Reset
                    | Update::RecentModels(..)
                    | Update::CachedLifetime(_)
                    | Update::Lifetime(..)
            );
            self.usage_revision += 1;
            match update {
                Update::SourceIdle => {
                    if self.hub_observed_at.is_some() && !self.hub_stale {
                        self.hub_observed_at = Some(Utc::now());
                        publish_hub = true;
                    }
                }
                Update::TrayQuota(reading) if self.quota_enabled => self.quota = reading,
                Update::TrayQuota(_) => (),
                Update::HomeSessions(day, mut preview) => {
                    if day == Local::now().date_naive() {
                        // This can be from before the titles were turned off.
                        if self.session_settings.titles_hidden() {
                            preview.remove_titles();
                        }
                        self.home_sessions = preview.recorded.into();
                        self.session_view.set_claude_processes(preview.claude);
                        self.edge_dock.invalidate();
                    }
                }
                Update::Reset => {
                    self.reset_collection();
                    publish_hub = false;
                }
                Update::Data {
                    snapshot,
                    partial,
                    isolated,
                    refresh,
                    sequence,
                    models,
                    archived,
                    rate,
                } => {
                    self.collection_settings.scanned();
                    self.snapshot_sequence = (!partial).then_some(sequence);
                    self.live_models = models
                        .filter(|(prices, _)| self.collector.is_current_price(*prices))
                        .map(|(_, models)| models);
                    if !partial || isolated {
                        self.follow_today();
                    }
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
                    self.snapshot_partial = partial;
                    if !partial {
                        self.activity_view.update_today(archived);
                        self.dashboard_window.activity.update_today(archived);
                    }
                    self.dashboard_window.invalidate_activity_frame();
                    self.snapshot_saved = false;
                    self.message = None;
                    self.refresh_button.at = Some(Local::now());
                    self.refresh_button.scanned(refresh, true);
                    self.dashboard_window
                        .refreshing(ctx, |button| button.scanned(refresh, true));
                    self.tray
                        .scanned(desktop_locale::language_of(ctx), refresh, None);
                }
                Update::Cached(snapshot) => {
                    self.dashboard_window.invalidate_activity_frame();
                    self.snapshot = Some(snapshot);
                    self.snapshot_saved = true;
                    self.snapshot_partial = false;
                }
                Update::CachedLifetime(models) => {
                    if self.lifetime.is_none() {
                        self.dashboard_window.invalidate_activity_frame();
                        self.lifetime = Some(models);
                        self.lifetime_saved = true;
                    }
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
                }
                Update::HistoryError(message) => {
                    self.history_error = Some(message);
                    publish_hub |= self.hub_session_days.take().is_some();
                }
                Update::Notice(collection, archive) => {
                    (self.collection_notice, self.archive_notice) = (collection, archive);
                }
                Update::ToolScan(tool, outcome) => {
                    self.collection_settings.tool_scan_finished(tool, outcome);
                }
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
                    self.hub_session_days = Some((day, rows.map(Arc::new)));
                    publish_hub = true;
                }
                Update::HubTitles(epoch, names) => {
                    let names = names.map(Arc::new);
                    if self.shares_titles()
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
                        self.refresh_button
                            .settle(footer::Source::Detail, result.is_ok());
                        if self.dashboard_window.shows_activity()
                            && self.dashboard_window.shares_detail(self.detail_view)
                        {
                            self.dashboard_window.invalidate_activity_frame();
                        }
                        match result {
                            Ok(DetailReport::Sessions(index)) => {
                                let retained = index
                                    .rows
                                    .iter()
                                    .filter(|row| row.is_retained() || row.session.metadata.kept);
                                self.collection_settings.count_retained(retained.count());
                                self.session_view.update(Ok(index))
                            }
                            Ok(DetailReport::Projects(report)) => {
                                self.project_view.update(Ok(report))
                            }
                            Ok(DetailReport::DashboardWork(_) | DetailReport::Recap(_)) => (),
                            Ok(DetailReport::Activity(report)) => {
                                self.activity_view.update(report);
                            }
                            Ok(DetailReport::ModelTrends { report, .. }) => {
                                self.model_trends = Some(Arc::new(report));
                                self.model_trends_error = None;
                            }
                            Err(error) => match self.detail_view {
                                Some(DetailView::Sessions) => self.session_view.update(Err(error)),
                                Some(DetailView::Projects(_)) => {
                                    self.project_view.update(Err(error))
                                }
                                Some(DetailView::Activity) => {
                                    self.activity_view.fail(error);
                                }
                                Some(DetailView::ModelTrends { .. }) => {
                                    self.model_trends_error = Some(error);
                                    self.model_trends = None;
                                }
                                Some(DetailView::DashboardWork(_) | DetailView::Recap) | None => (),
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
                    self.lifetime_saved = false;
                    self.lifetime_error = result.as_ref().err().copied();
                    (self.lifetime, self.lifetime_today, self.lifetime_overview) = result
                        .map_or((None, None, None), |report| {
                            (Some(report.models), report.today, report.overview)
                        });
                    let overview = self.lifetime_overview.as_ref();
                    let note = overview.and_then(|overview| overview.recap_note);
                    let note = note.map(|note| (recap::HERE.to_owned(), note));
                    self.recap_invite.note(note.into_iter());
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
                Update::Error(message, refresh) => {
                    self.refresh_button.scanned(refresh, false);
                    self.dashboard_window
                        .refreshing(ctx, |button| button.scanned(refresh, false));
                    self.tray
                        .scanned(desktop_locale::language_of(ctx), refresh, Some(message));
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
        if alias_models_changed {
            self.observe_alias_models();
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
                    let was_focused =
                        frame_window(frame).is_some_and(|window| system::is_in_front(ctx, window));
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
                    let open = self.visible && !minimized;
                    // The window above the tray icon opens and closes with it. Any other one
                    // comes to the front with the page it shows.
                    self.set_visible(ctx, !(open && self.tray.presence().tray_only));
                }
                Action::Show => self.open_home(ctx),
                Action::MoveBubble(position) => self.bubble.move_to(position),
                Action::Reveal => self.set_visible(ctx, true),
                Action::PreviewBubble(bounds) => self.preview_from_bubble(ctx, bounds),
                Action::CollectionChange(change) => self.change_collection(change, ctx),
                Action::Pointer(pointer) => {
                    if self.benchmark {
                        self.pointer = pointer;
                        ctx.request_repaint();
                        ctx.request_repaint_of(dashboard_window::id());
                    }
                }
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
                Action::Pairing(manual) => {
                    if let Some(sync) = &mut self.android_sync {
                        sync.benchmark_pairing(manual, &mut self.hub);
                    }
                }
                Action::Phone => {
                    if let Some(sync) = &self.android_sync {
                        sync.benchmark_phone(self.hub.as_ref());
                    }
                }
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
                Action::TrayAccount(cli, place) => {
                    if let Some(slot) = self.tray.account_slot(cli, place) {
                        self.switch_account(cli, slot, ctx);
                        self.tray.asked_switch[cli as usize] = true;
                    }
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
                Action::Dock(edge_dock::Event::Account(cli, slot)) => {
                    self.switch_account(cli, slot, ctx);
                    self.tray.asked_switch[cli as usize] = true;
                }
                Action::Dock(event) => {
                    if self.edge_dock.handle(event) {
                        self.tray.sync_dock(&self.edge_dock);
                    }
                    self.sync_detail_visibility(ctx);
                }
                Action::Setup(event) => self.handle_setup(event, ctx),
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
                Action::Limits => {
                    if self.page == Page::Limits {
                        for limits in self.limit_readers() {
                            limits.refresh(ctx);
                        }
                    }
                    self.set_page(Page::Limits, ctx);
                    self.set_visible(ctx, true);
                }
                Action::CodexAccount(action)
                    if self.benchmark && self.page == Page::Limits && self.visible =>
                {
                    self.codex_limits.benchmark_account(action, ctx);
                }
                Action::CodexAccount(_) => (),
                Action::CodexProxy(saved)
                    if self.benchmark && self.page == Page::Limits && self.visible =>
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
                    self.open_plugin_settings(ctx);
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
                        && self.page == Page::Settings
                        && self.settings.is_plugins() =>
                {
                    self.plugins.command(command);
                    self.report_plugins_after_draw = true;
                }
                Action::PluginCommand(_) => {}
                Action::Subscriptions(day, record) => {
                    self.billing.lock().expect("Billing").replay(day, record);
                    self.set_page(Page::Subscriptions, ctx);
                    self.set_visible(ctx, true);
                }
                Action::TopUps(day) => {
                    self.billing.lock().expect("Billing").replay(day, None);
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
                    self.session_view.group = None;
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
                    self.set_page(Page::Limits, ctx);
                    self.set_visible(ctx, true);
                    self.limit_reports.benchmark_accounts(&fixture);
                }
                Action::HubToolLabel(row, label) if self.benchmark && self.page == Page::Limits => {
                    if let Some(identity) = self.limit_reports.benchmark_identity(row) {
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
                Action::Recap => self.open_recap(ctx),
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
                Action::OpenSystem(metric) => {
                    self.open_system(ctx, metric);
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
                    let today = self.billing.lock().expect("Billing").today();
                    self.dashboard_window.calendar_control(ctx, today, control);
                }
                Action::DashboardBillingChart(control) => {
                    self.dashboard_window.billing_chart_control(ctx, control)
                }
                Action::DashboardVelocity(enabled) => {
                    self.dashboard_window.set_show_velocity(ctx, enabled);
                    self.sync_detail_visibility(ctx);
                }
                Action::SwitchRateUnit => {
                    self.home_settings.switch_rate_unit();
                    ctx.request_repaint();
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
                Action::DashboardLimitsOrder(change) => {
                    let place = limit_providers::Place::Dashboard;
                    if let Err(message) = self.limit_providers.apply(place, change) {
                        self.message = Some(message);
                    }
                }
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
                Action::DashboardZoom(zoom) => {
                    if !self.shortcuts.is_recording() {
                        self.appearance.set_zoom(ctx, zoom);
                    }
                }
                Action::NavigateFromDashboardWindow(destination) => {
                    self.open_from_overview(ctx, Some(destination));
                    self.set_visible(ctx, true);
                }
                Action::Dashboard => {
                    self.dashboard_tab = DashboardTab::Overview;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Devices => {
                    self.set_page(Page::Devices, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Trends => {
                    self.set_page(Page::Trends, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Overview(period) => {
                    self.dashboard_tab = DashboardTab::Overview;
                    self.set_period(period);
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Activity => {
                    self.dashboard_tab = DashboardTab::Activity;
                    self.set_page(Page::Dashboard, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Projects(range) => {
                    self.set_period(range.into());
                    self.set_page(Page::Projects, ctx);
                    self.set_visible(ctx, true);
                }
                Action::Hide => self.set_visible(ctx, false),
                #[cfg(target_os = "macos")]
                Action::Companion(command) => {
                    if self.benchmark {
                        self.companions.run(command);
                    }
                }
                #[cfg(not(windows))]
                Action::StartAtLogin(enable) => {
                    if self.benchmark {
                        self.startup.refresh();
                        self.startup.set(enable);
                    }
                }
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
                Action::Refresh => {
                    self.refresh();
                    let usage = self.refresh_button.usage;
                    let wait = |button: &mut footer::Refresh| button.wait_for(usage);
                    self.dashboard_window.refreshing(ctx, wait);
                }
                Action::RefreshTray => {
                    self.refresh();
                    self.tray.refreshing = Some(self.refresh_button.usage);
                }
                Action::RestartWithoutPlugins => {
                    if let Some(request) = &self.restart_without_plugins {
                        request.store(true, Ordering::Relaxed);
                        self.quit(ctx);
                    }
                }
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
        let settings = self.hub_receiver.poll_with_models(
            ctx,
            self.visible && self.page == Page::Sessions,
            self.benchmark,
            Some(&mut self.model_settings),
        );
        self.apply_model_settings_change(settings);
        self.sync_all_devices(ctx);
        self.join_devices(ctx);
        let tick = Instant::now();
        let local = self.live_rate.reading(tick);
        let feed = self
            .all_devices
            .feed()
            .filter(|feed| feed.ready && feed.peers().next().is_some());
        let feed = feed.filter(|_| self.live_rate_enabled);
        // Without the Hub, this computer still has its own rate.
        let connected = feed.is_some();
        let own = local.filter(|_| connected);
        let fleet = self.native_rates.native(feed, own, Utc::now(), tick);
        let fleet = if connected { fleet } else { local };
        if std::mem::replace(&mut self.fleet_rate, fleet) != fleet {
            self.invalidate_surfaces();
        }
        if let Some(rate) = self.fleet_rate {
            ctx.request_repaint_after(rate.expires.saturating_duration_since(tick));
        }
        if self.dashboard_window.reading() {
            let hosted = self.hub.as_ref().map(|hub| hub.address);
            self.dashboard_window.sync_devices(
                ctx,
                self.hub_receiver.dashboard_devices(hosted),
                self.hub.as_ref(),
            );
        }
        self.sync_monitor(ctx);
        self.share_hub_usage(ctx);
        self.sync_subscriptions(ctx);
        if self.quitting && !self.export.in_progress() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            let show_icon =
                self.tray.presence().show_icon && system::can_hide(self.tray.is_missing());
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
                &self.all_devices,
                (self.lifetime_overview.as_ref()).and_then(|all| all.days.as_ref()),
                freshness,
                ctx,
            );
        }
        self.sync_detail_visibility(ctx);
        let claude_quota = self.dashboard_window.sync_claude_limits(
            ctx,
            self.limit_settings.saved().claude,
            self.surface_wants()[1] || self.home_settings.show_limits(),
        );
        let visible = !self.quitting && self.view_visible(ctx);
        let open = self.page == Page::Limits && visible;
        let benchmark = self.benchmark;
        let (received, checked) =
            codex_limits::refresh_due(open, self.limit_readers(), ctx, benchmark);
        if received {
            // Another profile can be the active one now.
            self.configure_limits();
        }
        let settings = self.page == Page::Settings && visible;
        self.follow_agy_accounts(ctx, open || settings);
        let changed = updated || checked || self.claude_quota != claude_quota;
        self.claude_quota = claude_quota;
        let due = self.readings_due(changed, ctx);
        if open && received {
            self.report_plugins_after_draw = true;
        }
        if self.report_hidden {
            if frame_window(frame).is_some_and(|window| !system::is_visible(ctx, window)) {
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
            self.invalidate_surfaces();
        }
        let currency = self.currency.display();
        if due {
            let discord_today = (self.discord.enabled() && !self.quitting)
                .then(|| self.discord_today(ctx))
                .flatten();
            if self.discord.update(ctx, discord_today) && self.benchmark {
                emit_benchmark(BenchmarkEvent::Discord {
                    status: self.discord.evidence(),
                });
            }
        }
        if self.plugins.take_forgotten_session()
            && let Err(message) = self
                .limit_providers
                .forget_openai(&mut self.limit_credentials)
        {
            self.plugins.report_error(message);
        }
        if self.limit_providers.set_credits(self.plugins.credits()) {
            self.sync_limit_settings(ctx);
        }
        let limits = due.then(|| self.read_limits());
        self.send_alerts(due, open, ctx);
        if open && self.benchmark {
            self.codex_limits.report(&self.limit_accounts, ctx);
            self.claude_limits.report(&self.limit_accounts, ctx);
        }
        let snapshot = self
            .snapshot
            .as_ref()
            .filter(|_| !self.snapshot_saved && !self.hub_stale);
        let overview = self.page == Page::Dashboard && self.dashboard_tab == DashboardTab::Overview;
        let overview_period = ((overview || self.page == Page::Trends)
            && self.detail_view.is_some())
        .then_some(self.period);
        let plugin_period = self
            .dashboard_window
            .models_request()
            .filter(|_| self.plugins.reads_models(Plugin::ModelIntelligence))
            .filter(|_| {
                let scope = self.dashboard_window.device_scope();
                scope.is_none_or(|scope| scope.local_usage())
            })
            .map(|(period, _)| period);
        let window_period = self
            .dashboard_window
            .local_accounting_period()
            .or(plugin_period);
        let overview_ranges = [overview_period, window_period].into_iter().flatten();
        // What usage was worth is priced for the month and the year.
        let billing = self.dashboard_window.showing_subscriptions();
        self.collector.watch_model_counts(
            ModelWatch::Off
                .with_recent(
                    overview_ranges
                        .clone()
                        .any(|period| period != Period::AllTime)
                        || billing,
                )
                .with_lifetime(
                    overview_ranges
                        .into_iter()
                        .any(|period| period == Period::AllTime)
                        || billing,
                ),
        );
        let fresh = self.usage_freshness();
        let rate = if self.home_settings.rate_all_devices() && self.all_devices.any() {
            self.fleet_rate
        } else {
            self.live_rate.reading(Instant::now())
        };
        let compact = detail_tokens::compact(ctx);
        if self.edge_dock.wants()[0] {
            self.reset_forecast.follow(ctx);
        }
        self.dashboard_window
            .set_limit_order(ctx, &self.limit_providers);
        let offered = self.workspace_views.shows(Page::Leaderboard);
        self.dashboard_window
            .offer_leaderboard(ctx, offered.then_some(currency));
        let shown = &mut self.surface_readings;
        let limits = limits.filter(|limits| *limits != shown.0);
        if limits.is_some() || (rate, compact) != (shown.1, shown.2) {
            *shown = (
                limits.unwrap_or(std::mem::take(&mut shown.0)),
                rate,
                compact,
            );
            self.tray.invalidate();
            self.edge_dock.invalidate();
            self.bubble.invalidate();
        }
        let (quotas, rate, compact) = &self.surface_readings;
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
        let facts = || surface_facts::Facts {
            usage: usage().with(&self.all_devices),
            fresh,
            retained_days: &self.retained_history_days,
            quotas,
            rate: *rate,
            fleet_rate: self.fleet_rate,
            local_rate: self.live_rate.reading(tick),
            compact: *compact,
            details: surface_facts::Details {
                sessions: dock_sessions.as_deref().unwrap_or(&self.home_sessions),
                started: &self.session_view.claude_processes,
                titles: !self.session_settings.titles_hidden(),
                aliases: &self.model_settings.aliases,
                rates: &self.live_rate,
                fleet_history: self.native_rates.native_history(),
                accounts: &self.limit_accounts,
            },
        };
        self.bubble.update(
            ctx,
            currency,
            collapsible,
            self.chrome.keeps_above_taskbar(),
            facts,
        );
        self.edge_dock.set_switches(self.switch_buttons());
        if self.edge_dock.enabled() {
            self.edge_dock.set_refresh(self.refresh_button.told(ctx));
        }
        let monitor = self.monitor_settings.enabled().then_some(&self.monitor);
        self.edge_dock
            .follow_system(ctx, monitor, devices::computer_name(), || {
                let hosted = self.hub.as_ref();
                let feed = self
                    .hub_receiver
                    .dashboard_devices(hosted.map(|hub| hub.address));
                let devices = match (feed, hosted) {
                    (Some(feed), _) => feed.devices,
                    (None, Some(hub)) => hub.devices().into(),
                    (None, None) => return BTreeMap::new(),
                };
                let names = devices.iter();
                names
                    .map(|device| (device.id.clone(), device.name.clone()))
                    .collect()
            });
        self.edge_dock
            .update(ctx, currency, self.appearance.text_size(), facts);
        let language = desktop_locale::language_of(ctx);
        for cli in Cli::ALL {
            let (menu, ended) = self.account_menu(cli, ctx);
            self.tray.sync_accounts(cli, menu, language);
            let asked = &mut self.tray.asked_switch[cli as usize];
            if let Some(failed) = ended.filter(|_| *asked) {
                *asked = false;
                if let Some(why) = failed.filter(|_| !self.benchmark) {
                    let provider = [("provider", &cli.label() as &dyn std::fmt::Display)];
                    let title = language.fill("{provider} account switch failed", &provider);
                    self.tray.notify(&title, language.phrase(why), true);
                }
            }
        }
        if due {
            self.tray
                .sync_recap(recap::season(Local::now().date_naive()));
        }
        let tray_preview = visible && self.page == Page::Settings && self.settings.shows_tray();
        if self.tray.update(ctx, currency, due, tray_preview, facts) && self.benchmark {
            emit_benchmark(BenchmarkEvent::TrayReadouts {
                rows: self.tray.rows.clone(),
            });
        }
        // A surface can appear or go away with the window mode or the icon.
        self.sync_quota_demand();
        self.publish_dashboard_window(ctx);
        self.publish_setup(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.dashboard_window.declare(ui.ctx(), self.benchmark);
        self.setup.declare(ui.ctx());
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
            .corner_radius(chrome::corners(ui.ctx()))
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
                self.title_bar(ui);
                let view = self.shown_view();
                let page = self.page;
                // A short window keeps the total: the footer goes first, then what is below it.
                let height = background_rect.height();
                let settings = page == Page::Settings;
                if settings || height > FOOTER_FROM {
                    self.workspace_navigation(ui, view);
                }
                if self.page != page {
                    return;
                }
                if page == Page::Devices {
                    self.read_devices(ui.ctx());
                }
                if !settings {
                    if height > FOOTER_FROM {
                        self.invite_to_recap(ui);
                    }
                    self.headline_ui(ui, view);
                    chrome::Chrome::end_handle(ui);
                    if height <= page.shown_from() || self.back_row(ui) {
                        return;
                    }
                }
                self.page_ui(ui, frame, page);
            });
        detail_tokens::finish_frame(ui.ctx());
        if self.chrome.window_mode() != chrome::WindowMode::Desktop {
            chrome::edges(ui.ctx());
        }
        #[cfg(target_os = "macos")]
        if ui.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.set_page(Page::Settings, ui.ctx());
        }
        if free_escape(ui.ctx()) && self.bubble.shown() && !self.shortcuts.is_recording() {
            self.set_visible(ui.ctx(), false);
        }
        if self.chrome.window_mode() != previous_mode {
            self.tray.sync_window_mode(self.chrome.window_mode());
        }
        if std::mem::take(&mut self.report_plugins_after_draw) {
            self.report_plugins();
        }
    }
}

/// Whether Escape was pressed without anything open or focused that it closes first.
fn free_escape(ctx: &Context) -> bool {
    let open = egui::Popup::is_any_open(ctx)
        || ctx.memory(|memory| memory.focused().is_some() || memory.top_modal_layer().is_some());
    let before = ctx.data_mut(|data| {
        let last = data.get_temp_mut_or(egui::Id::unique("escape"), false);
        std::mem::replace(last, open)
    });
    !before && !open && ctx.input(|input| input.key_pressed(egui::Key::Escape))
}

fn frame_window(frame: &eframe::Frame) -> Option<HWND> {
    native::handle(frame.window_handle().ok()?.as_raw())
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
    let look = Look::of(ui);
    let (fill, line) = if ui.visuals().dark_mode {
        (0.0117, 0.068)
    } else {
        (0.0208, 0.085)
    };
    egui::Frame::new()
        .fill(look.overlay(fill))
        .stroke(egui::Stroke::new(1.0, look.line(line)))
        .corner_radius(14)
        .inner_margin(egui::Margin::symmetric(
            if ui.ctx().viewport_rect().width() > 420.0 {
                18
            } else {
                13
            },
            15,
        ))
}

/// The cost under a total is a little larger than the text around it.
fn cost_size(ui: &Ui) -> f32 {
    egui::TextStyle::Body.resolve(ui.style()).size * 12.0 / 11.0
}

/// A shown price, its amount in USD, the tokens without a price and the currency.
type CostMetric<'a> = (&'a str, f64, u128, currency::Display);

fn show_cost_metric(ui: &mut Ui, (label, usd, unpriced, currency): CostMetric<'_>) {
    let language = desktop_locale::language(ui);
    let color = Look::of(ui).readable();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let source = currency.source_label(language);
        let none = label == language.text(Text::NoPricing);
        let shown = if none { "—" } else { label };
        let price = ui.label(RichText::new(shown).size(cost_size(ui)).color(color));
        let mut name = language.text(Text::EstimatedCost).to_owned();
        if let Some(amount) = currency.hidden_amount(language, usd) {
            name = format!("{name} · {amount}");
            price.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        }
        price.on_hover_text(if none {
            language.text(Text::NoPricing).to_owned()
        } else {
            format!("{name} · {source}")
        });
        if unpriced > 0 {
            let (area, _) = ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
            usage_rows::excluded_mark(ui, area, &usage_rows::excluded(language, unpriced));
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

fn history_date(language: Language, date: NaiveDate) -> String {
    if language == Language::English {
        date.format("%b %-d, %Y").to_string()
    } else {
        language.date(date)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::core_counts;

    #[cfg(windows)]
    #[test]
    fn a_benchmark_refuses_a_persons_own_data() {
        const PROFILE: &str = "TOKEN_MONITOR_BENCHMARK_FIXTURE";
        let start = |args: &[&str]| options(args.iter().map(Into::into)).map(drop);
        if let Some(profile) = path_env(PROFILE) {
            start(&["--profile", profile.to_str().unwrap()]).unwrap();
            let args = ["--benchmark", "--profile", profile.to_str().unwrap()];
            println!("{:?}", start(&args));
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let folder = |id| crate::usage::known_folder(id).unwrap();
        let own = folder(&windows_sys::Win32::UI::Shell::FOLDERID_Profile);
        let [local, roaming] = ["Local", "Roaming"].map(|name| {
            // Windows gives these for the app data of the person, once they exist.
            let generated = root.path().join("USERPROFILE/AppData").join(name);
            std::fs::create_dir_all(generated).unwrap();
            own.join("AppData").join(name)
        });
        // Every start has the environment of a generated profile, with one variable changed.
        let refused = |change: Option<(&str, PathBuf)>| {
            let mut command = std::process::Command::new(env::current_exe().unwrap());
            let test = "windows::tests::a_benchmark_refuses_a_persons_own_data";
            command
                .args(["--exact", test, "--nocapture"])
                .env_clear()
                .env("SystemRoot", env::var_os("SystemRoot").unwrap())
                .env(PROFILE, root.path().join("profile"));
            for name in ["USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA"] {
                command.env(name, root.path().join(name));
            }
            command.envs(change);
            let output = command.output().unwrap();
            assert!(output.status.success());
            String::from_utf8(output.stdout)
                .unwrap()
                .contains("generated profile")
        };
        assert!(!refused(None));
        assert!(!refused(Some(("CODEX_HOME", root.path().join(".codex")))));
        let generated = root.path().join("USERPROFILE/AppData/Local");
        assert!(!refused(Some(("LOCALAPPDATA", generated))));
        for change in [
            (PROFILE, local.join("TokenMonitorRust")),
            ("USERPROFILE", own.clone()),
            ("HOME", own.clone()),
            ("CODEX_HOME", own.join(".codex")),
            ("CLAUDE_CONFIG_DIR", own.join(".claude")),
            ("APPDATA", roaming.clone()),
            ("LOCALAPPDATA", local),
            ("OPENCODE_DB", own.join(".local/share/opencode/opencode.db")),
            ("HERMES_HOME", own.join(".hermes")),
            ("TOKSCALE_CONFIG_DIR", roaming.join("tokscale")),
        ] {
            assert!(refused(Some(change.clone())), "{change:?}");
        }
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn limits_as_the_first_view_ask_nothing_until_a_person_opens_them() {
        for tray_start in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let state = root.path().join("usage");
            std::fs::create_dir(&state).unwrap();
            for (name, text) in [
                ("limits.json", r#"{"codex":true,"claude":false}"#),
                ("workspace-views.json", r#"{"order":["limits"]}"#),
                // Without its profiles a read ends before Codex starts.
                ("codex-quota-profiles.json", "{"),
            ] {
                std::fs::write(state.join(name), text).unwrap();
            }
            let ctx = Context::default();
            let options = Options {
                config: Config::fixture(root.path()),
                benchmark: true,
                plugins_safe_mode: false,
                claude_statusline: false,
                claude_history_profile: None,
                tray_start,
                hub: None,
                isolated_profile: true,
                new_profile: false,
                scanner_override: None,
            };
            let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
            assert!(app.page == Page::Limits && !app.codex_limits.asked());
            app.set_visible(&ctx, true);
            assert!(!app.codex_limits.asked());
            app.set_page(Page::Limits, &ctx);
            assert!(app.codex_limits.asked());
            // Hiding the window ends that, and nothing is asked while it is hidden.
            app.set_visible(&ctx, false);
            app.set_page(Page::Usage, &ctx);
            app.set_page(Page::Limits, &ctx);
            assert!(!app.codex_limits.asked());
            app.set_visible(&ctx, true);
            assert!(app.codex_limits.asked());
        }
    }

    #[test]
    fn the_frames_of_an_animation_use_the_last_readings() {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let options = Options {
            config: Config::fixture(root.path()),
            benchmark: true,
            plugins_safe_mode: false,
            claude_statusline: false,
            claude_history_profile: None,
            tray_start: false,
            hub: None,
            isolated_profile: true,
            new_profile: true,
            scanner_override: None,
        };
        let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
        // Nothing arrives by itself.
        app.collector.end();
        app.collector.updates = mpsc::channel().1;
        app.set_page(Page::Usage, &ctx);
        let mut frame = eframe::Frame::_new_kittest();
        // Whether the frame reads, and whether it asks for one within two seconds.
        let mut read = |app: &mut TrayApp| {
            let before = app.readings_at;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                eframe::App::logic(app, ui.ctx(), &mut frame);
            });
            output.textures_delta.clear();
            let next = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            (app.readings_at != before, next.as_secs() < 2)
        };
        read(&mut app);
        read(&mut app);
        // A slow PC gets the time to draw the next frame.
        let later = Instant::now() + std::time::Duration::from_secs(600);
        app.readings_at = Some(later);
        // What changed since is read a second later, although nothing else asks for a frame.
        assert_eq!([read(&mut app), read(&mut app)], [(false, true); 2]);
        // A check that ended is read in the next frame, and only then.
        app.limits_read.store(true, Ordering::Relaxed);
        assert_eq!(read(&mut app), (true, false));
        app.readings_at = Some(later);
        assert!(!read(&mut app).0);
        app.readings_at = Instant::now().checked_sub(READINGS_AGE);
        assert_eq!(read(&mut app), (true, false));
        // The settings show what they change at once, but not in a hidden window.
        app.set_page(Page::Settings, &ctx);
        for visible in [true, false] {
            app.set_visible(&ctx, visible);
            read(&mut app);
            app.readings_at = Some(later);
            assert_eq!(read(&mut app).0, visible);
        }
    }

    #[test]
    fn no_settled_view_keeps_drawing() {
        use std::time::Duration;
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("usage");
        std::fs::create_dir(&state).unwrap();
        // What follows the clock here changes at most once in some minutes: a reset in three
        // days and a session from five hours ago.
        let limits = r#"{"codex":false,"claude":true}"#;
        std::fs::write(state.join("limits.json"), limits).unwrap();
        // Nobody is signed in to Codex, so its tasks are waited for without a request.
        let tasks = r#"{"codex_work":true,"codex_cloud":true}"#;
        std::fs::write(state.join("collection.json"), tasks).unwrap();
        // The app runs a Hub that an agent on this computer already sends to.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = port.local_addr().unwrap();
        drop(port);
        let name = crate::this_computer::hub_here(address.port());
        let agent =
            crate::this_computer::claim(&crate::this_computer::shared(&state), &name).unwrap();
        // Home with every section.
        let layout = serde_json::json!({
            "order": ["summary", "models", "activity", "trends"], "hidden": ([false; 4]),
            "toolsPosition": 1, "defaultRange": "today", "showLiveRate": true,
        });
        std::fs::write(state.join("home-layout.json"), layout.to_string()).unwrap();
        let paid = serde_json::json!({"version": 2, "updatedAt": "", "subscriptions": [
            subscriptions::tests::shared("a", "codex", serde_json::json!([
                subscriptions::tests::period("per_1", "2020-01-01", 2000)
            ]))
        ]});
        std::fs::write(state.join("billing.json"), paid.to_string()).unwrap();
        let ctx = Context::default();
        let options = Options {
            config: Config::fixture(root.path()),
            benchmark: true,
            plugins_safe_mode: false,
            claude_statusline: false,
            claude_history_profile: None,
            tray_start: false,
            hub: Some(HubSettings::new(&address.to_string(), "generated-secret".into()).unwrap()),
            isolated_profile: true,
            new_profile: true,
            scanner_override: None,
        };
        assert_eq!(options.config.state_root(), state);
        assert_eq!(home::Settings::open(&state).sections().count(), 8);
        let now = Utc::now();
        let claude = options.config.claude_home.clone();
        std::fs::create_dir_all(&claude).unwrap();
        let limit = |left: chrono::TimeDelta| {
            let now = Utc::now();
            let quota = serde_json::json!({
                "checked": now,
                "seven_day": {"used_percentage": 40.0, "resets_at": (now + left).timestamp()},
            });
            let file = claude.join("token-monitor-rust-limits.json");
            std::fs::write(file, quota.to_string()).unwrap();
        };
        limit(chrono::TimeDelta::minutes(3 * 24 * 60 + 25));
        let session = || -> crate::usage::Session {
            serde_json::from_value(serde_json::json!({
                "tool": Tool::Codex,
                "id": "idle",
                "last_active_ms": (now - chrono::TimeDelta::hours(5)).timestamp_millis(),
                "tokens": {
                    "input": 9_000, "output": 0, "cache_read": 0, "cache_write": 0, "reasoning": 0
                },
                "models": {},
            }))
            .unwrap()
        };
        let mut app = TrayApp::new(ctx.clone(), options, None).unwrap();
        // Only these readings arrive, whatever the scanner finds.
        let (publish, updates) = mpsc::channel();
        app.collector.updates = updates;
        let today = Local::now().date_naive();
        let day = |ago: u32| {
            let used = u64::from(9_000 + 700 * ago);
            DailyTotal::new(
                today - chrono::Days::new(ago.into()),
                core_counts(used, used / 3),
            )
        };
        publish
            .send(Update::History {
                history: History {
                    untracked: Default::default(),
                    through: today,
                    days: (0..60).rev().map(day).collect(),
                },
                reconciled: true,
                retained_days: Vec::new(),
            })
            .unwrap();
        let scan = |total: u64| {
            let tokens = crate::usage::Tokens {
                input: total,
                ..Default::default()
            };
            let used = crate::usage::ModelUsage {
                tokens,
                cost_usd: 1.5,
                unpriced_tokens: 0,
            };
            let models = || ModelReport {
                unsorted: Default::default(),
                day: today,
                tools: [(Tool::Codex, used)].into(),
                models: [(Tool::Codex, [("gpt-5.4".into(), used)].into())].into(),
                timing: None,
            };
            let snapshot = Snapshot {
                day: today,
                total,
                tools: BTreeMap::from([(Tool::Codex, tokens)]),
                sessions: vec![session()],
            };
            let recent = RecentModelReports {
                today: models(),
                month: models(),
                overview: Default::default(),
                ranges: vec![(SessionRange::ThisWeek, models())],
                graph_matched: true,
            };
            let updates = [
                Update::Data {
                    snapshot,
                    partial: false,
                    isolated: false,
                    refresh: 0,
                    sequence: 1,
                    models: Some((0, Box::new(models()))),
                    archived: None,
                    rate: None,
                },
                Update::RecentModels(0, Ok(recent)),
            ];
            for update in updates {
                publish.send(update).unwrap();
            }
        };
        scan(9_000);
        let sessions = crate::usage::SessionPreviews {
            recorded: vec![HomeSession::new(&session())],
            ..Default::default()
        };
        publish.send(Update::HomeSessions(today, sessions)).unwrap();

        let mut time = 0.0;
        let mut frame = eframe::Frame::_new_kittest();
        // When the frame asks for the next one.
        let mut draw = |app: &mut TrayApp, focused, waited: f64| {
            if waited == 0.0 {
                // Nothing asked for this frame, so it comes long after the last one.
                app.readings_at = None;
            }
            time += waited.max(1.0 / 60.0);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(480.0, 900.0),
                )),
                time: Some(time),
                focused,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                eframe::App::logic(app, &ctx, &mut frame);
                eframe::App::ui(app, ui, &mut frame);
            });
            output.textures_delta.clear();
            let root = &output.viewport_output[&egui::ViewportId::ROOT];
            root.repaint_delay
        };
        // Animations end within two seconds, and a reply in the background may draw a frame.
        // A frame that asks for another one soon gets it then, as in the app. Returns how long
        // the view waits in the end, when it leaves at least the `allowed` time between frames.
        let mut rests = |app: &mut TrayApp, focused, allowed: &dyn Fn() -> Duration| {
            let (mut quiet, mut waited) = (0, Duration::ZERO);
            let start = Instant::now();
            // A view that never rests fails within a minute.
            let mut frames = (0..240).take_while(|_| start.elapsed().as_secs() < 60);
            frames.find_map(|_| {
                let wait = draw(app, focused, waited.as_secs_f64());
                (quiet, waited) = if wait < allowed() {
                    std::thread::sleep(wait);
                    (0, wait)
                } else {
                    (quiet + 1, Duration::ZERO)
                };
                (quiet == 60).then_some(wait)
            })
        };
        let rarely = || Duration::from_secs(30);
        let mut settles = |app: &mut TrayApp, focused| rests(app, focused, &rarely).is_some();
        let pages = workspace_views::pages().chain([Page::Settings]);
        for page in pages {
            app.set_page(page, &ctx);
            assert!(settles(&mut app, true), "{page:?}");
            if page != Page::Settings {
                assert_eq!(app.page, page);
            }
            for (source, focused) in [(1, true), (2, false)] {
                scan(9_000 + 100 * source);
                assert!(settles(&mut app, focused), "{page:?} after new usage");
            }
        }

        // The test context draws the Dashboard window inside the main one.
        app.open_dashboard_window(&ctx);
        desktop_plugins::tests::install_models(&mut app.plugins);
        app.dashboard_window
            .sync_pages(&ctx, app.plugins.dashboard_pages());
        app.dashboard_window.show_my_models();
        for pane in [
            dashboard_window::Pane::Overview,
            dashboard_window::Pane::Trends,
            dashboard_window::Pane::Subscriptions,
            dashboard_window::Pane::Recap,
            dashboard_window::Pane::Plugin(DashboardPage::ModelIntelligence),
        ] {
            app.dashboard_window.set_pane(&ctx, pane);
            app.sync_detail_visibility(&ctx);
            assert!(settles(&mut app, true), "{pane:?}");
            // The recap waits for a scan that never ends here. Its story has its own tests.
            let waits = pane == dashboard_window::Pane::Recap;
            assert_ne!(app.dashboard_window.has_frame(), waits, "{pane:?}");
            for (source, focused) in [(3, true), (4, false)] {
                scan(9_000 + 100 * source);
                assert!(settles(&mut app, focused), "{pane:?} after new usage");
            }
        }
        assert!(app.dashboard_window.models_request().is_some());
        assert_eq!(app.home_sessions.len(), 1);
        assert!(app.surface_readings.0.iter().any(|quota| quota.until > now));
        // The costs in the Subscriptions section are kept until the usage or a record changes.
        let costs = app.home_billing_frame().unwrap();
        app.home_billing.as_mut().unwrap().1.day = NaiveDate::MIN;
        assert!(app.home_billing_frame().unwrap().day == NaiveDate::MIN);
        app.usage_revision += 1;
        assert!(app.home_billing_frame().unwrap() == costs);

        // What may draw again by itself, in the Dashboard with Home behind it and in Home.
        let live = crate::session_activity::Live {
            state: crate::session_activity::State::Running,
            ..Default::default()
        };
        let used = |tokens| {
            let counters = crate::scanner_report::Counters {
                timed_tokens: tokens,
                timed_output_tokens: tokens,
                total_duration_ms: 1_000,
            };
            live_rate::ModelCounters::from([((Tool::Codex, "gpt-5.4".into()), counters)])
        };
        app.set_page(Page::Usage, &ctx);
        app.dashboard_window
            .set_pane(&ctx, dashboard_window::Pane::Overview);
        for dashboard in [true, false] {
            if !dashboard {
                app.dashboard_window.close(&ctx, true);
            }
            // The live rate draws once more, when it ends. Only Live Flow moves with it, in front.
            // A slow PC gets the time for the frames before the end.
            let start = Instant::now();
            let observed = start + Duration::from_secs(60);
            app.live_rate = live_rate::Tracker::default();
            app.live_rate.observe(Default::default(), observed);
            app.live_rate.observe(used(500), observed);
            let ends = app.live_rate.reading(observed).unwrap().expires;
            for focused in [true, false] {
                let wait = rests(&mut app, focused, &|| {
                    if dashboard && focused {
                        Duration::from_millis(33)
                    } else {
                        rarely()
                    }
                });
                assert!(wait.is_some_and(|wait| wait <= ends - start), "{wait:?}");
                assert!(Instant::now() < ends, "the rate kept drawing until its end");
            }
            // Its last reading stays for some minutes.
            let ended = start.checked_sub(ends - observed).unwrap();
            app.live_rate = live_rate::Tracker::default();
            app.live_rate.observe(Default::default(), ended);
            app.live_rate.observe(used(500), ended);
            assert!(rests(&mut app, true, &rarely).is_some(), "the last rate");

            // The ring of a running session turns wherever it can be seen, twenty times a second.
            // Without animations in Windows it rests, and only its age follows the clock.
            let mut running = session();
            let active = Utc::now() - chrono::TimeDelta::seconds(35);
            running.last_active_ms = Some(active.timestamp_millis());
            let sessions = crate::usage::SessionPreviews {
                recorded: vec![HomeSession::fixture(
                    &running,
                    Default::default(),
                    live.clone(),
                )],
                ..Default::default()
            };
            publish.send(Update::HomeSessions(today, sessions)).unwrap();
            let turns = surface::client_animations_enabled();
            for focused in [true, false] {
                let wait = rests(&mut app, focused, &|| {
                    if turns {
                        Duration::from_millis(40)
                    } else {
                        rarely()
                    }
                });
                let most = Duration::from_millis(if turns { 50 } else { 60_000 });
                assert!(wait.is_some_and(|wait| wait <= most), "{wait:?}");
            }
            let sessions = crate::usage::SessionPreviews {
                recorded: vec![HomeSession::new(&session())],
                ..Default::default()
            };
            publish.send(Update::HomeSessions(today, sessions)).unwrap();
        }

        // A countdown under an hour changes once a minute, half a minute from now at the soonest.
        limit(chrono::TimeDelta::seconds(40 * 60 + 25));
        app.claude_limits.refresh(&ctx);
        let soon = Utc::now() + chrono::TimeDelta::hours(1);
        let read = |app: &TrayApp| {
            app.surface_readings
                .0
                .iter()
                .any(|quota| quota.until < soon)
        };
        for page in [Page::Limits, Page::Usage] {
            app.set_page(page, &ctx);
            // The new reading may arrive while the first ones rest.
            let wait = (0..20).find_map(|_| {
                let wait = rests(&mut app, true, &rarely);
                (wait.is_none() || read(&app)).then_some(wait)
            });
            let wait = wait.flatten();
            assert!(
                wait.is_some_and(|wait| wait.as_secs() <= 60),
                "{page:?}: {wait:?}"
            );
        }

        assert!(app.collection_settings.config().codex_work.collect);
        assert!(app.usage_senders[0].elsewhere());
        app.open_setup(&ctx);
        assert!(
            app.setup.shown() && rests(&mut app, true, &rarely).is_some(),
            "the setup"
        );
        app.handle_setup(setup::Event::Skip, &ctx);
        // The app takes over once the agent has ended.
        drop(agent);
        let end = Instant::now() + Duration::from_secs(20);
        while !app.usage_senders[0].sends() {
            assert!(Instant::now() < end, "nobody sends the usage");
            assert!(rests(&mut app, true, &rarely).is_some());
        }
        assert!(rests(&mut app, true, &rarely).is_some(), "the Hub");

        app.set_visible(&ctx, false);
        // The benchmark waits for a window that this test doesn't have.
        app.report_hidden = false;
        scan(9_500);
        assert!(
            rests(&mut app, false, &rarely).is_some(),
            "the hidden window"
        );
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
            metadata: Default::default(),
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
        view.open_from_home(Some((Tool::Codex, "fixture".into())), SessionRange::Today);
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
        // A session that was active in the dates of Home keeps them.
        for (active, range) in [
            (Some(Local::now().timestamp_millis()), SessionRange::Today),
            (Some(0), SessionRange::AllDates),
        ] {
            let target = Some((Tool::Codex, "fixture".into()));
            view.open_from_home(target, SessionRange::Today);
            let mut row = session(Tool::Codex, "fixture");
            row.last_active_ms = active;
            view.update(Ok(SessionIndex::new(vec![row], BTreeMap::new())));
            assert!(view.selected.is_some() && view.range == range);
        }
        view.open_from_home(Some((Tool::Codex, "gone".into())), SessionRange::Today);
        view.update(Ok(SessionIndex::new(
            vec![session(Tool::Claude, "gone")],
            BTreeMap::new(),
        )));
        assert_eq!(view.selected, None);
        assert!(view.home_target_missing);
    }

    #[test]
    fn an_agent_that_ran_first_leaves_the_profile_new() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("usage");
        assert!(is_new_profile(&folder));
        let lock = crate::this_computer::claim(&folder, "hub").unwrap();
        crate::this_computer::set_device(&folder, &uuid::Uuid::new_v4().to_string()).unwrap();
        assert!(is_new_profile(&folder));
        std::fs::write(folder.join("app.lock"), "").unwrap();
        assert!(!is_new_profile(&folder));
        drop(lock);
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
            metadata: Default::default(),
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
                    view.actions(ui);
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
    fn escape_is_free_only_without_anything_to_close() {
        let ctx = Context::default();
        let mut text = String::new();
        let mut frame = |events, focus, used| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut free = false;
            let mut output = ctx.run_ui(input, |ui| {
                let field = ui.text_edit_singleline(&mut text);
                if focus {
                    field.request_focus();
                }
                if used {
                    ui.input_mut(|input| {
                        input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    });
                }
                free = free_escape(ui.ctx());
            });
            output.textures_delta.clear();
            free
        };
        let escape = || {
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        assert!(!frame(vec![], false, false));
        assert!(frame(escape(), false, false));
        assert!(!frame(escape(), false, true));
        assert!(!frame(vec![], true, false));
        // The first one leaves the field.
        assert!(!frame(escape(), false, false));
        assert!(frame(escape(), false, false));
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
                    view.actions(ui);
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
    fn this_week_rolls_over_on_sunday_without_resetting_last_seven_days() {
        crate::calendar::set_week_start(chrono::Weekday::Sun);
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
            untracked: Default::default(),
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
        crate::calendar::set_week_start(chrono::Weekday::Mon);
    }

    #[test]
    fn recent_tool_prices_require_current_source_totals_on_each_day() {
        use crate::usage::{ModelUsage, OverviewDay, core_counts};

        let today = NaiveDate::from_ymd_opt(2027, 1, 9).unwrap(); // Saturday
        let yesterday = today.pred_opt().unwrap();
        let previous = yesterday.pred_opt().unwrap();
        let mut history = History {
            untracked: Default::default(),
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
            unsorted: Default::default(),
            day: today,
            tools: Default::default(),
            models: Default::default(),
            timing: None,
        };
        let report = ModelReport {
            unsorted: Default::default(),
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
    fn a_tool_that_is_switched_off_is_only_in_the_calendar_ranges_and_all_time() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 13).unwrap();
        let day = |ago| DailyTotal::new(today - Days::new(ago), core_counts(10, 25));
        let snapshot = Snapshot {
            day: today,
            total: 32,
            tools: [(Tool::Codex, 2), (Tool::Claude, 30)]
                .map(|(tool, output)| {
                    (
                        tool,
                        Tokens {
                            output,
                            ..Tokens::default()
                        },
                    )
                })
                .into(),
            sessions: Vec::new(),
        };
        let mut history = History {
            untracked: Default::default(),
            through: today,
            days: (1..30).rev().map(day).collect(),
        };
        let sums = |history: &History| {
            [
                Period::Today,
                Period::Yesterday,
                Period::Week,
                Period::Last7,
                Period::Month,
                Period::Last30,
            ]
            .map(|period| {
                let usage = UsageView::current(today, Some(&snapshot), Some(history), None, None);
                let (days, range) = usage.selected_range(period);
                let charted: u128 = days.iter().filter_map(ChartDay::total).sum();
                let total = range.totals.map(|totals| totals.iter().sum::<u128>());
                assert_eq!(
                    total,
                    usage.for_period(period).totals.map(|all| all.iter().sum())
                );
                (period, charted, total)
            })
        };
        let before = sums(&history);
        history.untracked.insert(Tool::Claude);
        for ((period, charted, total), after) in before.into_iter().zip(sums(&history)) {
            let days = match period {
                Period::Yesterday => 25,
                Period::Week => 30 + 2 * 25,
                Period::Last7 => 30 + 6 * 25,
                Period::Last30 => 30 + 29 * 25,
                Period::Today | Period::Month | Period::AllTime => 0,
            };
            assert_eq!(after, (period, charted, total.map(|total| total - days)));
        }
    }

    #[test]
    fn current_snapshot_replaces_today_while_missing_days_stay_unavailable() {
        let today = NaiveDate::from_ymd_opt(2024, 3, 3).unwrap();
        let history = History {
            untracked: Default::default(),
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
